//! Qué aplicaciones hay: las ancladas en la barra original y las ventanas abiertas.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use windows::core::{w, Interface, Result, BOOL, HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_FileDescription};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FileOpenDialog, IFileOpenDialog, IShellItem, IShellItem2, IShellLinkW, SHCreateItemFromParsingName,
    SHGetFileInfoW, SHGetKnownFolderItem, ShellLink, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
    FOS_NODEREFERENCELINKS, KF_FLAG_DEFAULT, SHFILEINFOW, SHGFI_DISPLAYNAME, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::sistema::helper;
use crate::barra::anim::FIRST_APP;
use crate::{ajustes, archivos};
use crate::barra::order;
use crate::barra::pins::{self, Pins};
use crate::comun::util::{class_name, from_wide, process_aumid, reg_binary, take_pwstr};

/// Identidad de una aplicación, para agrupar ventanas y casarlas con las ancladas.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppKey {
    /// AppUserModelID; vacío si la aplicación no lo declara.
    pub aumid: String,
    /// Ruta del ejecutable, tal cual.
    pub exe: String,
}

const EXPLORER: &str = "Microsoft.Windows.Explorer";

impl AppKey {
    /// El Explorador de Windows, anclado o abierto.
    fn explorer() -> Self {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
        Self { aumid: EXPLORER.into(), exe: format!(r"{windir}\explorer.exe") }
    }

    pub fn is_explorer(&self) -> bool {
        self.same(&Self::explorer())
    }

    /// Nuestro explorador de archivos.
    pub fn is_files(&self) -> bool {
        self.aumid == archivos::ID
    }

    /// Nuestra ventana de configuración.
    pub fn is_settings(&self) -> bool {
        self.aumid == ajustes::ID
    }

    pub fn same(&self, other: &AppKey) -> bool {
        if !self.aumid.is_empty() && !other.aumid.is_empty() {
            return self.aumid.eq_ignore_ascii_case(&other.aumid);
        }
        if self.exe.is_empty() || other.exe.is_empty() {
            return false;
        }
        let (a, b) = (self.exe.to_lowercase(), other.exe.to_lowercase());
        a == b || versioned_copy(&a, &b) || versioned_copy(&b, &a)
    }

    /// Entornos como Java, y nuestras otras ventanas: el icono que vale es el de la ventana, no el del .exe.
    pub fn is_runtime(&self) -> bool {
        if self.is_files() || self.is_settings() {
            return true;
        }
        let exe = self.exe.to_lowercase();
        [r"\javaw.exe", r"\java.exe", r"\pythonw.exe", r"\python.exe"].iter().any(|r| exe.ends_with(r))
    }
}

/// Discord y similares anclan `App\App.exe`, pero lo que corre es `App\app-1.2\App.exe`.
fn versioned_copy(launcher: &str, running: &str) -> bool {
    let (Some((dir, name)), Some((run_dir, run_name))) = (launcher.rsplit_once('\\'), running.rsplit_once('\\')) else {
        return false;
    };
    name == run_name && run_dir.rsplit_once('\\').is_some_and(|(parent, _)| parent == dir)
}

pub struct App {
    pub id: u32,
    pub key: AppKey,
    pub name: String,
    pub pinned: Option<PathBuf>,
    /// Añadida aquí: su icono es el del acceso directo.
    pub own: bool,
    /// Ventanas en orden Z, la más reciente primero.
    pub windows: Vec<HWND>,
    pub attention: bool,
}

#[derive(Default)]
pub struct Model {
    pub apps: Vec<App>,
    /// Orden elegido arrastrando, también el de las que ahora no están abiertas.
    pub order: Vec<AppKey>,
    /// Las ventanas de nuestro explorador van bajo el icono del de Windows.
    pub own_files: bool,
    /// Lo anclado en la barra de Windows, y lo que aquí cambia.
    links: Vec<Link>,
    pins: Pins,
    keys: HashMap<isize, AppKey>,
    next_id: u32,
}

impl Model {
    pub fn new() -> Self {
        let mut model = Self { next_id: FIRST_APP, pins: Pins::load(), ..Default::default() };
        model.links = windows_links().unwrap_or_else(pinned);
        model.pin_all();
        model
    }

    fn push(&mut self, key: AppKey, name: String, pinned: Option<PathBuf>) -> &mut App {
        let id = self.next_id;
        self.next_id += 1;
        self.apps.push(App { id, key, name, pinned, own: false, windows: Vec::new(), attention: false });
        self.apps.last_mut().unwrap()
    }

    /// Pone en la barra lo que tiene que estar anclado. Lo que deje de estarlo y no tenga
    /// ventanas se irá en `rescan`.
    fn pin_all(&mut self) {
        self.apps.iter_mut().for_each(|a| (a.pinned, a.own) = (None, false));
        let list: Vec<(Link, bool)> = self.pins.merged(&self.links).into_iter().map(|(l, own)| (l.clone(), own)).collect();
        for (link, own) in list {
            match self.apps.iter_mut().find(|a| a.key.same(&link.key)) {
                Some(app) => (app.pinned, app.own, app.name) = (Some(link.path), own, link.name),
                None => self.push(link.key, link.name, Some(link.path)).own = own,
            }
        }
    }

    /// Han cambiado los anclados de Windows.
    pub fn set_links(&mut self, links: Vec<Link>) {
        self.links = links;
        if self.pins.forget(&self.links) {
            self.pins.save();
        }
        self.pin_all();
    }

    /// Ancla algo en esta barra. Devuelve si ha hecho falta.
    pub fn pin(&mut self, link: Link) -> bool {
        let added = self.pins.add(&self.links, link, pins::keep);
        if added {
            self.pins.save();
            self.pin_all();
        }
        added
    }

    pub fn unpin(&mut self, key: &AppKey) {
        self.pins.remove(&self.links, key);
        self.pins.save();
        self.pin_all();
    }

    pub fn is_pinned(&self, key: &AppKey) -> bool {
        self.apps.iter().any(|a| a.pinned.is_some() && a.key.same(key))
    }

    /// Vuelve a leer las ventanas abiertas. Conserva el orden de los botones.
    pub fn rescan(&mut self) {
        self.regroup(open_windows());
    }

    fn regroup(&mut self, windows: Vec<HWND>) {
        self.keys.retain(|h, _| windows.iter().any(|w| w.0 as isize == *h));
        // Sin programa ni identidad (Windows no deja leer el proceso, como el del aviso de
        // administrador) una ventana no se parece ni a sí misma: vuelve al icono que ya tenía, o el
        // número cambiaría en cada repaso y el clic que lo busca no lo encontraría.
        let before: Vec<(isize, u32)> = self
            .apps
            .iter()
            .filter(|a| a.key.aumid.is_empty() && a.key.exe.is_empty())
            .flat_map(|a| a.windows.iter().map(move |h| (h.0 as isize, a.id)))
            .collect();
        for app in &mut self.apps {
            app.windows.clear();
        }
        for hwnd in windows {
            let key = self.keys.entry(hwnd.0 as isize).or_insert_with(|| unsafe { window_key(hwnd) }).clone();
            let key = if self.own_files && key.is_files() { AppKey::explorer() } else { key };
            let was = before.iter().find(|(h, _)| *h == hwnd.0 as isize).map(|(_, id)| *id);
            match self.apps.iter_mut().find(|a| a.key.same(&key) || Some(a.id) == was) {
                Some(app) => app.windows.push(hwnd),
                None => {
                    let name = display_name(&key, hwnd);
                    self.push(key, name, None).windows.push(hwnd);
                }
            }
        }
        self.apps.retain(|a| a.pinned.is_some() || !a.windows.is_empty());
        for app in &mut self.apps {
            app.attention &= !app.windows.is_empty();
        }
        if !self.order.is_empty() {
            // Orden estable: las desconocidas quedan al final, según llegaron
            let order = &self.order;
            self.apps.sort_by_cached_key(|a| order::rank(order, &a.key, AppKey::same));
        }
    }

    /// Lleva una aplicación al puesto `index`, sin guardarlo todavía.
    pub fn move_to(&mut self, id: u32, index: usize) -> bool {
        let Some(from) = self.apps.iter().position(|a| a.id == id) else { return false };
        let index = index.min(self.apps.len() - 1);
        if index != from {
            let app = self.apps.remove(from);
            self.apps.insert(index, app);
        }
        index != from
    }

    /// Da por bueno el orden que se ve.
    pub fn commit_order(&mut self) {
        let now: Vec<AppKey> = self
            .apps
            .iter()
            .map(|a| a.key.clone())
            .filter(|k| !(k.aumid.is_empty() && k.exe.is_empty()))
            .collect();
        self.order = order::merge(&self.order, &now, AppKey::same);
    }

    pub fn get(&self, id: u32) -> Option<&App> {
        self.apps.iter().find(|a| a.id == id)
    }

    pub fn owner_of(&mut self, hwnd: HWND) -> Option<&mut App> {
        let root = unsafe { GetAncestor(hwnd, GA_ROOTOWNER) };
        self.apps.iter_mut().find(|a| a.windows.iter().any(|w| *w == hwnd || *w == root))
    }
}

fn display_name(key: &AppKey, hwnd: HWND) -> String {
    if key.is_files() {
        return "Archivos".into();
    }
    if key.is_settings() {
        return ajustes::TITLE.into();
    }
    match Path::new(&key.exe).file_stem() {
        Some(stem) if !key.exe.to_lowercase().ends_with("applicationframehost.exe") => {
            stem.to_string_lossy().into_owned()
        }
        _ => title(hwnd),
    }
}

pub fn title(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // InternalGetWindowText no envía mensajes: una app colgada no nos bloquea.
    let n = unsafe { InternalGetWindowText(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn cloaked(hwnd: HWND) -> bool {
    let mut value = 0u32;
    unsafe {
        DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut value as *mut u32 as *mut _, 4).is_ok() && value != 0
    }
}

/// Las mismas reglas que usa Windows para decidir qué sale en la barra.
pub fn eligible(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let ex = WINDOW_EX_STYLE(GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32);
        if !ex.contains(WS_EX_APPWINDOW) {
            let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid());
            if owned || ex.contains(WS_EX_TOOLWINDOW) || ex.contains(WS_EX_NOACTIVATE) {
                return false;
            }
        }
        if GetWindowTextLengthW(hwnd) == 0 || cloaked(hwnd) {
            return false;
        }
    }
    !matches!(
        class_name(hwnd).as_str(),
        "Progman" | "WorkerW" | "Windows.UI.Core.CoreWindow" | "XamlExplorerHostIslandWindow"
    )
}

pub fn open_windows() -> Vec<HWND> {
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        if eligible(hwnd) {
            (*(lp.0 as *mut Vec<HWND>)).push(hwnd);
        }
        true.into()
    }
    let mut list: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

/// Lo que ocupa en pantalla cada ventana abierta y sin minimizar.
pub fn window_rects() -> Vec<RECT> {
    open_windows()
        .into_iter()
        .filter_map(|hwnd| unsafe {
            // Las capas que dejan pasar el ratón (superposiciones) no estorban
            let ex = WINDOW_EX_STYLE(GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32);
            if IsIconic(hwnd).as_bool() || ex.contains(WS_EX_TRANSPARENT) {
                return None;
            }
            let mut r = RECT::default();
            let size = size_of::<RECT>() as u32;
            DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, size)
                .or_else(|_| GetWindowRect(hwnd, &mut r))
                .ok()
                .map(|_| r)
        })
        .collect()
}

/// Si dos zonas se pisan de verdad; un par de píxeles de roce no cuentan.
pub fn overlap(a: &RECT, b: &RECT) -> bool {
    a.right.min(b.right) - a.left.max(b.left) > 2 && a.bottom.min(b.bottom) - a.top.max(b.top) > 2
}

/// Chrome, Edge y los demás de su familia, y Firefox, al poner un vídeo a pantalla completa con
/// la ventana maximizada la dejan maximizada y solo le quitan el marco.
fn browser_fullscreen(style: WINDOW_STYLE, class: &str) -> bool {
    style & (WS_CAPTION | WS_THICKFRAME) == WINDOW_STYLE(0) && (class.starts_with("Chrome_WidgetWin_") || class == "MozillaWindowClass")
}

/// Si `hwnd` es una aplicación a pantalla completa, el monitor que ocupa.
pub fn fullscreen_monitor(hwnd: HWND) -> Option<HMONITOR> {
    unsafe {
        if hwnd.is_invalid() || IsIconic(hwnd).as_bool() || !eligible(hwnd) {
            return None;
        }
        // Una ventana maximizada también llena el monitor si no hay hueco reservado, y
        // algunas no tienen marco. Lo que va a pantalla completa deja de estar maximizado,
        // menos en los navegadores.
        let style = WINDOW_STYLE(GetWindowLongPtrW(hwnd, GWL_STYLE) as u32);
        if IsZoomed(hwnd).as_bool() && !browser_fullscreen(style, &class_name(hwnd)) {
            return None;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mut r = RECT::default();
        if !GetMonitorInfoW(monitor, &mut info).as_bool() || GetWindowRect(hwnd, &mut r).is_err() {
            return None;
        }
        let m = info.rcMonitor;
        (r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom).then_some(monitor)
    }
}

unsafe fn window_key(hwnd: HWND) -> AppKey {
    let aumid = SHGetPropertyStoreForWindow::<IPropertyStore>(hwnd).map(|s| store_aumid(&s)).unwrap_or_default();
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    // La identidad del proceso no se ve desde fuera; la clase de la ventana, sí
    let aumid = match class_name(hwnd).as_str() {
        archivos::CLASS_NAME => archivos::ID.into(),
        ajustes::CLASS_NAME => ajustes::ID.into(),
        _ => aumid,
    };
    let exe = exe_of(pid);
    // La carpeta de las de la Tienda cambia con cada versión: lo que vale es su identidad
    let aumid = if aumid.is_empty() && exe.to_lowercase().contains(r"\windowsapps\") {
        process_aumid(pid).unwrap_or_default()
    } else {
        aumid
    };
    AppKey { aumid, exe }
}

/// Programa de la ventana abierta que se identifica así.
pub fn exe_for_aumid(aumid: &str) -> Option<String> {
    open_windows()
        .into_iter()
        .map(|h| unsafe { window_key(h) })
        .find(|k| k.aumid.eq_ignore_ascii_case(aumid) && !k.exe.is_empty())
        .map(|k| k.exe)
}

/// Nombre del programa dueño de una ventana, sin la extensión.
pub fn program_name(hwnd: HWND) -> String {
    let mut pid = 0;
    let exe = unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        exe_of(pid)
    };
    Path::new(&exe).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

unsafe fn store_aumid(store: &IPropertyStore) -> String {
    store
        .GetValue(&PKEY_AppUserModel_ID)
        .and_then(|v| PropVariantToStringAlloc(&v))
        .map(|p| take_pwstr(p))
        .unwrap_or_default()
}

pub unsafe fn exe_of(pid: u32) -> String {
    let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
        return String::new();
    };
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
    let _ = CloseHandle(process);
    if ok.is_ok() { String::from_utf16_lossy(&buf[..len as usize]) } else { String::new() }
}

fn pinned_dir() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(Path::new(&base).join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"))
}

/// Cambia cuando se ancla o se desancla algo en la barra de Windows.
pub fn pinned_stamp() -> Option<SystemTime> {
    pinned_dir()?.metadata().ok()?.modified().ok()
}

/// Accesos directos anclados en la barra original. Solo se leen.
fn pinned_links() -> Vec<PathBuf> {
    let mut links: Vec<PathBuf> = pinned_dir()
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")))
        .collect();
    // El Explorador guarda el orden de la barra en un bloque binario: basta con ver
    // en qué posición aparece el nombre de cada acceso directo.
    let order = reg_binary(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband", "Favorites");
    links.sort_by_key(|p| {
        let name: Vec<u8> = p
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        (order.windows(name.len()).position(|w| w == name).unwrap_or(usize::MAX), p.clone())
    });
    links
}

/// Un acceso directo ya leído, o algo que se abre sin él.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub path: PathBuf,
    pub name: String,
    pub key: AppKey,
    pub args: String,
}

fn pinned() -> Vec<Link> {
    let read = |path: PathBuf| {
        let (mut key, args) = unsafe { read_link(&path) }?;
        if key.exe.is_empty() && (key.aumid.is_empty() || key.aumid == EXPLORER) {
            // El acceso directo del Explorador apunta a un objeto del shell, sin ruta.
            key.exe = AppKey::explorer().exe;
        }
        Some(Link { name: link_name(&path), key, path, args })
    };
    pinned_links().into_iter().filter_map(read).collect()
}

/// El ayudante: cinco textos terminados en cero por cada acceso directo.
pub fn serve_links() {
    helper::answer(&write_links(&pinned()));
}

/// Lo anclado en Windows ahora, leído con el ayudante.
pub fn windows_links() -> Option<Vec<Link>> {
    helper::ask(&["--links".into()]).and_then(|b| parse_links(&b))
}

/// Lee con el ayudante unos archivos que se quieren anclar.
pub fn describe(files: Vec<String>) -> Option<Vec<Link>> {
    helper::ask(&std::iter::once("--acceso".to_string()).chain(files).collect::<Vec<_>>()).and_then(|b| parse_links(&b))
}

/// Pide con el ayudante que se elija un programa o un acceso directo. Espera a la respuesta.
pub fn choose_file() -> Option<Vec<Link>> {
    helper::ask(&["--elegir".into()]).and_then(|b| parse_links(&b))
}

/// El ayudante: qué son esos archivos.
pub fn serve_files(files: &[String]) {
    let links: Vec<Link> = files.iter().map(PathBuf::from).filter(|p| p.is_absolute() && p.exists()).map(file_link).collect();
    helper::answer(&write_links(&links));
}

fn file_link(path: PathBuf) -> Link {
    let kind = |k: &str| path.extension().is_some_and(|e| e.eq_ignore_ascii_case(k));
    let (key, args) = if kind("lnk") {
        unsafe { read_link(&path) }.unwrap_or_default()
    } else if kind("url") {
        // La dirección hace de argumentos: distingue dos páginas que se llamen igual
        let text = std::fs::read(&path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        (AppKey::default(), text.lines().find_map(|l| l.strip_prefix("URL=")).unwrap_or_default().trim().into())
    } else {
        Default::default()
    };
    // Un acceso directo a una carpeta concreta no es el Explorador
    let key = if key.is_explorer() && !args.trim().is_empty() { AppKey::default() } else { key };
    // Un programa se reconoce por su ruta
    let key = if pins::is_file_link(&path) { key } else { AppKey { exe: path.to_string_lossy().into_owned(), ..key } };
    let described = kind("exe").then(|| unsafe { description(&path) }).flatten();
    Link { name: described.unwrap_or_else(|| link_name(&path)), key, path, args }
}

/// El nombre que da el propio programa: «Bloc de notas» y no «notepad».
unsafe fn description(path: &Path) -> Option<String> {
    let item: IShellItem2 = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
    let name = take_pwstr(item.GetString(&PKEY_FileDescription).ok()?);
    Some(name.trim().to_string()).filter(|n| !n.is_empty())
}

/// El ayudante: deja elegir un archivo. Sin elección no contesta nada.
pub fn serve_choice() {
    let chosen = unsafe { ask_file() }.unwrap_or_default();
    helper::answer(&write_links(&chosen.into_iter().map(file_link).collect::<Vec<_>>()));
}

unsafe fn ask_file() -> Result<Vec<PathBuf>> {
    let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
    // Se quiere el acceso directo, no aquello a lo que apunta
    dialog.SetOptions(dialog.GetOptions()? | FOS_NODEREFERENCELINKS | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM | FOS_ALLOWMULTISELECT)?;
    dialog.SetTitle(w!("Añadir a la barra de tareas"))?;
    dialog.SetOkButtonLabel(w!("Añadir"))?;
    dialog.SetFileTypes(&[
        COMDLG_FILTERSPEC { pszName: w!("Programas y accesos directos"), pszSpec: w!("*.exe;*.lnk;*.url;*.appref-ms;*.bat;*.cmd") },
        COMDLG_FILTERSPEC { pszName: w!("Todos los archivos"), pszSpec: w!("*.*") },
    ])?;
    if let Ok(desktop) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None) {
        let _ = dialog.SetDefaultFolder(&desktop);
    }
    dialog.Show(None)?;
    let items = dialog.GetResults()?;
    (0..items.GetCount()?).map(|i| Ok(take_pwstr(items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?).into())).collect()
}

/// Cómo se vuelve a abrir una aplicación que está abierta.
pub fn target_of(key: &AppKey) -> PathBuf {
    // Las de la Tienda, por su identidad: la ruta cambia con cada versión
    if key.exe.is_empty() || key.aumid.contains('!') || key.exe.to_lowercase().ends_with("applicationframehost.exe") {
        format!(r"shell:AppsFolder\{}", key.aumid).into()
    } else {
        key.exe.as_str().into()
    }
}

/// La identidad de una aplicación del menú de inicio, a partir de la que le da el shell.
pub fn start_key(id: &str, target: &str) -> AppKey {
    // Estas se las inventa Windows: ninguna ventana se presenta con ellas
    let made_up = id.contains('\\') || id.starts_with("Microsoft.AutoGenerated.");
    AppKey { aumid: if made_up { String::new() } else { id.into() }, exe: target.into() }
}

/// Si esa entrada del menú de inicio es el Explorador de Windows. Solo por su identidad: un acceso
/// directo a `explorer.exe` puede llevar una carpeta u otros argumentos.
/// Whether that Start entry is the Windows Explorer. By identity only: a shortcut to
/// `explorer.exe` may carry a folder or other arguments.
pub fn starts_explorer(id: &str) -> bool {
    id.eq_ignore_ascii_case(EXPLORER)
}

fn write_links(links: &[Link]) -> Vec<u8> {
    let mut out = Vec::new();
    for l in links {
        for text in [&l.path.to_string_lossy(), l.name.as_str(), &l.key.aumid, &l.key.exe, &l.args] {
            out.extend(text.bytes().filter(|b| *b != 0));
            out.push(0);
        }
    }
    out
}

fn parse_links(bytes: &[u8]) -> Option<Vec<Link>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let fields: Vec<&str> = text.split_terminator('\0').collect();
    let whole = fields.len() % 5 == 0 && (text.is_empty() || text.ends_with('\0'));
    whole.then(|| {
        fields
            .chunks_exact(5)
            .map(|f| Link {
                path: f[0].into(),
                name: f[1].into(),
                key: AppKey { aumid: f[2].into(), exe: f[3].into() },
                args: f[4].into(),
            })
            .collect()
    })
}

/// Nombre del acceso directo en el idioma de Windows, no el del archivo.
fn link_name(path: &Path) -> String {
    let mut info = SHFILEINFOW::default();
    unsafe {
        let size = size_of::<SHFILEINFOW>() as u32;
        SHGetFileInfoW(&HSTRING::from(path), Default::default(), Some(&mut info), size, SHGFI_DISPLAYNAME);
    }
    let name = from_wide(&info.szDisplayName);
    match name.trim_end_matches(".lnk") {
        "" => path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
        name => name.to_string(),
    }
}

/// A qué aplicación lleva un acceso directo, y con qué argumentos.
pub unsafe fn read_link(path: &Path) -> Option<(AppKey, String)> {
    let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
    link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(path), STGM_READ).ok()?;
    let mut buf = [0u16; 1024];
    let _ = link.GetPath(&mut buf, std::ptr::null_mut(), 0);
    let exe = from_wide(&buf);
    let aumid = link.cast::<IPropertyStore>().map(|s| store_aumid(&s)).unwrap_or_default();
    let mut args = [0u16; 2048];
    let _ = link.GetArguments(&mut args);
    Some((AppKey { aumid, exe }, from_wide(&args)))
}

/// Archivo al que apunta un acceso directo.
pub unsafe fn link_target(path: &Path) -> Option<String> {
    let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
    link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(path), STGM_READ).ok()?;
    let mut buf = [0u16; 1024];
    link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
    Some(from_wide(&buf))
}

/// Icono que la propia ventana declara, sin esperar a las que no responden.
pub fn own_icon(hwnd: HWND) -> Option<HICON> {
    unsafe {
        for kind in [ICON_BIG, ICON_SMALL2] {
            let mut result = 0usize;
            let sent = SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                Duration::from_millis(50).as_millis() as u32,
                Some(&mut result),
            );
            if sent.0 != 0 && result != 0 {
                return Some(HICON(result as *mut _));
            }
        }
        let class = GetClassLongPtrW(hwnd, GCLP_HICON);
        (class != 0).then(|| HICON(class as *mut _))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_maximized_browser_without_a_frame_is_fullscreen() {
        // Estilos leídos de Chrome, maximizado y con un vídeo a pantalla completa
        let (maximized, full) = (WINDOW_STYLE(0x17CF0000), WINDOW_STYLE(0x170B0000));
        assert!(browser_fullscreen(full, "Chrome_WidgetWin_1") && !browser_fullscreen(maximized, "Chrome_WidgetWin_1"));
        assert!(browser_fullscreen(full, "MozillaWindowClass") && !browser_fullscreen(full, "OtraClase"));
    }
    use windows::Win32::Foundation::RECT;

    #[test]
    fn a_window_of_an_unreadable_process_keeps_its_icon() {
        // Así sale el aviso de administrador en espera: Windows no deja leer su programa
        let mut model = Model { next_id: FIRST_APP, ..Default::default() };
        let (waiting, other) = (HWND(0x51 as _), HWND(0x52 as _));
        for h in [waiting, other] {
            model.keys.insert(h.0 as isize, AppKey { aumid: String::new(), exe: String::new() });
        }
        model.regroup(vec![waiting, other]);
        let id = |m: &Model, h: HWND| m.apps.iter().find(|a| a.windows.contains(&h)).map(|a| a.id);
        let (first, second) = (id(&model, waiting), id(&model, other));
        assert!(first.is_some() && first != second, "cada una en su icono");
        model.regroup(vec![waiting, other]);
        model.regroup(vec![waiting, other]);
        assert_eq!(id(&model, waiting), first, "el clic busca el icono por su número");
        assert_eq!(id(&model, other), second);
    }


    #[test]
    fn touching_edges_do_not_count_as_overlap() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        let bar = r(500, 1012, 1400, 1068);
        assert!(overlap(&bar, &r(0, 0, 1920, 1080)));
        assert!(!overlap(&bar, &r(0, 0, 1920, 1013)));
        assert!(!overlap(&bar, &r(0, 0, 400, 1080)));
    }

    #[test]
    fn links_survive_the_trip() {
        let link = Link { path: r"C:\ñandú\a b.lnk".into(), name: "Ñandú".into(), key: key("", r"C:\x.exe"), args: "-a \"b c\"".into() };
        let bytes = write_links(&[link, Link { path: "b".into(), name: String::new(), key: key("id", ""), args: String::new() }]);
        let back = parse_links(&bytes).unwrap();
        assert_eq!((back.len(), back[0].name.as_str(), back[1].key.aumid.as_str()), (2, "Ñandú", "id"));
        assert_eq!((back[0].path.to_str(), back[0].args.as_str()), (Some(r"C:\ñandú\a b.lnk"), "-a \"b c\""));
        assert!(back[1].key.exe.is_empty() && parse_links(&[]).unwrap().is_empty());
        assert!(parse_links(&bytes[..bytes.len() - 1]).is_none() && parse_links(b"a\0b\0").is_none());
    }

    fn key(aumid: &str, exe: &str) -> AppKey {
        AppKey { aumid: aumid.into(), exe: exe.into() }
    }

    #[test]
    fn apps_are_matched_by_id_and_then_by_path() {
        assert!(key("", r"C:\A.exe").same(&key("", r"c:\a.EXE")));
        assert!(key("Chrome", r"C:\c.exe").same(&key("", r"C:\c.exe")));
        assert!(!key("Chrome", r"C:\c.exe").same(&key("Chrome.app1", r"C:\c.exe")));
        assert!(!key("", "").same(&key("", "")));
    }

    #[test]
    fn apps_can_be_opened_again() {
        let t = |a: &str, e: &str| target_of(&key(a, e)).to_string_lossy().into_owned();
        assert_eq!(t("", r"C:\a.exe"), r"C:\a.exe");
        assert_eq!(t("Bloc!App", r"C:\Program Files\WindowsApps\Bloc_1\b.exe"), r"shell:AppsFolder\Bloc!App");
        assert_eq!(t("Calc!App", r"C:\Windows\System32\ApplicationFrameHost.exe"), r"shell:AppsFolder\Calc!App");
        assert_eq!(start_key(r"{6D80}\x.exe", r"C:\x.exe"), key("", r"C:\x.exe"));
        assert_eq!(start_key("Chrome", r"C:\c.exe"), key("Chrome", r"C:\c.exe"));
    }

    #[test]
    fn our_files_are_not_the_bar_nor_the_explorer() {
        let (ours, bar) = (key(archivos::ID, r"C:\b\BetterTask.exe"), key("Otra", r"C:\b\BetterTask.exe"));
        assert!(ours.is_files() && ours.is_runtime() && !ours.is_explorer() && !ours.same(&bar));
        assert!(AppKey::explorer().is_explorer() && key("", &AppKey::explorer().exe).is_explorer());
        assert!(!key("Microsoft.Windows.ControlPanel", &AppKey::explorer().exe).is_explorer());
    }

    #[test]
    fn only_the_explorer_itself_starts_ours() {
        assert!(starts_explorer("Microsoft.Windows.Explorer") && starts_explorer("microsoft.windows.explorer"));
        for id in ["", "Microsoft.Windows.ControlPanel", "Microsoft.AutoGenerated.{1234}", r"{F38BF404}\explorer.exe", archivos::ID] {
            assert!(!starts_explorer(id), "{id}");
        }
    }

    #[test]
    fn a_pinned_launcher_matches_its_versioned_copy() {
        let pin = key("com.squirrel.Discord.Discord", r"C:\u\Discord\Discord.exe");
        assert!(pin.same(&key("", r"C:\u\Discord\app-1.0\Discord.exe")));
        assert!(key("", r"C:\u\Discord\app-1.0\Discord.exe").same(&pin));
        assert!(!pin.same(&key("", r"C:\u\Discord\app-1.0\Update.exe")));
        assert!(!pin.same(&key("", r"C:\otro\Discord.exe")));
    }
}
