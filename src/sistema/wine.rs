//! Win+E con nuestro explorador.
//!
//! El atajo es de Windows: no deja registrarlo (error 1409) y, sin gancho de teclado, solo se
//! puede cambiar lo que abre. Al pulsarlo, el Explorador ejecuta la orden «ventana nueva» de su
//! clase; una igual en la rama del usuario va por delante de la de Windows, que no se toca.
//!
//! Windows 11 26H2 ya no mira esa orden: enseña una ventana que tiene preparada. Para eso la
//! barra vigila las ventanas del Explorador que salen justo al pulsar Win+E y abre la nuestra en
//! su lugar. Solo se cierra la que enseña el sitio donde abre Win+E; hasta saberlo no se toca
//! ninguna, y si no se llega a saber se quedan todas (`recognize`).
//!
//! Solo existe mientras la barra está abierta: lo quitan ella, al salir o al fallar, y el
//! vigilante. Las claves son volátiles: si se va la luz, Windows no las conserva. Se apunta
//! cuáles se han creado para borrar esas y ninguna más.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{Interface, Result, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::comun::util::{class_name, log, reg_dword, reg_string, take_pwstr, wide};

const BASE: &str = r"Software\Classes";
const STEPS: [&str; 5] = ["CLSID", "{52205fd8-5dfb-447d-801a-d0b52f2e83e1}", "shell", "opennewwindow", "command"];
/// Con este valor vacío, la orden escrita manda sobre el componente de Windows.
const DELEGATE: &str = "DelegateExecute";
/// Cuántas de las claves de `STEPS`, contando desde el final, hemos creado. También marca que es nuestro.
const MADE: &str = "BetterTask";

/// Si es una ventana de carpetas del Explorador de Windows.
pub fn is_windows_own(hwnd: HWND) -> bool {
    class_name(hwnd) == "CabinetWClass"
}

/// Lo que se espera a saber qué enseña una ventana.
const LOOK: Duration = Duration::from_millis(700);

/// Y a volver a mirarla antes de cerrarla.
const AGAIN: Duration = Duration::from_millis(300);
/// Preguntas sin contestar a la vez: con el Explorador colgado no se amontonan.
const MOST: usize = 4;
static ASKING: AtomicUsize = AtomicUsize::new(0);

/// Lo que se ha sabido de una ventana.
pub struct Seen {
    pub press: usize,
    pub window: isize,
    /// Si enseña lo que abre Windows con Win+E; nada si no se ha llegado a saber.
    pub is_win_e: Option<bool>,
}

static NEWS: Mutex<Vec<Seen>> = Mutex::new(Vec::new());

/// Lo que se ha sabido desde la última vez.
pub fn news() -> Vec<Seen> {
    NEWS.lock().map(|mut n| std::mem::take(&mut *n)).unwrap_or_default()
}

/// Mira si lo que enseña la ventana es lo que abre Windows con Win+E. Lo deja en `news` y avisa
/// con `message` a `to`. A la ventana no se le hace nada: si el Explorador no contesta, o la
/// barra se cierra, sigue como estaba.
pub fn recognize(hwnd: HWND, press: usize, to: HWND, message: u32) {
    let window = hwnd.0 as isize;
    ask(to, message, move |windows| {
        let is_win_e = unsafe { wait_for_place(windows, HWND(window as *mut _)) };
        if let Ok(mut news) = NEWS.lock() {
            news.push(Seen { press, window, is_win_e });
        }
        true
    });
}

/// Cierra la ventana, si al volver a mirarla sigue enseñando lo mismo, y avisa con `message` a
/// `to` cuando se lo ha pedido. Si no acepta cerrarse se queda a la vista: nunca se esconde.
pub fn close(window: isize, to: HWND, message: u32) {
    let asked = Instant::now();
    ask(to, message, move |windows| unsafe {
        let hwnd = HWND(window as *mut _);
        // Nada entre saberlo y pedirlo
        is_windows_own(hwnd)
            && places(windows, hwnd).is_ok_and(|p| all_win_e(&p))
            && asked.elapsed() < AGAIN
            && PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok()
    });
}

/// Hace `job` en otro hilo, porque el Explorador puede tardar en contestar, y avisa si da cierto.
/// Con demasiadas sin contestar no se hace, y no se cierra nada.
fn ask(to: HWND, message: u32, job: impl FnOnce(&IShellWindows) -> bool + Send + 'static) {
    if ASKING.fetch_add(1, Ordering::SeqCst) >= MOST {
        ASKING.fetch_sub(1, Ordering::SeqCst);
        return;
    }
    let to = to.0 as isize;
    std::thread::spawn(move || unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        let done = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).is_ok_and(|windows| job(&windows));
        if com.is_ok() {
            CoUninitialize();
        }
        ASKING.fetch_sub(1, Ordering::SeqCst);
        if done {
            let _ = PostMessageW(Some(HWND(to as *mut _)), message, WPARAM(0), LPARAM(0));
        }
    });
}

/// Si enseña el sitio de Win+E; nada si no se llega a saber.
unsafe fn wait_for_place(windows: &IShellWindows, hwnd: HWND) -> Option<bool> {
    let start = Instant::now();
    while start.elapsed() < LOOK && IsWindow(Some(hwnd)).as_bool() {
        // Mientras no ha llegado a ningún sitio, da error
        if let Some(places) = places(windows, hwnd).ok().filter(|p| !p.is_empty()) {
            return Some(all_win_e(&places));
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    None
}

/// Ruta de lo que enseña cada pestaña, o su `::{GUID}` si no está en el disco. Error si de alguna
/// no se sabe.
unsafe fn places(windows: &IShellWindows, hwnd: HWND) -> Result<Vec<String>> {
    let mut places = Vec::new();
    for i in 0..windows.Count()? {
        let Ok(window) = windows.Item(&VARIANT::from(i)).and_then(|w| w.cast::<IWebBrowser2>()) else { continue };
        if window.HWND().is_ok_and(|h| h.0 == hwnd.0 as isize) {
            let folder = window.Document()?.cast::<IShellFolderViewDual>()?.Folder()?.cast::<Folder2>()?;
            places.push(folder.Self_()?.Path()?.to_string());
        }
    }
    Ok(places)
}

fn all_win_e(places: &[String]) -> bool {
    !places.is_empty() && places.iter().all(|p| is_win_e_place(p))
}

/// Este equipo.
const THIS_PC: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
/// Inicio, y el Acceso rápido de antes.
const HOME: [&str; 2] = ["::{F874310E-B6B7-47DC-BC84-B9E6B38F5903}", "::{679F85CB-0220-4080-B29B-5540CC05AAB6}"];

/// Si es donde abre Windows con Win+E, según las opciones del Explorador.
fn is_win_e_place(place: &str) -> bool {
    let launch = reg_dword(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced", "LaunchTo");
    let folder = match launch {
        Some(3) => unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) }.ok().map(|p| unsafe { take_pwstr(p) }),
        Some(4) => std::env::var("OneDrive").ok(),
        _ => None,
    };
    opens_at(place, launch, folder.as_deref())
}

fn opens_at(place: &str, launch: Option<u32>, folder: Option<&str>) -> bool {
    let is = |other: &str| place.to_lowercase() == other.to_lowercase();
    match launch {
        Some(1) => is(THIS_PC),
        Some(3 | 4) => folder.is_some_and(is),
        _ => HOME.into_iter().any(is),
    }
}

/// Lo pone o lo quita. Llamarlo de más no cuesta nada.
pub fn apply(on: bool) {
    if cfg!(feature = "prueba") {
        return;
    }
    if !on {
        return remove();
    }
    let Ok(exe) = std::env::current_exe() else { return };
    if !set(BASE, &command(&exe.to_string_lossy())) {
        log("Win+E: ya lo cambia otro programa, no se toca");
    }
}

pub fn remove() {
    if cfg!(not(feature = "prueba")) {
        unset(BASE);
    }
}

fn command(exe: &str) -> String {
    format!("\"{exe}\" --archivos")
}

fn path(base: &str, steps: usize) -> String {
    STEPS[..steps].iter().fold(base.to_string(), |all, step| format!(r"{all}\{step}"))
}

/// Devuelve si ha quedado puesto: no, si esa orden ya es de otro.
fn set(base: &str, command: &str) -> bool {
    let last = path(base, STEPS.len());
    if reg_dword(&last, MADE).is_some() {
        if reg_string(&last, "") != command {
            write(&last, "", command);
        }
        return true;
    }
    if exists(&last) {
        return false;
    }
    let mut made = 0u32;
    for n in 1..=STEPS.len() {
        let key = path(base, n);
        if !exists(&key) {
            if !create(&key) {
                undo(base, made as usize, n - 1);
                return false;
            }
            made += 1;
        }
    }
    let key = wide(&last);
    let name = wide(MADE);
    let marked = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), REG_DWORD.0,
            Some(&made as *const u32 as *const _), 4,
        )
    };
    if marked.is_err() {
        undo(base, made as usize, STEPS.len());
        return false;
    }
    // Primero la orden: con el componente anulado y sin ella, Win+E no abriría nada
    write(&last, "", command);
    write(&last, DELEGATE, "");
    true
}

/// Una clave que Windows olvida al cerrar la sesión o apagarse.
fn create(key: &str) -> bool {
    let key = wide(key);
    unsafe {
        let mut open = HKEY::default();
        let made = RegCreateKeyExW(
            HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), None, PCWSTR::null(), REG_OPTION_VOLATILE, KEY_WRITE, None, &mut open, None,
        );
        if made.is_ok() {
            let _ = RegCloseKey(open);
        }
        made.is_ok()
    }
}

fn unset(base: &str) {
    let Some(made) = reg_dword(&path(base, STEPS.len()), MADE) else { return };
    undo(base, (made as usize).min(STEPS.len()), STEPS.len());
}

/// Borra las made últimas claves, empezando por la que hace last.
fn undo(base: &str, made: usize, last: usize) {
    for n in (0..made).map(|i| last - i) {
        let key = path(base, n);
        // Si alguien ha añadido algo dentro mientras tanto, se queda
        if n < STEPS.len() && !empty(&key) {
            return;
        }
        let key = wide(&key);
        if unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr())) }.is_err() {
            return;
        }
    }
}

fn write(key: &str, name: &str, value: &str) {
    let (key, name, value) = (wide(key), wide(name), wide(value));
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), REG_SZ.0,
            Some(value.as_ptr() as *const _), (value.len() * 2) as u32,
        );
    }
}

/// Subclaves y valores que tiene; nada si no existe.
fn inside(key: &str) -> Option<(u32, u32)> {
    let key = wide(key);
    let (mut keys, mut values) = (0, 0);
    unsafe {
        let mut open = HKEY::default();
        RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), None, KEY_READ, &mut open).ok().ok()?;
        let read = RegQueryInfoKeyW(open, None, None, None, Some(&mut keys), None, None, Some(&mut values), None, None, None, None);
        let _ = RegCloseKey(open);
        read.is_ok().then_some((keys, values))
    }
}

fn exists(key: &str) -> bool {
    inside(key).is_some()
}

fn empty(key: &str) -> bool {
    inside(key) == Some((0, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drop_key(key: &str) {
        let key = wide(key);
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()));
        }
    }

    #[test]
    fn only_the_place_of_win_e_counts() {
        assert!(opens_at(HOME[0], None, None) && opens_at(&HOME[0].to_lowercase(), Some(2), None));
        assert!(opens_at(THIS_PC, Some(1), None));
        // Lo demás no, esté en el disco o no: Este equipo, Papelera, Red
        for other in [THIS_PC, "::{645FF040-5081-101B-9F08-00AA002F954E}", "::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}", r"C:\Windows", ""] {
            assert!(!opens_at(other, None, None), "{other}");
        }
        assert!(!opens_at(HOME[0], Some(1), None));
        let downloads = Some(r"C:\Users\una persona\Downloads");
        assert!(opens_at(r"C:\Users\una persona\downloads", Some(3), downloads));
        assert!(!opens_at(r"C:\Users\una persona\Downloads\otra", Some(3), downloads) && !opens_at("", Some(4), None));
    }

    // En claves propias: las pruebas no tocan las de Windows

    #[test]
    fn it_leaves_the_registry_as_it_was() {
        let base = r"Software\BetterTask-prueba-e1";
        drop_key(base);
        let last = path(base, 5);
        assert!(set(base, &command(r"C:\una carpeta\BetterTask.exe")));
        assert_eq!(reg_string(&last, ""), "\"C:\\una carpeta\\BetterTask.exe\" --archivos");
        assert_eq!(inside(&last), Some((0, 3)));
        // Son volátiles: dentro de una así no se puede crear otra que dure
        let child = wide(&format!(r"{last}\fija"));
        let mut open = HKEY::default();
        let fixed = unsafe {
            RegCreateKeyExW(HKEY_CURRENT_USER, PCWSTR(child.as_ptr()), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut open, None)
        };
        assert!(fixed.is_err());
        // Otra vez, desde otra carpeta: cambia la orden y no la cuenta de claves
        assert!(set(base, "otra"));
        assert_eq!((reg_string(&last, ""), reg_dword(&last, MADE)), ("otra".into(), Some(5)));
        unset(base);
        assert!(!exists(&path(base, 1)));
        unset(base);
        drop_key(base);
    }

    #[test]
    fn what_belongs_to_others_stays() {
        let base = r"Software\BetterTask-prueba-e2";
        drop_key(base);
        write(&path(base, 2), "de otro", "1");
        assert!(set(base, "x"));
        write(&path(base, 3), "nuevo", "1");
        unset(base);
        // Se va lo nuestro; quedan la que ya estaba y la que otro ha usado
        assert!(!exists(&path(base, 4)) && exists(&path(base, 3)));
        assert_eq!(reg_string(&path(base, 2), "de otro"), "1");
        drop_key(base);
    }

    #[test]
    fn a_foreign_command_is_neither_changed_nor_deleted() {
        let base = r"Software\BetterTask-prueba-e3";
        drop_key(base);
        write(&path(base, 5), "", "suya");
        assert!(!set(base, "x"));
        unset(base);
        assert_eq!(reg_string(&path(base, 5), ""), "suya");
        drop_key(base);
    }
}
