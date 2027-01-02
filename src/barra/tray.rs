//! Iconos de las aplicaciones en segundo plano (la bandeja del sistema).
//!
//! Las aplicaciones mandan sus iconos a la primera ventana de clase
//! `Shell_TrayWnd` que encuentran. Aquí se crea una, invisible, por encima de la
//! original: apunta lo que llega y se lo reenvía tal cual al Explorador, que sigue
//! teniendo todos los iconos. No se entra en ningún otro proceso, y si el nuestro
//! desaparece la ventana se va con él y todo vuelve a la original.
//!
//! Algunos programas que ya estaban abiertos no vuelven a mandar su icono cuando se
//! les pide. Para esos se mira la lista de iconos que Windows guarda en el registro y
//! se pregunta a la barra original, por la vía pública, cuáles existen de verdad.
//!
//! Lo mismo vale para los que se escapan con la barra ya en marcha: con el menú Inicio
//! de Windows abierto, la ventana del Explorador pasa por delante de cualquier otra y se
//! queda con los iconos de lo que se abre desde ahí. Se buscan al abrir el desplegable.
//!
//! Lo que llega viene de otros programas: se valida antes de usarlo.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use windows::core::{w, BOOL, GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::Com::IIDFromString;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::UI::Shell::{SHGetKnownFolderPath, Shell_NotifyIconGetRect, KF_FLAG_DEFAULT, NOTIFYICONIDENTIFIER};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::barra::order;
use crate::sistema::taskbar;
use crate::comun::util::{from_wide, process_aumid, reg_binary, reg_children, reg_dword, reg_string, take_pwstr};
use crate::barra::winlist::{exe_of, program_name};

const CLASS: PCWSTR = w!("Shell_TrayWnd");
/// Distingue nuestra ventana de la del Explorador, que no tiene título.
/// La versión de prueba usa el de antes, para convivir con una barra anterior abierta.
pub const TITLE: PCWSTR = if cfg!(feature = "prueba") { w!("iota-taskbar") } else { w!("BetterTask") };

const SIGNATURE: u32 = 0x3475_3423;
const MAX_ICONS: usize = 200;

const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETVERSION: u32 = 4;

const NIF_MESSAGE: u32 = 0x01;
const NIF_ICON: u32 = 0x02;
const NIF_TIP: u32 = 0x04;
const NIF_STATE: u32 = 0x08;
const NIF_GUID: u32 = 0x20;
const NIS_HIDDEN: u32 = 1;

const NIN_SELECT: u32 = 0x400;

/// Lo que identifica un icono: ventana y número, o un GUID.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Key {
    hwnd: u32,
    uid: u32,
    guid: u128,
}

impl Key {
    fn same(&self, other: &Key) -> bool {
        if self.guid != 0 || other.guid != 0 {
            return self.guid == other.guid;
        }
        self.hwnd == other.hwnd && self.uid == other.uid
    }
}

/// Aviso de `Shell_NotifyIcon` ya comprobado.
#[derive(Debug, PartialEq)]
struct Notice {
    action: u32,
    key: Key,
    flags: u32,
    callback: u32,
    icon: u32,
    tip: String,
    hidden: Option<bool>,
    version: u32,
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// Lee el bloque que envía `Shell_NotifyIcon`: firma, acción y los datos del icono,
/// siempre con identificadores de 32 bits. Las versiones viejas son más cortas.
fn parse(data: &[u8]) -> Option<Notice> {
    if u32_at(data, 0)? != SIGNATURE {
        return None;
    }
    let action = u32_at(data, 4)?;
    // Lo que el emisor dice que ocupa no puede pasar de lo recibido
    let body = data.get(8..)?;
    let body = &body[..body.len().min(u32_at(body, 0)? as usize)];
    let flags = u32_at(body, 12)?;
    let tip: Vec<u16> = body
        .get(24..280)
        .unwrap_or_default()
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|c| *c != 0)
        .collect();
    let guid = match body.get(936..952) {
        Some(g) if flags & NIF_GUID != 0 => u128::from_le_bytes(g.try_into().ok()?),
        _ => 0,
    };
    let hidden = match (u32_at(body, 280), u32_at(body, 284)) {
        (Some(state), Some(mask)) if flags & NIF_STATE != 0 && mask & NIS_HIDDEN != 0 => Some(state & NIS_HIDDEN != 0),
        _ => None,
    };
    Some(Notice {
        action,
        key: Key { hwnd: u32_at(body, 4)?, uid: u32_at(body, 8)?, guid },
        flags,
        callback: u32_at(body, 16)?,
        icon: u32_at(body, 20)?,
        tip: String::from_utf16_lossy(&tip).split_whitespace().collect::<Vec<_>>().join(" "),
        hidden,
        version: u32_at(body, 800).unwrap_or(0),
    })
}

/// Copia propia de un icono: el dueño puede destruir el suyo en cualquier momento.
struct OwnIcon(HICON);

impl Drop for OwnIcon {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyIcon(self.0);
        }
    }
}

struct Entry {
    id: u32,
    /// Lo reconoce entre sesiones: GUID, o programa y número.
    name: String,
    key: Key,
    callback: u32,
    version: u32,
    icon: Option<OwnIcon>,
    tip: String,
    hidden: bool,
    /// Tomado de la bandeja original: no se sabe por qué mensaje escucha sus clics.
    adopted: bool,
}

/// Iconos de Windows que abren algo propio: su clic de siempre no vale con la barra original
/// escondida, o lo que abre no es lo que se espera.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum System {
    Security,
    Sound,
    Microphone,
    /// El aviso de Windows Update: sin la barra original, su clic no lleva a ninguna parte.
    Update,
}

/// Página de la aplicación Seguridad de Windows.
pub const SECURITY: &str = "windowsdefender:";

const fn guid(value: u128) -> u128 {
    // Como llega en los avisos: los bytes del GUID tal cual están en la memoria
    unsafe { std::mem::transmute::<GUID, u128>(GUID::from_u128(value)) }
}

const SYSTEM: [(u128, System); 4] = [
    (guid(0xBA82E2DC_F405_47AD_B032_CF0FAA0E3933), System::Security),
    (guid(0x7820AE73_23E3_4229_82C1_E41CB67D5B9C), System::Sound),
    (guid(0x7820AE82_23E3_4229_82C1_E41CB67D5B9C), System::Microphone),
    (guid(0x7820AE81_23E3_4229_82C1_E41CB67D5B9C), System::Update),
];

fn system_of(key: &Key, name: &str) -> Option<System> {
    let known = SYSTEM.iter().find(|s| s.0 == key.guid).map(|s| s.1);
    known.or_else(|| name.starts_with("securityhealthsystray:").then_some(System::Security))
}

/// Cuál de los de Windows es, si es uno de los que se atienden aquí.
pub fn system(id: u32) -> Option<System> {
    ENTRIES.with_borrow(|l| l.iter().find(|e| e.id == id).and_then(|e| system_of(&e.key, &e.name)))
}

/// El número de uno de los de Windows, si lo ha mandado y se ve.
pub fn find(wanted: System) -> Option<u32> {
    ENTRIES.with_borrow(|l| l.iter().find(|e| !e.hidden && system_of(&e.key, &e.name) == Some(wanted)).map(|e| e.id))
}

/// Icono listo para enseñar.
pub struct Shown {
    pub id: u32,
    pub icon: Option<HICON>,
    pub tip: String,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Click {
    LeftDown,
    LeftDouble,
    LeftUp,
    RightDown,
    RightUp,
    MiddleDown,
    MiddleUp,
}

thread_local! {
    static WINDOW: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static ENTRIES: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
    static ORDER: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static NEXT: Cell<u32> = const { Cell::new(1) };
    static ON_CHANGE: Cell<Option<fn()>> = const { Cell::new(None) };
    static ANNOUNCING: Cell<bool> = const { Cell::new(false) };
    /// Dónde está el botón del desplegable, para quien pregunte por su icono.
    static ANCHOR: Cell<RECT> = const { Cell::new(RECT { left: 0, top: 0, right: 0, bottom: 0 }) };
}

fn window(raw: u32) -> HWND {
    // Los identificadores de ventana caben en 32 bits, con signo
    HWND(raw as i32 as isize as *mut _)
}

fn stable_name(key: &Key) -> String {
    if key.guid != 0 {
        format!("{{{:032x}}}", key.guid)
    } else {
        format!("{}:{}", program_name(window(key.hwnd)).to_lowercase(), key.uid)
    }
}

fn apply(n: Notice) -> bool {
    let changed = ENTRIES.with_borrow_mut(|list| {
        let at = list.iter().position(|e| e.key.same(&n.key));
        match n.action {
            NIM_DELETE => at.map(|i| drop(list.remove(i))).is_some(),
            NIM_SETVERSION => at.map(|i| list[i].version = n.version).is_some(),
            NIM_ADD | NIM_MODIFY => {
                let i = match at {
                    Some(i) => i,
                    // Un cambio de algo que no vimos nacer también sirve para conocerlo
                    None if n.flags & (NIF_ICON | NIF_MESSAGE) != 0 && list.len() < MAX_ICONS => {
                        if !unsafe { IsWindow(Some(window(n.key.hwnd))) }.as_bool() {
                            return false;
                        }
                        let id = NEXT.replace(NEXT.get().wrapping_add(1));
                        list.push(Entry {
                            id, name: stable_name(&n.key), key: n.key, callback: 0, version: 0, icon: None, tip: String::new(), hidden: false,
                            adopted: false,
                        });
                        list.len() - 1
                    }
                    None => return false,
                };
                let e = &mut list[i];
                e.key.hwnd = n.key.hwnd;
                e.key.uid = n.key.uid;
                if n.flags & NIF_MESSAGE != 0 {
                    e.callback = n.callback;
                    e.adopted = false;
                }
                if n.flags & NIF_ICON != 0 {
                    let icon = HICON(n.icon as i32 as isize as *mut _);
                    e.icon = unsafe { CopyIcon(icon) }.ok().map(OwnIcon);
                }
                if n.flags & NIF_TIP != 0 {
                    e.tip = n.tip;
                }
                if let Some(hidden) = n.hidden {
                    e.hidden = hidden;
                }
                true
            }
            _ => at.is_some(),
        }
    });
    if changed {
        if let Some(notify) = ON_CHANGE.get() {
            notify();
        }
    }
    changed
}

/// Respuesta a `Shell_NotifyIconGetRect`: el botón del desplegable, si es un icono nuestro.
fn rect_for(data: &[u8]) -> Option<isize> {
    if u32_at(data, 0)? != SIGNATURE {
        return None;
    }
    let guid = data.get(24..40).and_then(|g| g.try_into().ok()).map_or(0, u128::from_le_bytes);
    let key = Key { hwnd: u32_at(data, 16)?, uid: u32_at(data, 20)?, guid };
    let r = ANCHOR.get();
    if r.right <= r.left || !ENTRIES.with_borrow(|l| l.iter().any(|e| e.key.same(&key))) {
        return None;
    }
    let pack = |x: i32, y: i32| (((y as u16 as u32) << 16) | x as u16 as u32) as i32 as isize;
    match u32_at(data, 4)? {
        1 => Some(pack(r.left, r.top)),
        // Lo segundo que se pregunta es el tamaño, no la otra esquina
        2 => Some(pack(r.right - r.left, r.bottom - r.top)),
        _ => None,
    }
}

unsafe fn forward(msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(original) = taskbar::primary() else { return LRESULT(0) };
    let mut result = 0usize;
    // Con tope: si el Explorador se cuelga, la barra no se cuelga con él
    SendMessageTimeoutW(original, msg, wp, lp, SMTO_ABORTIFHUNG, 1500, Some(&mut result));
    LRESULT(result as isize)
}

unsafe extern "system" fn tray_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COPYDATA if lp.0 != 0 => {
            let copy = &*(lp.0 as *const COPYDATASTRUCT);
            // Windows ya ha copiado `cbData` bytes a nuestra memoria
            let data: &[u8] = if copy.lpData.is_null() || copy.cbData > 65_536 {
                &[]
            } else {
                std::slice::from_raw_parts(copy.lpData as *const u8, copy.cbData as usize)
            };
            match copy.dwData {
                1 => {
                    let known = parse(data).is_some_and(apply);
                    let result = forward(msg, wp, lp);
                    if known && result.0 == 0 { LRESULT(1) } else { result }
                }
                3 => rect_for(data).map_or_else(|| forward(msg, wp, lp), LRESULT),
                _ => forward(msg, wp, lp),
            }
        }
        // Órdenes que otros programas mandan a la barra, como minimizar todo
        WM_COMMAND => forward(msg, wp, lp),
        m if (WM_USER..0xC000).contains(&m) => forward(msg, wp, lp),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Empieza a recibir iconos y pide a las aplicaciones que los manden de nuevo.
pub fn start(on_change: fn()) {
    if !WINDOW.get().is_invalid() {
        return;
    }
    ON_CHANGE.set(Some(on_change));
    unsafe {
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(tray_proc),
            lpszClassName: CLASS,
            ..Default::default()
        });
        let style = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE;
        let Ok(hwnd) = CreateWindowExW(style, CLASS, TITLE, WS_POPUP, 0, 0, 0, 0, None, None, None, None) else {
            return;
        };
        // Las aplicaciones con menos privilegios también deben poder avisar
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, None);
        WINDOW.set(hwnd);
    }
    raise();
    announce();
}

pub fn stop() {
    let hwnd = WINDOW.replace(HWND::default());
    if !hwnd.is_invalid() {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        ENTRIES.with_borrow_mut(Vec::clear);
    }
}

/// Las aplicaciones usan la primera ventana que encuentran: la nuestra va delante.
pub fn raise() {
    let hwnd = WINDOW.get();
    unsafe {
        if !hwnd.is_invalid() && FindWindowW(CLASS, None).ok() != Some(hwnd) {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

/// El aviso con el que el Explorador, al arrancar, pide que le reenvíen los iconos.
pub fn announce() {
    if WINDOW.get().is_invalid() {
        return;
    }
    unsafe {
        let message = RegisterWindowMessageW(w!("TaskbarCreated"));
        // También nos llega a nosotros, y no es que el Explorador haya reiniciado
        ANNOUNCING.set(true);
        let _ = SendNotifyMessageW(HWND_BROADCAST, message, WPARAM(0), LPARAM(0));
        ANNOUNCING.set(false);
    }
}

pub fn announcing() -> bool {
    ANNOUNCING.get()
}

pub fn set_anchor(r: RECT) {
    ANCHOR.set(r);
}

pub fn set_order(order: Vec<String>) {
    ORDER.set(order);
}

pub fn order() -> Vec<String> {
    ORDER.with_borrow(Vec::clone)
}

/// Puesto elegido. Algunas aplicaciones cambian el número de su icono al reiniciarse:
/// si no está tal cual, vale el de otro icono del mismo programa.
fn place(order: &[String], name: &String) -> usize {
    let program = |n: &str| n.rsplit_once(':').map(|(p, _)| p.to_string()).filter(|p| !p.is_empty());
    let same_program = || {
        let wanted = program(name)?;
        order.iter().position(|o| program(o).as_ref() == Some(&wanted))
    };
    order.iter().position(|o| o == name).or_else(same_program).unwrap_or(usize::MAX)
}

/// Da por bueno el orden en que se ven estos iconos.
pub fn commit_order(ids: &[u32]) {
    let now: Vec<String> =
        ENTRIES.with_borrow(|l| ids.iter().filter_map(|id| l.iter().find(|e| e.id == *id)).map(|e| e.name.clone()).collect());
    let merged = ORDER.with_borrow(|old| order::merge(old, &now, |a, b| a == b));
    ORDER.set(merged);
}

/// Iconos visibles, en el orden elegido y, si no lo hay, por orden de llegada. Olvida los de programas que murieron.
pub fn list() -> Vec<Shown> {
    ENTRIES.with_borrow_mut(|list| {
        list.retain(|e| unsafe { IsWindow(Some(window(e.key.hwnd))) }.as_bool());
        ORDER.with_borrow(|order| list.sort_by_cached_key(|e| place(order, &e.name)));
        list.iter()
            .filter(|e| !e.hidden)
            .map(|e| Shown {
                id: e.id,
                icon: e.icon.as_ref().map(|i| i.0),
                // No todas ponen texto a su icono
                tip: if e.tip.is_empty() { program_name(window(e.key.hwnd)) } else { e.tip.clone() },
            })
            .collect()
    })
}

/// Ruta de un icono registrado. Las carpetas conocidas vienen como `{GUID}\resto`.
fn real_path(path: &str) -> Option<String> {
    if !path.starts_with('{') {
        return Some(path.to_owned());
    }
    let (folder, rest) = path.split_once('\\')?;
    unsafe {
        let id = IIDFromString(&HSTRING::from(folder)).ok()?;
        let base = take_pwstr(SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None).ok()?);
        Some(format!(r"{base}\{rest}"))
    }
}

/// Nombre de archivo de un proceso. Funciona aunque no deje ver su ruta.
fn file_name(pid: u32) -> Option<String> {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = None;
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more && found.is_none() {
            if entry.th32ProcessID == pid {
                found = Some(from_wide(&entry.szExeFile).to_lowercase());
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        found
    }
}

/// Todas las ventanas, también las que solo reciben mensajes, agrupadas por programa:
/// por su ruta o, en los que no la dejan ver, solo por el nombre del archivo.
fn windows_by_program() -> HashMap<String, Vec<HWND>> {
    unsafe extern "system" fn each(hwnd: HWND, list: LPARAM) -> BOOL {
        (*(list.0 as *mut Vec<HWND>)).push(hwnd);
        BOOL(1)
    }
    let mut all: Vec<HWND> = Vec::new();
    let mut names: HashMap<u32, String> = HashMap::new();
    let mut found: HashMap<String, Vec<HWND>> = HashMap::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut _ as isize));
        let mut previous = None;
        while let Ok(hwnd) = FindWindowExW(Some(HWND_MESSAGE), previous, None, None) {
            all.push(hwnd);
            previous = Some(hwnd);
        }
        for hwnd in all {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let name = names.entry(pid).or_insert_with(|| match exe_of(pid) {
                path if path.is_empty() => file_name(pid).unwrap_or_default(),
                path => path.to_lowercase(),
            });
            if !name.is_empty() {
                found.entry(name.clone()).or_default().push(hwnd);
            }
        }
    }
    found
}

/// ¿Tiene la barra original este icono ahora mismo?
fn exists(key: &Key) -> bool {
    let id = NOTIFYICONIDENTIFIER {
        cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: window(key.hwnd),
        uID: key.uid,
        guidItem: unsafe { std::mem::transmute::<[u8; 16], GUID>(key.guid.to_le_bytes()) },
    };
    unsafe { Shell_NotifyIconGetRect(&id) }.is_ok()
}

/// Icono que la barra original tiene y nosotros no, con su ficha en el registro.
fn missing() -> Vec<(Key, String)> {
    if WINDOW.get().is_invalid() {
        return Vec::new();
    }
    let programs = windows_by_program();
    let mut found = Vec::new();
    for entry in reg_children(r"Control Panel\NotifyIconSettings") {
        let Some(path) = real_path(&reg_string(&entry, "ExecutablePath")) else { continue };
        let path = path.to_lowercase();
        let file = path.rsplit('\\').next().unwrap_or_default();
        let windows: Vec<HWND> = [path.as_str(), file].iter().filter_map(|p| programs.get(*p)).flatten().copied().collect();
        if windows.is_empty() {
            continue;
        }
        let guid = reg_string(&entry, "IconGuid");
        let keys: Vec<Key> = if guid.is_empty() {
            let Some(uid) = reg_dword(&entry, "UID") else { continue };
            windows.iter().map(|h| Key { hwnd: h.0 as usize as u32, uid, guid: 0 }).collect()
        } else {
            let Ok(guid) = (unsafe { IIDFromString(&HSTRING::from(guid)) }) else { continue };
            let guid = u128::from_le_bytes(unsafe { std::mem::transmute::<GUID, [u8; 16]>(guid) });
            vec![Key { hwnd: windows[0].0 as usize as u32, uid: 0, guid }]
        };
        for key in keys {
            // Sin tener la lista tomada: la pregunta pasa por nuestra propia ventana
            if ENTRIES.with_borrow(|l| l.len() >= MAX_ICONS || l.iter().any(|e| e.key.same(&key))) || !exists(&key) {
                continue;
            }
            found.push((key, entry.clone()));
        }
    }
    found
}

/// Pide otra vez su icono solo a los programas de los que falta, como si el Explorador
/// acabara de arrancar: así llega entero, con sus clics. Dice si falta alguno.
pub fn recall() -> bool {
    let missing = missing();
    raise();
    unsafe {
        let message = RegisterWindowMessageW(w!("TaskbarCreated"));
        for (key, _) in &missing {
            let _ = SendNotifyMessageW(window(key.hwnd), message, WPARAM(0), LPARAM(0));
        }
    }
    !missing.is_empty()
}

/// Añade los iconos que la barra original tiene y sus dueños no han vuelto a mandar.
pub fn adopt() {
    let missing = missing();
    let added = !missing.is_empty();
    for (key, entry) in missing {
        let image = reg_binary(&entry, "IconSnapshot");
        let icon = unsafe { CreateIconFromResourceEx(&image, true, 0x0003_0000, 0, 0, LR_DEFAULTCOLOR) };
        let id = NEXT.replace(NEXT.get().wrapping_add(1));
        let tip = reg_string(&entry, "InitialTooltip");
        ENTRIES.with_borrow_mut(|l| {
            l.push(Entry {
                id, name: stable_name(&key), key, callback: 0, version: 0, icon: icon.ok().map(OwnIcon), tip, hidden: false, adopted: true,
            })
        });
    }
    if let Some(notify) = ON_CHANGE.get().filter(|_| added) {
        notify();
    }
}

/// Icono tomado de la barra original.
pub struct Adopted {
    pub name: String,
    /// Lo que hay que abrir para traer la aplicación, si es de las que tienen ventana.
    pub target: Option<HSTRING>,
}

/// Nada si el icono recibe los clics normalmente.
pub fn adopted(id: u32) -> Option<Adopted> {
    let security = system(id) == Some(System::Security);
    let (hwnd, tip) = ENTRIES.with_borrow(|l| {
        l.iter().find(|e| e.id == id && e.adopted).map(|e| (window(e.key.hwnd), e.tip.clone()))
    })?;
    let mut pid = 0;
    let target = unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if security {
            Some(SECURITY.to_string())
        // Las de la Tienda se abren por su identidad, no por su ruta
        } else if let Some(aumid) = process_aumid(pid) {
            Some(format!(r"shell:AppsFolder\{aumid}"))
        } else {
            // Abrir otra vez un programa auxiliar, sin ventana propia, no serviría de nada
            Some(exe_of(pid)).filter(|exe| !exe.is_empty() && has_window(pid))
        }
    };
    let name = match tip.is_empty() {
        true if security => "Seguridad de Windows".into(),
        true => program_name(hwnd),
        false => tip,
    };
    Some(Adopted { name, target: target.map(HSTRING::from) })
}

/// ¿Tiene el proceso una ventana de aplicación, aunque ahora esté escondida?
fn has_window(pid: u32) -> bool {
    unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> BOOL {
        let data = &mut *(data.0 as *mut (u32, bool));
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == data.0 {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            let extended = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            data.1 |= style & WS_SYSMENU.0 != 0
                && extended & WS_EX_TOOLWINDOW.0 == 0
                && GetWindow(hwnd, GW_OWNER).is_err()
                && !crate::barra::winlist::title(hwnd).is_empty();
        }
        BOOL(!data.1 as i32)
    }
    let mut data = (pid, false);
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut data as *mut _ as isize));
    }
    data.1
}

/// Avisa a la aplicación como lo haría la barra original.
pub fn click(id: u32, click: Click) {
    let found = ENTRIES.with_borrow(|l| l.iter().find(|e| e.id == id).map(|e| (e.key, e.callback, e.version)));
    let Some((key, callback, version)) = found.filter(|f| f.1 != 0) else { return };
    let target = window(key.hwnd);
    let mut at = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut at);
        let mut pid = 0;
        GetWindowThreadProcessId(target, Some(&mut pid));
        // Para que pueda abrir su menú o su ventana delante
        let _ = AllowSetForegroundWindow(pid);
        for event in events(click, version) {
            let (wp, lp) = params(event, version, key.uid, at);
            let _ = SendNotifyMessageW(target, callback, WPARAM(wp), LPARAM(lp));
        }
    }
}

fn events(click: Click, version: u32) -> Vec<u32> {
    let (first, extra) = match click {
        Click::LeftDown => (WM_LBUTTONDOWN, None),
        Click::LeftDouble => (WM_LBUTTONDBLCLK, None),
        Click::LeftUp => (WM_LBUTTONUP, Some(NIN_SELECT)),
        Click::RightDown => (WM_RBUTTONDOWN, None),
        Click::RightUp => (WM_RBUTTONUP, Some(WM_CONTEXTMENU)),
        Click::MiddleDown => (WM_MBUTTONDOWN, None),
        Click::MiddleUp => (WM_MBUTTONUP, None),
    };
    std::iter::once(first).chain(extra.filter(|_| version >= 3)).collect()
}

/// La versión 4 del protocolo coloca los datos de otra forma e incluye la posición.
fn params(event: u32, version: u32, uid: u32, at: POINT) -> (usize, isize) {
    if version >= 4 {
        let point = ((at.y as u16 as u32) << 16) | at.x as u16 as u32;
        (point as usize, (((uid & 0xffff) << 16) | event) as i32 as isize)
    } else {
        (uid as usize, event as isize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(action: u32, flags: u32) -> Vec<u8> {
        let mut d = vec![0u8; 964];
        let mut put = |at: usize, v: u32| d[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(0, SIGNATURE);
        put(4, action);
        put(8, 956);
        put(12, 0x1234);
        put(16, 7);
        put(20, flags);
        put(24, 0x8001);
        put(28, 0x55);
        for (i, c) in "Hola\nmundo".encode_utf16().enumerate() {
            d[32 + i * 2..34 + i * 2].copy_from_slice(&c.to_le_bytes());
        }
        d[808] = 4;
        d
    }

    #[test]
    fn a_whole_notice_is_understood() {
        let n = parse(&block(NIM_ADD, NIF_ICON | NIF_TIP)).unwrap();
        assert_eq!((n.key.hwnd, n.key.uid, n.key.guid), (0x1234, 7, 0));
        assert_eq!((n.callback, n.icon, n.version), (0x8001, 0x55, 4));
        assert_eq!(n.tip, "Hola mundo");
        assert_eq!(n.hidden, None);
    }

    #[test]
    fn an_icon_keeps_its_place_with_another_number() {
        let order = ["{00ff}", "claude:3", ":7", "spotify:0"].map(String::from);
        let at = |n: &str| place(&order, &n.to_string());
        assert_eq!([at("claude:3"), at("claude:9"), at("spotify:1"), at("{00ff}")], [1, 1, 3, 0]);
        assert_eq!([at("otro:3"), at(":8"), at("{0100}")], [usize::MAX; 3]);
    }

    #[test]
    fn broken_data_never_panics() {
        let whole = block(NIM_ADD, 0xff);
        for len in 0..whole.len() {
            let _ = parse(&whole[..len]);
            let _ = rect_for(&whole[..len]);
        }
        assert_eq!(parse(&[0xff; 964]), None);
        let mut lying = whole.clone();
        lying[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse(&lying).is_some());
        lying[8..12].copy_from_slice(&3u32.to_le_bytes());
        assert_eq!(parse(&lying), None);
    }

    #[test]
    fn clicks_follow_each_protocol_version() {
        let at = POINT { x: 2000, y: -500 };
        assert_eq!(events(Click::RightUp, 0), [WM_RBUTTONUP]);
        assert_eq!(events(Click::RightUp, 4), [WM_RBUTTONUP, WM_CONTEXTMENU]);
        assert_eq!(params(WM_LBUTTONUP, 0, 9, at), (9, WM_LBUTTONUP as isize));
        let (wp, lp) = params(WM_CONTEXTMENU, 4, 9, at);
        assert_eq!((wp as u16 as i16, (wp >> 16) as u16 as i16), (2000, -500));
        assert_eq!((lp as u16 as u32, (lp >> 16) as u16), (WM_CONTEXTMENU, 9));
    }

    #[test]
    fn known_folders_become_real_paths() {
        assert_eq!(real_path(r"C:\a\b.exe").as_deref(), Some(r"C:\a\b.exe"));
        let windows = real_path(r"{F38BF404-1D43-42F2-9305-67DE0B28FC23}\explorer.exe").unwrap();
        assert!(windows.to_lowercase().ends_with(r":\windows\explorer.exe"));
        assert_eq!(real_path("{roto"), None);
        assert_eq!(real_path(r"{roto}\x.exe"), None);
    }

    #[test]
    fn the_place_of_an_icon_is_a_corner_and_a_size() {
        let key = Key { hwnd: 0x77, uid: 3, guid: 0 };
        ENTRIES.with_borrow_mut(|l| {
            l.push(Entry {
                id: 1, name: String::new(), key, callback: 0, version: 0, icon: None, tip: String::new(), hidden: false, adopted: false,
            })
        });
        set_anchor(RECT { left: -20, top: 1000, right: 12, bottom: 1044 });
        let ask = |what: u32| {
            let words = [SIGNATURE, what, 0, 0, key.hwnd, key.uid];
            rect_for(&words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>()).map(|v| (v as u16 as i16, (v >> 16) as u16 as i16))
        };
        assert_eq!((ask(1), ask(2), ask(3)), (Some((-20, 1000)), Some((32, 44)), None));
        ENTRIES.with_borrow_mut(Vec::clear);
    }

    #[test]
    fn windows_icons_are_recognized() {
        let mut notice = block(NIM_ADD, NIF_GUID);
        // {7820AE73-23E3-4229-82C1-E41CB67D5B9C}, como lo escribe Windows
        let sound = [0x73, 0xAE, 0x20, 0x78, 0xE3, 0x23, 0x29, 0x42, 0x82, 0xC1, 0xE4, 0x1C, 0xB6, 0x7D, 0x5B, 0x9C];
        notice[944..960].copy_from_slice(&sound);
        let key = parse(&notice).unwrap().key;
        assert_eq!(system_of(&key, ""), Some(System::Sound));
        let other = Key { hwnd: 1, uid: 1, guid: 0 };
        assert_eq!(system_of(&other, "securityhealthsystray:1"), Some(System::Security));
        assert_eq!(system_of(&other, "spotify:1"), None);
    }

    #[test]
    fn a_guid_wins_over_the_window() {
        let a = Key { hwnd: 1, uid: 1, guid: 5 };
        assert!(a.same(&Key { hwnd: 2, uid: 9, guid: 5 }));
        assert!(!a.same(&Key { hwnd: 1, uid: 1, guid: 0 }));
    }
}
