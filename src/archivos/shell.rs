//! Lo que se le pide a Windows: carpetas del usuario, unidades, abrir, copiar, eliminar y sus
//! menús de siempre.

use std::cell::RefCell;
use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::core::{w, Interface, Result, GUID, HSTRING, PCSTR, PCWSTR, PSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::Storage::EnhancedStorage::{PKEY_Image_Dimensions, PKEY_Media_Duration};
use windows::Win32::System::Com::{CoTaskMemFree, IDataObject};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{IDropTarget, CF_UNICODETEXT};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::files::{Entry, What};
use super::icons::Glyph;

pub fn known(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        path.map(PathBuf::from)
    }
}

/// Carpeta del usuario con su nombre, su dibujo y su color.
pub struct Place {
    pub path: PathBuf,
    pub name: &'static str,
    pub glyph: Glyph,
    pub tint: u32,
}

pub fn places() -> Vec<Place> {
    [
        (&FOLDERID_Desktop, "Escritorio", Glyph::Desk, 0x1597e5),
        (&FOLDERID_Downloads, "Descargas", Glyph::Down, 0x0f9f8a),
        (&FOLDERID_Documents, "Documentos", Glyph::Docs, 0x5468e8),
        (&FOLDERID_Pictures, "Imágenes", Glyph::Pics, 0xdd4a86),
        (&FOLDERID_Music, "Música", Glyph::Music, 0xea5f32),
        (&FOLDERID_Videos, "Vídeos", Glyph::Video, 0x8757e6),
    ]
    .into_iter()
    .filter_map(|(id, name, glyph, tint)| Some(Place { path: known(id)?, name, glyph, tint }))
    .collect()
}

pub struct Drive {
    pub path: PathBuf,
    pub name: String,
    /// Bytes totales y libres, si se saben.
    pub room: Option<(u64, u64)>,
}

impl Drive {
    pub fn used(&self) -> Option<f32> {
        self.room.map(|(total, free)| 1.0 - free as f32 / total as f32)
    }

    pub fn entry(&self) -> Entry {
        Entry { name: self.name.clone(), path: self.path.clone(), dir: true, size: self.room.map_or(0, |r| r.0), when: 0, what: What::Drive }
    }
}

/// Datos inventados para las capturas: `nombre|ruta|total|libre` separados por `;`.
#[cfg(feature = "prueba")]
fn invented(name: &str) -> Option<Vec<Drive>> {
    let text = std::env::var(name).ok()?;
    let gb = |t: Option<&str>| t.and_then(|n| n.parse::<u64>().ok()).map(|n| n << 30);
    Some(text.split(';').filter(|l| !l.is_empty()).map(|l| {
        let mut p = l.split('|');
        let (name, path) = (p.next().unwrap_or("").into(), p.next().unwrap_or("").into());
        Drive { name, path, room: gb(p.next()).zip(gb(p.next())) }
    }).collect())
}

pub fn drives() -> Vec<Drive> {
    #[cfg(feature = "prueba")]
    if let Some(d) = invented("BETTERTASK_UNIDADES") {
        return d;
    }
    let bits = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| bits >> i & 1 == 1)
        .filter_map(|i| {
            let letter = (b'A' + i) as char;
            let root = format!(r"{letter}:\");
            let wide = HSTRING::from(root.as_str());
            let kind = unsafe { GetDriveTypeW(&wide) };
            // Preguntar a una unidad de red apagada dejaría la ventana esperando
            let (mut label, mut room) = ([0u16; 64], None);
            if kind == 3 {
                let (mut total, mut free) = (0u64, 0u64);
                unsafe {
                    let _ = GetVolumeInformationW(&wide, Some(&mut label), None, None, None, None);
                    if GetDiskFreeSpaceExW(&wide, None, Some(&mut total), Some(&mut free)).is_ok() && total > 0 {
                        room = Some((total, free));
                    }
                }
            } else if kind < 2 {
                return None;
            }
            let end = label.iter().position(|c| *c == 0).unwrap_or(0);
            let label = match (end, kind) {
                (0, 2) => "Extraíble".into(),
                (0, 4) => "Unidad de red".into(),
                (0, 5) => "Unidad de CD".into(),
                (0, _) => "Disco local".into(),
                _ => String::from_utf16_lossy(&label[..end]),
            };
            Some(Drive { path: root.into(), name: format!("{label} ({letter}:)"), room })
        })
        .collect()
}

// ---- Red

/// `\\EQUIPO`, sin nada detrás.
pub fn server(path: &Path) -> bool {
    path.to_str().and_then(|p| p.strip_prefix(r"\\")).is_some_and(|p| !p.is_empty() && !p.starts_with(['?', '.']) && !p.trim_end_matches('\\').contains('\\'))
}

/// El equipo de una ruta de red.
pub fn server_of(path: &Path) -> Option<PathBuf> {
    let name = path.to_str()?.strip_prefix(r"\\")?.split('\\').next().filter(|n| !n.is_empty() && !matches!(*n, "?" | "."))?;
    Some(format!(r"\\{name}").into())
}

pub fn path_of(item: &IShellItem, how: SIGDN) -> Option<String> {
    unsafe {
        let p = item.GetDisplayName(how).ok()?;
        let text = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        text
    }
}

fn inside(folder: &IShellItem) -> Result<Vec<Entry>> {
    unsafe {
        let all: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        let mut out = Vec::new();
        loop {
            let (mut next, mut got) = ([None], 0);
            if all.Next(&mut next, Some(&mut got)).is_err() || got == 0 {
                return Ok(out);
            }
            let Some(item) = next[0].take() else { return Ok(out) };
            let (Some(name), Some(path)) = (path_of(&item, SIGDN_NORMALDISPLAY), path_of(&item, SIGDN_DESKTOPABSOLUTEPARSING)) else { continue };
            // Un equipo o una carpeta compartida se abren aquí; una impresora o un televisor, en Windows
            let dir = path.starts_with(r"\\");
            out.push(Entry { name, path: path.into(), dir, size: 0, when: 0, what: What::Far });
        }
    }
}

/// Lo que comparte un equipo.
pub fn children(path: &Path) -> Result<Vec<Entry>> {
    inside(&unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(path), None)? })
}

/// Los equipos y dispositivos que Windows encuentra en la red. Puede tardar.
pub fn network() -> Result<Vec<Entry>> {
    #[cfg(feature = "prueba")]
    if let Some(d) = invented("BETTERTASK_RED") {
        return Ok(d.into_iter().map(|d| Entry { what: What::Far, ..d.entry() }).collect());
    }
    inside(&unsafe { SHGetKnownFolderItem::<IShellItem>(&FOLDERID_NetworkFolder, KF_FLAG_DEFAULT, None)? })
}

/// Lo que un archivo cuenta de sí mismo: medidas de una imagen y duración de un vídeo.
pub fn properties(path: &Path) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    unsafe {
        let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem2>(&HSTRING::from(path), None) else { return out };
        if let Ok(p) = item.GetString(&PKEY_Image_Dimensions) {
            // Windows rodea los números con marcas de dirección que no se ven
            let text: String = p.to_string().unwrap_or_default().chars().filter(|c| !matches!(*c as u32, 0x200e | 0x200f | 0x202a..=0x202e)).collect();
            CoTaskMemFree(Some(p.0 as *const c_void));
            out.push(("Dimensiones", text));
        }
        if let Ok(t) = item.GetUInt64(&PKEY_Media_Duration) {
            let t = t / 10_000_000;
            out.push(("Duración", if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) }));
        }
    }
    out
}

// ---- Arrastrar

pub fn data(paths: &[PathBuf]) -> Result<IDataObject> {
    let pidls: Vec<Pidl> = paths.iter().filter_map(|p| Pidl::of(p)).collect();
    if pidls.is_empty() {
        return Err(E_INVALIDARG.into());
    }
    let raw: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| p.0 as *const _).collect();
    unsafe { SHCreateShellItemArrayFromIDLists(&raw)?.BindToHandler(None, &BHID_DataObject) }
}

pub fn drop_target(path: &Path) -> Result<IDropTarget> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        item.BindToHandler(None, &BHID_SFUIObject)
    }
}
pub fn header(w: i32, h: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // de arriba abajo
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// `(fecha, hora)` de aquí.
pub fn date(when: u64) -> String {
    let time = FILETIME { dwLowDateTime: when as u32, dwHighDateTime: (when >> 32) as u32 };
    let (mut utc, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        if when == 0 || FileTimeToSystemTime(&time, &mut utc).is_err() || SystemTimeToTzSpecificLocalTime(None, &utc, &mut here).is_err() {
            return String::new();
        }
    }
    format!("{:02}/{:02}/{} {:02}:{:02}", here.wDay, here.wMonth, here.wYear, here.wHour, here.wMinute)
}

pub fn size(bytes: u64) -> String {
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < 4 {
        v /= 1024.0;
        unit += 1;
    }
    let n = if unit == 0 || v >= 10.0 { format!("{v:.0}") } else { format!("{v:.1}").replace('.', ",") };
    format!("{n} {}", ["B", "KB", "MB", "GB", "TB"][unit])
}

pub fn open(hwnd: HWND, path: &Path) -> bool {
    let file = HSTRING::from(path);
    let dir = path.parent().map(HSTRING::from).unwrap_or_default();
    let info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        hwnd,
        lpFile: PCWSTR(file.as_ptr()),
        lpDirectory: PCWSTR(dir.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&info as *const _ as *mut _).is_ok() }
}

pub fn open_bin() {
    unsafe {
        ShellExecuteW(None, w!("open"), w!("shell:RecycleBinFolder"), None, None, SW_SHOWNORMAL);
    }
}

/// Crea «Nueva carpeta», o «Nueva carpeta (2)» si ya está, sin tocar nunca lo que hay.
pub fn new_folder(at: &Path) -> std::io::Result<PathBuf> {
    fresh(at, "Nueva carpeta", "", |p| std::fs::create_dir(p))
}

pub fn new_text(at: &Path) -> std::io::Result<PathBuf> {
    fresh(at, "Nuevo documento de texto", ".txt", |p| std::fs::File::create_new(p).map(|_| ()))
}

fn fresh(at: &Path, name: &str, end: &str, make: impl Fn(&Path) -> std::io::Result<()>) -> std::io::Result<PathBuf> {
    let mut n = 1;
    loop {
        let path = at.join(if n == 1 { format!("{name}{end}") } else { format!("{name} ({n}){end}") });
        match make(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            Err(e) => return Err(e),
        }
    }
}
struct Pidl(*mut ITEMIDLIST);

impl Pidl {
    fn of(path: &Path) -> Option<Self> {
        let mut p = std::ptr::null_mut();
        unsafe { SHParseDisplayName(&HSTRING::from(path), None, &mut p, 0, None) }.ok()?;
        (!p.is_null()).then_some(Self(p))
    }
}

impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0 as *const c_void)) }
    }
}

/// Avisos de Windows cuando cambia una carpeta.
pub struct Watch {
    id: u32,
}

impl Watch {
    pub fn new(hwnd: HWND, message: u32, path: &Path) -> Option<Self> {
        let pidl = Pidl::of(path)?;
        let entry = SHChangeNotifyEntry { pidl: pidl.0, fRecursive: false.into() };
        let events = SHCNE_CREATE | SHCNE_DELETE | SHCNE_MKDIR | SHCNE_RMDIR | SHCNE_RENAMEITEM | SHCNE_RENAMEFOLDER | SHCNE_UPDATEITEM | SHCNE_UPDATEDIR;
        let id = unsafe { SHChangeNotifyRegister(hwnd, SHCNRF_ShellLevel | SHCNRF_InterruptLevel, events.0 as i32, message, 1, &entry) };
        (id != 0).then_some(Self { id })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            let _ = SHChangeNotifyDeregister(self.id);
        }
    }
}

fn items_menu(hwnd: HWND, paths: &[PathBuf]) -> Result<IContextMenu> {
    let pidls: Vec<Pidl> = paths.iter().filter_map(|p| Pidl::of(p)).collect();
    let raw: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| p.0 as *const _).collect();
    let _ = hwnd;
    if raw.is_empty() {
        return Err(E_INVALIDARG.into());
    }
    unsafe { SHCreateShellItemArrayFromIDLists(&raw)?.BindToHandler(None, &BHID_SFUIObject) }
}

fn folder_menu(path: &Path) -> Result<IContextMenu> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let folder: IShellFolder = item.BindToHandler(None, &BHID_SFObject)?;
        folder.CreateViewObject(HWND::default())
    }
}

/// Orden con nombre propio: copy, cut, paste…
pub fn verb(hwnd: HWND, paths: &[PathBuf], verb: &str) -> Result<()> {
    unsafe {
        let menu = items_menu(hwnd, paths)?;
        let popup = Popup(CreatePopupMenu()?);
        menu.QueryContextMenu(popup.0, 0, 1, 0x6fff, CMF_NORMAL).ok()?;
        let name = std::ffi::CString::new(verb).unwrap_or_default();
        invoke(hwnd, &menu, PCSTR(name.as_ptr() as *const u8), None)
    }
}

fn invoke(hwnd: HWND, menu: &IContextMenu, verb: PCSTR, at: Option<POINT>) -> Result<()> {
    let mut info = CMINVOKECOMMANDINFOEX {
        cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        hwnd,
        lpVerb: verb,
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    if let Some(at) = at {
        info.fMask = CMIC_MASK_PTINVOKE;
        info.ptInvoke = at;
    }
    unsafe { menu.InvokeCommand(&info as *const _ as *const CMINVOKECOMMANDINFO) }
}

struct Popup(HMENU);

impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}

thread_local! {
    /// El menú abierto: algunos submenús, como «Abrir con», se rellenan al desplegarlos.
    static OPEN: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}

/// Mensajes de la ventana que son para el menú abierto.
pub fn menu_message(msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let menu = OPEN.try_with(|m| m.borrow().clone()).ok()??;
    unsafe {
        if let Ok(m) = menu.cast::<IContextMenu3>() {
            let mut out = LRESULT(0);
            return m.HandleMenuMsg2(msg, wp, lp, Some(&mut out)).is_ok().then_some(out);
        }
        menu.cast::<IContextMenu2>().ok()?.HandleMenuMsg(msg, wp, lp).ok().map(|_| LRESULT(0))
    }
}

/// Línea de un menú nuestro. Vacía es un separador.
pub struct Choice {
    pub text: &'static str,
    pub on: bool,
}

/// Menú corto con marcas. Devuelve la posición elegida.
pub fn pop(hwnd: HWND, lines: &[Choice], at: POINT) -> Option<usize> {
    // En las pruebas no hay quien pulse: se lee de un archivo
    #[cfg(feature = "prueba")]
    if let Ok(n) = std::fs::read_to_string(std::env::current_exe().ok()?.with_file_name("elige.txt")) {
        return n.trim().parse().ok();
    }
    unsafe {
        let popup = Popup(CreatePopupMenu().ok()?);
        for (i, l) in lines.iter().enumerate() {
            if l.text.is_empty() {
                AppendMenuW(popup.0, MF_SEPARATOR, 0, None).ok()?;
            } else {
                AppendMenuW(popup.0, if l.on { MF_STRING | MF_CHECKED } else { MF_STRING }, i + 1, &HSTRING::from(l.text)).ok()?;
            }
        }
        let _ = SetForegroundWindow(hwnd);
        let id = TrackPopupMenuEx(popup.0, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, at.x, at.y, hwnd, None).0 as usize;
        id.checked_sub(1)
    }
}

pub enum Picked {
    /// Uno de los nuestros, por su posición.
    Ours(usize),
    /// Lo que hace quien enseña el archivo, para poder deshacerlo.
    Verb(String),
    Other,
}

const OURS: u32 = 0x7000;

/// Menú de Windows para esos elementos o, sin ninguno, para el fondo de `folder`. Los de
/// `extra` van arriba.
pub fn menu(hwnd: HWND, paths: &[PathBuf], folder: Option<&Path>, extra: &[&str], at: POINT) -> Result<Picked> {
    unsafe {
        let source = match folder {
            Some(f) if paths.is_empty() => folder_menu(f)?,
            _ => items_menu(hwnd, paths)?,
        };
        let popup = Popup(CreatePopupMenu()?);
        let flags = if paths.is_empty() { CMF_NORMAL } else { CMF_CANRENAME };
        source.QueryContextMenu(popup.0, 0, 1, OURS - 1, flags).ok()?;
        for (i, name) in extra.iter().enumerate() {
            InsertMenuW(popup.0, i as u32, MF_BYPOSITION | MF_STRING, OURS as usize + i, &HSTRING::from(*name))?;
        }
        if !extra.is_empty() {
            InsertMenuW(popup.0, extra.len() as u32, MF_BYPOSITION | MF_SEPARATOR, 0, None)?;
        }
        OPEN.set(Some(source.clone()));
        let _ = SetForegroundWindow(hwnd);
        let id = TrackPopupMenuEx(popup.0, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, at.x, at.y, hwnd, None).0 as u32;
        OPEN.set(None);
        if id >= OURS {
            return Ok(Picked::Ours((id - OURS) as usize));
        }
        if id > 0 {
            let mut name = [0u8; 64];
            let known = source.GetCommandString(id as usize - 1, GCS_VERBA, None, PSTR(name.as_mut_ptr()), name.len() as u32).is_ok();
            let end = name.iter().position(|c| *c == 0).unwrap_or(0);
            let verb = String::from_utf8_lossy(&name[..end]).to_lowercase();
            if known && matches!(verb.as_str(), "rename" | "delete" | "cut" | "copy" | "paste") {
                return Ok(Picked::Verb(verb));
            }
            // El número de la orden viaja en el hueco del nombre, como manda Windows
            invoke(hwnd, &source, PCSTR((id as usize - 1) as *const u8), Some(at))?;
        }
        Ok(Picked::Other)
    }
}

pub fn clipboard(hwnd: HWND) -> Option<String> {
    unsafe {
        OpenClipboard(Some(hwnd)).ok()?;
        let text = GetClipboardData(CF_UNICODETEXT.0 as u32).ok().and_then(|h| {
            let p = GlobalLock(HGLOBAL(h.0)) as *const u16;
            let text = (!p.is_null()).then(|| PCWSTR(p).to_string().ok()).flatten();
            let _ = GlobalUnlock(HGLOBAL(h.0));
            text
        });
        let _ = CloseClipboard();
        text
    }
}

pub fn to_clipboard(hwnd: HWND, text: &str) {
    unsafe {
        let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            let to = GlobalLock(memory) as *mut u16;
            if !to.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), to, wide.len());
                let _ = GlobalUnlock(memory);
                // Desde aquí es de Windows
                let _ = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(memory.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_like_in_windows() {
        for (n, want) in [(0, "0 B"), (1023, "1023 B"), (1536, "1,5 KB"), (12 << 20, "12 MB"), (5 << 40, "5,0 TB")] {
            assert_eq!(size(n), want);
        }
    }

    /// Solo en un Windows de verdad: Wine no sabe hacerlo.
    #[test]
    #[ignore]
    fn windows_offers_its_menus() {
        unsafe { windows::Win32::System::Ole::OleInitialize(None).unwrap() };
        let dir = std::env::temp_dir().join(format!("bt-shell-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("prueba ñ.txt");
        std::fs::write(&a, "").unwrap();
        let popup = |menu: IContextMenu| unsafe {
            let p = Popup(CreatePopupMenu().unwrap());
            menu.QueryContextMenu(p.0, 0, 1, OURS - 1, CMF_CANRENAME).ok().unwrap();
            GetMenuItemCount(Some(p.0))
        };
        assert!(popup(items_menu(HWND::default(), &[a.clone()]).unwrap()) > 3);
        assert!(popup(folder_menu(&dir).unwrap()) > 3);
        assert!(drop_target(&dir).is_ok());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_machine_is_told_from_its_shares() {
        let p = |t: &str| PathBuf::from(t);
        assert!(server(&p(r"\\PC")) && server(&p(r"\\PC\")) && !server(&p(r"\\PC\fotos")) && !server(&p(r"\\?\C:")) && !server(&p(r"C:\")));
        assert_eq!(server_of(&p(r"\\PC\fotos\a")), Some(p(r"\\PC")));
        assert_eq!(server_of(&p(r"C:\a")), None);
    }

    #[test]
    fn a_new_folder_never_replaces_another() {
        let dir = std::env::temp_dir().join(format!("bt-nueva-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (new_folder(&dir).unwrap(), new_folder(&dir).unwrap());
        assert!(a.ends_with("Nueva carpeta") && b.ends_with("Nueva carpeta (2)"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
