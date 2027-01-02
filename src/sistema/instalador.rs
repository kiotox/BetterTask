//! Instalar y desinstalar.
//!
//! El instalador es este mismo programa con «Instalador» en el nombre: se copia a sí mismo en la
//! carpeta de programas del usuario, sin permisos de administrador, y se apunta en «Aplicaciones
//! instaladas». Lo que se quita al desinstalar son archivos con nombre conocido: una carpeta no
//! se borra nunca con lo que tenga dentro.

use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use windows::core::{w, Interface, BOOL, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, S_FALSE, S_OK, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Shell::{FOLDERID_Programs, IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::barra::{app, winlist};
use crate::comun::util::{class_name, from_wide, log, reg_string, wide};
use crate::sistema::wine;
use crate::sistema::{guard, startup};
use crate::{ajustes, archivos, archivos::shell};

const NAME: &str = "BetterTask";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\BetterTask";

/// Lo elegido por la persona: viaja a una instalación nueva y solo se borra si se pide.
const SETTINGS: [&str; 6] = [
    "BetterTask.ini", "BetterTask.orden", "BetterTask.posiciones", "BetterTask.anclados", "BetterTask.inicio",
    "BetterTask-archivos.ini",
];
/// Copias de los accesos directos añadidos a la barra.
const LINKS: &str = "BetterTask.accesos";
/// Se rehacen solos.
const LEFTOVERS: [&str; 3] = ["BetterTask.aplicaciones", "BetterTask.log", "BetterTask-archivos.log"];

const PATIENCE: Duration = Duration::from_secs(15);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const DONE: i32 = 0;
const FAILED: i32 = 1;
const CANCELLED: i32 = 2;

/// Si el programa se ha abierto con el nombre del instalador.
pub fn named() -> bool {
    std::env::current_exe().is_ok_and(|exe| is_installer(&exe))
}

/// Vale también con lo que añade el navegador, como «BetterTask-Instalador (1).exe».
fn is_installer(exe: &Path) -> bool {
    exe.file_stem().is_some_and(|n| n.to_string_lossy().to_lowercase().contains("instalador"))
}

fn has(args: &[String], what: &str) -> bool {
    args.iter().any(|a| a == what)
}

/// `--callado` no pregunta ni enseña nada; con él valen `--sin-inicio` y `--sin-abrir`.
pub fn install(args: &[String]) -> i32 {
    let quiet = has(args, "--callado");
    let Some(folder) = home() else {
        return fail(quiet, "No se ha podido instalar BetterTask", "Windows no dice cuál es la carpeta de programas de tu usuario.");
    };
    let before = reg_string(UNINSTALL, "DisplayVersion");
    let update = !before.is_empty() && folder.join(guard::BAR).exists();
    let mut at_logon = if update { startup::enabled() } else { !has(args, "--sin-inicio") };
    if !quiet {
        let (title, button) = match update {
            false => ("Instalar BetterTask".to_string(), "Instalar"),
            true if before == VERSION => (format!("Volver a instalar BetterTask {VERSION}"), "Instalar"),
            true => (format!("Actualizar BetterTask de la {before} a la {VERSION}"), "Actualizar"),
        };
        // Una copia que se usaba sin instalar
        let other = bar().or_else(startup::target).filter(|exe| !update && exe.exists());
        let from = other.as_deref().and_then(Path::parent).filter(|f| !same(f, &folder)).map(|f| {
            format!("Se cerrará la que usas ahora y se copiarán sus ajustes. Su carpeta no se toca: {}", f.display())
        });
        let text = if let Some(from) = &from {
            from
        } else if update {
            "Tus ajustes se conservan. Las ventanas abiertas de BetterTask se cerrarán."
        } else {
            "Se instala solo para tu usuario, sin permisos de administrador.\n\nMientras BetterTask esté abierta sustituye a la barra de tareas de Windows, que vuelve al cerrarla."
        };
        let page = Page { title: &title, text, button: Some(button), check: Some("Iniciar con Windows"), checked: at_logon, ..Default::default() };
        let (go, checked) = page.show();
        if !go {
            return CANCELLED;
        }
        at_logon = checked;
    }
    let was_open = loop {
        let to = folder.clone();
        match with_progress(quiet, "Instalando BetterTask…", move || put(&to, at_logon)) {
            Ok(open) => break open,
            Err(why) if quiet => return complain(&why),
            Err(why) => {
                let page = Page { title: "No se ha podido instalar BetterTask", text: &why, button: Some("Reintentar"), bad: true, ..Default::default() };
                if !page.show().0 {
                    return FAILED;
                }
            }
        }
    };
    let exe = folder.join(guard::BAR);
    // Si ya estaba abierta, vuelve sola
    if quiet {
        if !has(args, "--sin-abrir") {
            guard::detached(&exe, &[]);
        }
        return DONE;
    }
    if was_open {
        guard::detached(&exe, &[]);
    }
    let text = "La encontrarás en el menú de inicio. Se desinstala como cualquier programa, en Configuración, Aplicaciones instaladas.";
    let page = Page { title: &format!("BetterTask {VERSION} está instalada"), text, button: (!was_open).then_some("Abrir BetterTask"), closes: true, ..Default::default() };
    if page.show().0 && !was_open {
        guard::detached(&exe, &[]);
    }
    DONE
}

/// `--callado` no pregunta ni enseña nada; con él, `--ajustes` borra también los ajustes.
pub fn uninstall(args: &[String]) -> i32 {
    let quiet = has(args, "--callado");
    let mut forget = has(args, "--ajustes");
    let Ok(exe) = std::env::current_exe() else { return FAILED };
    let folder = exe.parent().unwrap_or(&exe).to_path_buf();
    // Solo se desinstala lo que se instaló: no la copia de otra carpeta
    if !same(Path::new(&reg_string(UNINSTALL, "InstallLocation")), &folder) {
        return fail(quiet, "Esta copia no está instalada", "Se puede borrar su carpeta con BetterTask cerrada.");
    }
    if !quiet {
        let page = Page {
            title: "Desinstalar BetterTask", text: "Se cerrará y volverá la barra de tareas de Windows.",
            button: Some("Desinstalar"), check: Some("Borrar también mis ajustes"), ..Default::default()
        };
        let (go, checked) = page.show();
        if !go {
            return CANCELLED;
        }
        forget = checked;
    }
    let had_key = wine::claimed();
    let from = folder.clone();
    let away = match with_progress(quiet, "Desinstalando BetterTask…", move || take_away(&from, forget)) {
        Ok(away) => away,
        Err(why) => return fail(quiet, "No se ha podido desinstalar BetterTask", &why),
    };
    if !quiet {
        let kept = format!("Tus ajustes siguen en {}, por si vuelves a instalarla.", folder.display());
        let page = Page { title: "BetterTask se ha desinstalado", text: if had_key { "Win+E volverá a abrir el Explorador cuando vuelvas a iniciar sesión." } else if forget { "" } else { &kept }, closes: true, ..Default::default() };
        page.show();
    }
    erase_after(&away);
    DONE
}

fn home() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs").join(NAME))
}

/// Los accesos del menú de inicio: nombre, argumento y descripción.
const SHORTCUTS: [(&str, &str, &str); 2] = [
    ("BetterTask.lnk", "", "Barra de tareas BetterTask"),
    ("Configuración de BetterTask.lnk", ajustes::OPEN, "Cambia el aspecto y el comportamiento de la barra"),
];

fn shortcut(name: &str) -> Option<PathBuf> {
    Some(shell::known(&FOLDERID_Programs)?.join(name))
}

/// Windows no distingue mayúsculas en las rutas.
fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

/// Instala o actualiza. Devuelve si la barra estaba abierta.
fn put(folder: &Path, at_logon: bool) -> Result<bool, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = folder.join(guard::BAR);
    let before = bar().or_else(startup::target);
    let was_open = bar().is_some();
    // Si solo quedaba quien atiende Win+E, hay que reponerlo al terminar
    let kept = wine::keeping() && !was_open;
    let done = replace(&me, folder, &exe, before, was_open, at_logon);
    // Una sola salida para todos los finales, buenos o malos. Con el programa que instala, que
    // seguro que sabe hacerlo: el que queda puede ser uno de antes
    if kept && !wine::keeping() && !guard::hold(&me, folder) {
        log("Win+E: no se ha podido reponer el vigilante");
    }
    done.map(|_| was_open)
}

fn replace(me: &Path, folder: &Path, exe: &Path, before: Option<PathBuf>, was_open: bool, at_logon: bool) -> Result<(), String> {
    close(folder, true)?;
    let copied = copy(me, exe, folder);
    if let Err(e) = copied {
        // Quien estaba usando la de antes no se queda sin ella
        if let Some(old) = before.filter(|old| was_open && old.exists()) {
            guard::detached(&old, &[]);
        }
        return Err(format!("No se ha podido escribir en {}.\n\n{e}", folder.display()));
    }
    if let Some(old) = before.as_deref().and_then(Path::parent).filter(|old| !same(old, folder)) {
        bring_settings(old, folder);
    }
    register(folder, exe).map_err(|e| format!("No se ha podido apuntar en Aplicaciones instaladas.\n\n{e}"))?;
    // Sin acceso directo se puede usar igual. Si ya hay uno con ese nombre, es el nuestro de
    // antes, que ya vale, o de la persona
    for (name, arg, about) in SHORTCUTS {
        if let Some(link) = shortcut(name).filter(|l| !l.exists()) {
            let _ = make_link(exe, arg, about, &link);
        }
    }
    // Sin devolver Win+E no se deja de arrancar: no habría quien lo atendiera. Si ya estaba
    // apagado, no se enciende
    // Startup stays on if Win+E cannot be given back, but is never turned on if it was off
    let at_logon = at_logon || (startup::enabled() && !wine::release());
    startup::set_for(exe, at_logon);
    if !startup::enabled() {
        wine::release();
    }
    Ok(())
}

/// Se escribe aparte y se cambia de una vez: si se corta, sigue la que había. No vale copiar el
/// archivo tal cual, porque se llevaría la marca de «bajado de internet» y Windows preguntaría
/// cada vez que se abriera.
fn copy(me: &Path, exe: &Path, folder: &Path) -> io::Result<()> {
    if same(me, exe) {
        return Ok(());
    }
    std::fs::create_dir_all(folder)?;
    let new = exe.with_extension("nuevo");
    std::fs::write(&new, std::fs::read(me)?)?;
    // El de antes puede tardar un momento en soltarse después de cerrar sus ventanas
    let mut moved = std::fs::rename(&new, exe);
    for _ in 0..20 {
        if moved.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
        moved = std::fs::rename(&new, exe);
    }
    moved.inspect_err(|_| {
        let _ = std::fs::remove_file(&new);
    })
}

/// Trae los ajustes de una copia que se usaba desde otra carpeta, que se queda como está. Si
/// aquí ya hay ajustes, mandan esos.
fn bring_settings(old: &Path, new: &Path) {
    if SETTINGS.iter().any(|f| new.join(f).exists()) {
        return;
    }
    for file in SETTINGS.iter().filter(|f| old.join(f).exists()) {
        let _ = std::fs::copy(old.join(file), new.join(file));
    }
    let Ok(links) = std::fs::read_dir(old.join(LINKS)) else { return };
    let _ = std::fs::create_dir_all(new.join(LINKS));
    for link in links.flatten() {
        let _ = std::fs::copy(link.path(), new.join(LINKS).join(link.file_name()));
    }
}

/// Devuelve dónde ha quedado este programa, que no puede borrarse a sí mismo.
fn take_away(folder: &Path, forget: bool) -> Result<PathBuf, String> {
    close(folder, false)?;
    let exe = folder.join(guard::BAR);
    // Win+E vuelve a ser del Explorador la próxima vez que arranque. Si no se puede devolver, no
    // se desinstala: quedaría sin nadie
    if !wine::release() {
        // Se queda instalada, arrancando con Windows como antes, y atendiéndolo
        if !guard::hold(&exe, folder) {
            // Sin vigilante, que lo atienda la barra
            guard::detached(&exe, &[]);
        }
        return Err("No se ha podido devolver Win+E a Windows. Quita la letra E del valor DisabledHotkeys, en HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced, y vuelve a probar.".into());
    }
    wine::forget();
    // El inicio con Windows puede ser de otra copia
    if startup::target().is_some_and(|t| same(&t, &exe)) {
        startup::set_for(&exe, false);
    }
    // Un programa abierto no se puede borrar, pero sí llevar a otra carpeta de la misma unidad
    let away = std::env::temp_dir().join(format!("BetterTask-{}.exe", std::process::id()));
    let _ = std::env::set_current_dir(std::env::temp_dir());
    std::fs::rename(&exe, &away).map_err(|e| format!("No se ha podido borrar {}.\n\n{e}", exe.display()))?;
    for file in LEFTOVERS.iter().chain([&guard::GUARD]) {
        let _ = std::fs::remove_file(folder.join(file));
    }
    if forget {
        for file in SETTINGS {
            let _ = std::fs::remove_file(folder.join(file));
        }
        let _ = std::fs::remove_dir_all(folder.join(LINKS));
    }
    // Solo si ha quedado vacía
    let _ = std::fs::remove_dir(folder);
    for (name, arg, _) in SHORTCUTS {
        if let Some(link) = shortcut(name).filter(|l| leads_to(l, &exe, arg)) {
            let _ = std::fs::remove_file(link);
        }
    }
    let key = wide(UNINSTALL);
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()));
    }
    Ok(away)
}

/// Lo borra un momento después de que este programa haya terminado.
fn erase_after(exe: &Path) {
    let line = format!("/d /c \"ping -n 3 127.0.0.1 >nul & del /f /q \"{}\"\"", exe.display());
    let _ = Command::new("cmd.exe").raw_arg(line).creation_flags(CREATE_NO_WINDOW).spawn();
}

/// La barra que está abierta, sea de la carpeta que sea.
fn bar() -> Option<PathBuf> {
    unsafe {
        let hwnd = FindWindowW(app::CONTROLLER_CLASS, None).ok()?;
        let exe = winlist::exe_of(owner(hwnd));
        (!exe.is_empty()).then(|| exe.into())
    }
}

unsafe fn owner(hwnd: HWND) -> u32 {
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    pid
}

/// Pide a los de esa carpeta que se cierren como siempre y los espera. Con `any_bar`, también a
/// la barra de otra carpeta: solo puede haber una. No se cierra nada a la fuerza.
fn close(folder: &Path, any_bar: bool) -> Result<(), String> {
    let mine = std::process::id();
    let ours = || -> Vec<u32> {
        let bar = bar().filter(|_| any_bar);
        processes()
            .into_iter()
            .filter(|(pid, _)| *pid != mine)
            .filter(|(pid, name)| {
                let exe = PathBuf::from(unsafe { winlist::exe_of(*pid) });
                exe.parent().is_some_and(|f| same(f, folder))
                    // El de otra copia, que aún tiene que devolver la barra de Windows. Sin ruta es de otra persona
                    || any_bar && name.eq_ignore_ascii_case(guard::GUARD) && !exe.as_os_str().is_empty()
                    || bar.as_ref().is_some_and(|b| same(b, &exe)) && !apart_only(*pid)
            })
            .map(|(pid, _)| pid)
            .collect()
    };
    let start = Instant::now();
    let mut asked: Vec<u32> = Vec::new();
    loop {
        let open = ours();
        if open.is_empty() {
            return Ok(());
        }
        let new: Vec<u32> = open.iter().copied().filter(|p| !asked.contains(p)).collect();
        for (hwnd, pid, _) in windows().into_iter().filter(|w| new.contains(&w.1)) {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            asked.push(pid);
        }
        if start.elapsed() > PATIENCE {
            return Err("BetterTask sigue abierta. Ciérrala, también las ventanas de su explorador de archivos, y vuelve a probar.".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Las ventanas propias que saben cerrarse: el centro de la barra y, aparte, las del explorador
/// y la de configuración.
fn windows() -> Vec<(HWND, u32, bool)> {
    unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> BOOL {
        let class = class_name(hwnd);
        let apart = class == archivos::CLASS_NAME || class == ajustes::CLASS_NAME;
        let named = |c: PCWSTR| class == c.to_string().unwrap_or_default();
        if apart || named(app::CONTROLLER_CLASS) || named(wine::KEEPER_CLASS) {
            (*(found.0 as *mut Vec<(HWND, u32, bool)>)).push((hwnd, owner(hwnd), apart));
        }
        BOOL(1)
    }
    let mut found = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut found as *mut _ as isize));
    }
    found
}

fn apart_only(pid: u32) -> bool {
    windows().iter().any(|w| w.1 == pid && w.2)
}

/// Los procesos con nuestros nombres.
fn processes() -> Vec<(u32, String)> {
    let mut found = Vec::new();
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(list, &mut entry);
        while more.is_ok() {
            let name = from_wide(&entry.szExeFile);
            if [guard::BAR, guard::GUARD].iter().any(|n| name.eq_ignore_ascii_case(n)) {
                found.push((entry.th32ProcessID, name));
            }
            more = Process32NextW(list, &mut entry);
        }
        let _ = CloseHandle(list);
    }
    found
}

fn register(folder: &Path, exe: &Path) -> windows::core::Result<()> {
    let (folder_text, exe_text) = (folder.to_string_lossy(), exe.to_string_lossy());
    let size = std::fs::metadata(exe).map_or(0, |m| (m.len() / 1024) as u32);
    let texts = [
        ("DisplayName", NAME.to_string()),
        ("DisplayVersion", VERSION.to_string()),
        ("DisplayIcon", exe_text.to_string()),
        ("Publisher", NAME.to_string()),
        ("InstallLocation", folder_text.to_string()),
        ("UninstallString", format!("\"{exe_text}\" --desinstalar")),
        ("QuietUninstallString", format!("\"{exe_text}\" --desinstalar --callado")),
    ];
    let key = wide(UNINSTALL);
    let put = |name: &str, kind: REG_VALUE_TYPE, data: &[u8]| unsafe {
        let name = wide(name);
        RegSetKeyValueW(
            HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), kind.0, Some(data.as_ptr() as *const _), data.len() as u32,
        )
        .ok()
    };
    for (name, text) in &texts {
        let bytes: Vec<u8> = wide(text).into_iter().flat_map(u16::to_le_bytes).collect();
        put(name, REG_SZ, &bytes)?;
    }
    // «Modificar» y «Reparar» no hacen falta: basta con volver a abrir el instalador
    for (name, number) in [("EstimatedSize", size), ("NoModify", 1), ("NoRepair", 1)] {
        put(name, REG_DWORD, &number.to_le_bytes())?;
    }
    Ok(())
}

fn make_link(exe: &Path, arg: &str, about: &str, link: &Path) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let new: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        new.SetPath(&HSTRING::from(exe))?;
        new.SetArguments(&HSTRING::from(arg))?;
        new.SetDescription(&HSTRING::from(about))?;
        if let Some(folder) = exe.parent() {
            new.SetWorkingDirectory(&HSTRING::from(folder))?;
        }
        new.cast::<IPersistFile>()?.Save(&HSTRING::from(link), true)
    }
}

/// Si el acceso directo es el que pone `make_link`, y no uno con su nombre que abre otra cosa.
fn leads_to(link: &Path, exe: &Path, arg: &str) -> bool {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        winlist::read_link(link).is_some_and(|(app, args)| same(Path::new(&app.exe), exe) && args.trim() == arg)
    }
}

fn complain(why: &str) -> i32 {
    eprintln!("{why}");
    FAILED
}

fn fail(quiet: bool, title: &str, why: &str) -> i32 {
    if quiet {
        return complain(why);
    }
    Page { title, text: why, closes: true, bad: true, ..Default::default() }.show();
    FAILED
}

/// Hace el trabajo en otro hilo. Si tarda, enseña que sigue en ello.
fn with_progress<T: Send + 'static>(quiet: bool, title: &str, work: impl FnOnce() -> T + Send + 'static) -> T {
    let work = std::thread::spawn(work);
    let start = Instant::now();
    while !quiet && !work.is_finished() && start.elapsed() < Duration::from_millis(400) {
        std::thread::sleep(Duration::from_millis(10));
    }
    if !quiet && !work.is_finished() {
        let finished = || work.is_finished();
        Page { title, closes: true, until: Some(&finished), ..Default::default() }.show();
    }
    work.join().unwrap_or_else(|_| std::process::exit(FAILED))
}

/// Un cuadro de diálogo de Windows, con el icono de la barra.
#[derive(Default)]
struct Page<'a> {
    title: &'a str,
    text: &'a str,
    button: Option<&'a str>,
    check: Option<&'a str>,
    checked: bool,
    /// El otro botón es «Cerrar» y no «Cancelar».
    closes: bool,
    bad: bool,
    /// Enseña una barra de progreso y se cierra solo cuando esto se cumple.
    until: Option<&'a dyn Fn() -> bool>,
}

const GO: i32 = 100;

type TaskDialog = unsafe extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut BOOL) -> HRESULT;

impl Page<'_> {
    /// Devuelve si se ha pulsado el botón y cómo ha quedado la casilla.
    fn show(&self) -> (bool, bool) {
        let [title, text, button, check] = [self.title, self.text, self.button.unwrap_or_default(), self.check.unwrap_or_default()].map(wide);
        let part = |t: &[u16]| if t.len() > 1 { PCWSTR(t.as_ptr()) } else { PCWSTR::null() };
        let buttons = [TASKDIALOG_BUTTON { nButtonID: GO, pszButtonText: part(&button) }];
        let mut flags = TDF_ALLOW_DIALOG_CANCELLATION;
        if self.checked {
            flags.0 |= TDF_VERIFICATION_FLAG_CHECKED.0;
        }
        if self.until.is_some() {
            flags.0 |= TDF_SHOW_MARQUEE_PROGRESS_BAR.0 | TDF_CALLBACK_TIMER.0;
        }
        let mut config = TASKDIALOGCONFIG {
            cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
            dwCommonButtons: if self.closes { TDCBF_CLOSE_BUTTON } else { TDCBF_CANCEL_BUTTON },
            pszWindowTitle: w!("BetterTask"),
            pszMainInstruction: part(&title),
            pszContent: part(&text),
            cButtons: self.button.is_some() as u32,
            pButtons: buttons.as_ptr(),
            nDefaultButton: if self.button.is_some() { GO } else { 0 },
            pszVerificationText: part(&check),
            pfCallback: Some(progress),
            lpCallbackData: &self.until as *const _ as isize,
            ..Default::default()
        };
        unsafe {
            if self.bad {
                config.Anonymous1.pszMainIcon = TD_ERROR_ICON;
            } else if let Some(icon) = GetModuleHandleW(None).ok().and_then(|me| LoadIconW(Some(me.into()), PCWSTR(1 as *const u16)).ok()) {
                config.Anonymous1.hMainIcon = icon;
                flags.0 |= TDF_USE_HICON_MAIN.0;
            }
            config.dwFlags = flags;
            // Solo existe en la versión moderna de los controles, que hay que pedir antes: con
            // enlazarla sin más, el programa no llegaría a abrirse
            app::use_modern_controls();
            let show = LoadLibraryW(w!("comctl32.dll")).ok().and_then(|dll| GetProcAddress(dll, windows::core::s!("TaskDialogIndirect")));
            let Some(show) = show else { return self.show_plain() };
            let show: TaskDialog = std::mem::transmute(show);
            let (mut pressed, mut checked) = (0, BOOL(0));
            if show(&config, &mut pressed, std::ptr::null_mut(), &mut checked).is_err() {
                return self.show_plain();
            }
            (pressed == GO, checked.as_bool())
        }
    }

    /// Lo mismo con el cuadro más sencillo que hay. La casilla se queda como estaba.
    fn show_plain(&self) -> (bool, bool) {
        if self.until.is_some() {
            return (false, false);
        }
        let mut text = wide(&format!("{}\n\n{}", self.title, self.text));
        text.push(0);
        let kind = if self.button.is_some() { MB_OKCANCEL } else { MB_OK };
        let pressed = unsafe { MessageBoxW(None, PCWSTR(text.as_ptr()), w!("BetterTask"), kind) };
        (self.button.is_some() && pressed == IDOK, self.checked)
    }
}

unsafe extern "system" fn progress(hwnd: HWND, what: TASKDIALOG_NOTIFICATIONS, _: WPARAM, _: LPARAM, until: isize) -> HRESULT {
    let Some(finished) = *(until as *const Option<&dyn Fn() -> bool>) else { return S_OK };
    match what {
        TDN_CREATED => {
            SendMessageW(hwnd, TDM_SET_PROGRESS_BAR_MARQUEE.0 as u32, Some(WPARAM(1)), Some(LPARAM(0)));
        }
        TDN_TIMER if finished() => {
            SendMessageW(hwnd, TDM_CLICK_BUTTON.0 as u32, Some(WPARAM(IDCLOSE.0 as usize)), Some(LPARAM(0)));
        }
        // A medias no se puede dejar
        TDN_BUTTON_CLICKED if !finished() => return S_FALSE,
        _ => {}
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_browser_may_rename_the_installer() {
        for name in ["BetterTask-Instalador.exe", "BetterTask-Instalador (1).exe", "bettertask-instalador-0.15.0.exe"] {
            assert!(is_installer(Path::new(name)), "{name}");
        }
        assert!(!is_installer(Path::new(r"C:\Instalador\BetterTask.exe")) && !is_installer(Path::new(guard::GUARD)));
    }

    #[test]
    fn only_our_shortcut_is_ours() {
        let base = std::env::temp_dir().join(format!("BetterTask-prueba-accesos-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let (link, exe) = (base.join("Configuración de BetterTask.lnk"), base.join("BetterTask.exe"));
        // Al desinstalar, el programa ya no está cuando se mira
        for (name, arg, about) in SHORTCUTS {
            make_link(&exe, arg, about, &link).unwrap();
            assert!(leads_to(&link, &exe, arg), "{name}");
            assert!(!leads_to(&link, &exe, "--otra"));
            assert!(!leads_to(&link, &base.join("otra").join("BetterTask.exe"), arg));
        }
        std::fs::write(&link, "no es un acceso directo").unwrap();
        assert!(!leads_to(&link, &exe, "") && !leads_to(&base.join("no hay.lnk"), &exe, ""));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn settings_come_only_to_a_new_folder() {
        let base = std::env::temp_dir().join(format!("BetterTask-prueba-{}", std::process::id()));
        let (old, new) = (base.join("a"), base.join("b"));
        std::fs::create_dir_all(old.join(LINKS)).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        for file in ["BetterTask.ini", "BetterTask.log", "otra cosa.txt", r"BetterTask.accesos\Uno.lnk"] {
            std::fs::write(old.join(file), "vieja").unwrap();
        }
        bring_settings(&old, &new);
        let read = |f: &str| std::fs::read_to_string(new.join(f)).ok();
        assert_eq!((read("BetterTask.ini"), read(r"BetterTask.accesos\Uno.lnk")), (Some("vieja".into()), Some("vieja".into())));
        assert_eq!((read("BetterTask.log"), read("otra cosa.txt")), (None, None));
        std::fs::write(new.join("BetterTask.ini"), "nueva").unwrap();
        bring_settings(&old, &new);
        assert_eq!(read("BetterTask.ini"), Some("nueva".into()));
        assert!(old.join("BetterTask.ini").exists());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
