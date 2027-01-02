//! Win+E con nuestro explorador.
//!
//! El atajo lo tiene el Explorador: no deja registrarlo (error 1409). Hay dos maneras, las dos
//! sin gancho de teclado.
//!
//! En Windows 11 26H2 (y 25H2 reciente) se le pide al Explorador que lo suelte, con la letra E
//! en `DisabledHotkeys`, y la barra lo registra como cualquier atajo. El Explorador solo lee
//! ese valor al arrancar: hace efecto al volver a iniciar sesión. Se apunta si la E la hemos
//! puesto nosotros, para quitar esa y ninguna más.
//!
//! En las demás solo se cambia lo que abre. Al pulsarlo, el Explorador ejecuta la orden «ventana nueva» de su
//! clase; una igual en la rama del usuario va por delante de la de Windows, que no se toca.
//!
//! Esa orden solo existe mientras la barra está abierta: lo quitan ella, al salir o al fallar, y el
//! vigilante. Las claves son volátiles: si se va la luz, Windows no las conserva. Se apunta
//! cuáles se han creado para borrar esas y ninguna más.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, FILETIME, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, MOD_NOREPEAT, MOD_WIN};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::comun::util::{from_wide, log, reg_dword, reg_string, wide};

/// Donde el Explorador mira qué atajos con la tecla Windows no debe quedarse.
const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const DISABLED: &str = "DisabledHotkeys";
/// Donde se apunta lo de la E: `ADDED`, la hemos puesto; `TAKEN_BACK`, la hemos quitado y quizá
/// el Explorador no ha vuelto a arrancar, así que sigue sin quedarse el atajo.
const OURS: &str = r"Software\BetterTask";
const NOTE: &str = "WinE";
/// Cuándo se devolvió, para saber si el Explorador de ahora ha arrancado después.
const WHEN: &str = "WinEWhen";
const ADDED: u32 = 1;
const TAKEN_BACK: u32 = 2;
/// Desde esta compilación el Explorador no hace caso de la orden de la rama del usuario.
const DIRECT: u32 = 26200;

const BASE: &str = r"Software\Classes";
const STEPS: [&str; 5] = ["CLSID", "{52205fd8-5dfb-447d-801a-d0b52f2e83e1}", "shell", "opennewwindow", "command"];
/// Con este valor vacío, la orden escrita manda sobre el componente de Windows.
const DELEGATE: &str = "DelegateExecute";
/// Cuántas de las claves de `STEPS`, contando desde el final, hemos creado. También marca que es nuestro.
const MADE: &str = "BetterTask";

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

/// Pide al Explorador que, desde la próxima vez que arranque, no se quede Win+E. Solo donde la
/// orden no vale.
pub fn claim() {
    if cfg!(not(feature = "prueba")) && direct() {
        disable(ADVANCED, OURS);
    }
}

/// Si este Windows es de los que no hacen caso de la orden.
pub fn direct() -> bool {
    build() >= DIRECT
}

/// Si la E de ahora la hemos puesto nosotros.
pub fn claimed() -> bool {
    reg_dword(OURS, NOTE) == Some(ADDED)
}

/// Devuelve Win+E al Explorador para la próxima vez que arranque, si se lo habíamos quitado.
/// Falso si no se ha podido: la nota se queda y hay que volver a intentarlo.
pub fn release() -> bool {
    cfg!(feature = "prueba") || enable(ADVANCED, OURS)
}

/// Hemos tocado el ajuste y puede que el Explorador no tenga Win+E: mientras, no haría nada si
/// no lo atendiera la barra.
pub fn noted() -> bool {
    // Si no se puede leer, se supone que sí: atenderlo de más no hace daño
    read_note(OURS) != Ok(None)
}

/// La nota, distinguiendo que no esté de que no se pueda leer.
fn read_note(ours: &str) -> Result<Option<u32>, ()> {
    let (key, name) = (wide(ours), wide(NOTE));
    let mut value = 0u32;
    let mut size = 4u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_DWORD, None,
            Some(&mut value as *mut u32 as *mut _), Some(&mut size),
        )
    };
    if read == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    read.ok().map(|_| Some(value)).map_err(|_| ())
}

/// Ya está devuelto y el Explorador de ahora ha arrancado después: Win+E vuelve a ser suyo.
pub fn explorer_back() -> bool {
    if reg_dword(OURS, NOTE) != Some(TAKEN_BACK) {
        return false;
    }
    let (key, name) = (wide(OURS), wide(WHEN));
    let mut when = 0u64;
    let mut size = 8u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_QWORD, None,
            Some(&mut when as *mut u64 as *mut _), Some(&mut size),
        )
    };
    read.is_ok() && shell_started().is_some_and(|t| t > when)
}

fn ticks(time: FILETIME) -> u64 {
    u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
}

/// Cuándo arrancó el Explorador que hace de escritorio.
fn shell_started() -> Option<u64> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(GetShellWindow(), Some(&mut pid));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut t = [FILETIME::default(); 4];
        let [born, end, kernel, user] = &mut t;
        let read = GetProcessTimes(process, born, end, kernel, user);
        let _ = CloseHandle(process);
        read.ok().map(|_| ticks(t[0]))
    }
}

/// Ya no hace falta recordar nada.
pub fn forget() {
    erase_note(OURS);
}

fn build() -> u32 {
    let mut buf = [0u16; 16];
    let mut size = size_of_val(&buf) as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE, w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"), w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size),
        )
    };
    if read.is_ok() { from_wide(&buf).parse().unwrap_or(0) } else { 0 }
}

/// El texto del valor y de qué tipo es; vacío si no está. Nada si es algo que no entendemos,
/// para no pisarlo.
fn letters(key: &str) -> Option<(String, REG_VALUE_TYPE)> {
    let (key, name) = (wide(key), wide(DISABLED));
    let mut buf = [0u16; 128];
    let mut size = size_of_val(&buf) as u32;
    let mut kind = REG_VALUE_TYPE::default();
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND, Some(&mut kind),
            Some(buf.as_mut_ptr() as *mut _), Some(&mut size),
        )
    };
    if read == ERROR_FILE_NOT_FOUND {
        return Some((String::new(), REG_EXPAND_SZ));
    }
    read.is_ok().then(|| (from_wide(&buf), kind))
}

/// Cada letra es el código de una tecla: la «e» minúscula sería otra.
fn disable(advanced: &str, ours: &str) {
    let Some((mut all, kind)) = letters(advanced) else { return };
    // Si ya está, es de la persona, o nuestra y apuntada
    if all.contains('E') {
        return;
    }
    // Primero se apunta: si se corta, sobra una nota y no queda una E sin dueño
    if !note(ours, ADDED) {
        return;
    }
    // Una fecha de una devolución anterior ya no vale
    erase_when(ours);
    all.push('E');
    if !store(advanced, &all, kind) {
        erase_note(ours);
    }
}

fn enable(advanced: &str, ours: &str) -> bool {
    match read_note(ours) {
        Ok(Some(ADDED)) => {}
        Ok(_) => return true,
        Err(()) => return false,
    }
    let Some((all, kind)) = letters(advanced) else {
        log("Win+E: no se entiende DisabledHotkeys, no se toca");
        return false;
    };
    // Si no se puede escribir en lo nuestro, no se toca lo de Windows
    // If our own key cannot be written, leave the Windows one alone
    if !date(ours) {
        log("Win+E: no se puede apuntar la devolución, no se toca");
        return false;
    }
    // Solo una: si alguien ha añadido otra después, es suya
    let rest = all.replacen('E', "", 1);
    let done = if rest == all {
        true
    } else if rest.is_empty() {
        let (key, name) = (wide(advanced), wide(DISABLED));
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr())).is_ok() }
    } else {
        store(advanced, &rest, kind)
    };
    // Si no se ha podido quitar, sigue apuntada como nuestra y se intentará otra vez
    if !done {
        log("Win+E: no se ha podido quitar la E de DisabledHotkeys");
        return false;
    }
    // La hora, otra vez: cuenta desde que la E ya no está
    // The time again: it counts from when the E is gone
    if date(ours) && note(ours, TAKEN_BACK) {
        return true;
    }
    // Sin apuntarlo, una E que pusiera después la persona parecería nuestra: se deja como estaba
    // Unrecorded, an E the user added later would look like ours: put it back as it was
    log("Win+E: no se ha podido apuntar la devolución");
    if rest != all && !store(advanced, &all, kind) {
        log("Win+E: no se ha podido reponer la E en DisabledHotkeys");
    }
    false
}

/// La hora de la devolución.
fn date(ours: &str) -> bool {
    let (key, name) = (wide(ours), wide(WHEN));
    let now = ticks(unsafe { GetSystemTimeAsFileTime() });
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), REG_QWORD.0,
            Some(&now as *const u64 as *const _), 8,
        )
        .is_ok()
    }
}

fn store(key: &str, value: &str, kind: REG_VALUE_TYPE) -> bool {
    let (key, name, value) = (wide(key), wide(DISABLED), wide(value));
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), kind.0,
            Some(value.as_ptr() as *const _), (value.len() * 2) as u32,
        )
        .is_ok()
    }
}

fn note(ours: &str, what: u32) -> bool {
    let (key, name) = (wide(ours), wide(NOTE));
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), REG_DWORD.0,
            Some(&what as *const u32 as *const _), 4,
        )
        .is_ok()
    }
}

fn erase_when(ours: &str) {
    let (key, name) = (wide(ours), wide(WHEN));
    let done = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr())) };
    if done.is_err() && done != ERROR_FILE_NOT_FOUND {
        log("Win+E: no se ha podido borrar la fecha de la devolución");
    }
}

fn erase_note(ours: &str) {
    let key = wide(ours);
    for name in [NOTE, WHEN] {
        let name = wide(name);
        unsafe {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()));
        }
    }
    if empty(ours) {
        unsafe {
            let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()));
        }
    }
}

// --------------------------------------------------------- al cerrarse la barra

/// La ventana del vigilante mientras atiende Win+E.
pub const KEEPER_CLASS: PCWSTR = w!("BetterTaskAtajo");
/// La carpeta Inicio del Explorador, que es lo que abre su Win+E.
pub const WINDOWS_HOME: &str = "shell:::{f874310e-b6b7-47dc-bc84-b9e6b38f5903}";

/// Con la barra cerrada, el Explorador no recupera Win+E hasta que vuelve a arrancar. Mientras,
/// lo atiende el vigilante, que se queda para eso y abre el Explorador. No vuelve hasta que la
/// barra, o quien instala, cierra su ventana. Nada que hacer si no hemos tocado el ajuste.
pub fn keep() {
    if cfg!(feature = "prueba") || !noted() {
        return;
    }
    unsafe {
        let class = WNDCLASSW { lpfnWndProc: Some(keeper), lpszClassName: KEEPER_CLASS, ..Default::default() };
        RegisterClassW(&class);
        let made = CreateWindowExW(
            WS_EX_TOOLWINDOW, KEEPER_CLASS, w!("BetterTask"), WS_POPUP, 0, 0, 0, 0, None, None, None, None,
        );
        let Ok(hwnd) = made else { return log("Win+E: no se ha podido quedar el vigilante atendiéndolo") };
        // Si no deja, el atajo ya es del Explorador o de otro programa
        if RegisterHotKey(Some(hwnd), 1, MOD_WIN | MOD_NOREPEAT, u32::from(b'E')).is_ok() {
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
        } else {
            let _ = DestroyWindow(hwnd);
        }
    }
}

unsafe extern "system" fn keeper(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            let _ = std::process::Command::new("explorer.exe").arg(WINDOWS_HOME).spawn();
            LRESULT(0)
        }
        // Al destruirse la ventana, el atajo queda libre
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Si el vigilante lo está atendiendo ahora.
pub fn keeping() -> bool {
    unsafe { FindWindowW(KEEPER_CLASS, None) }.is_ok()
}

/// Que el vigilante suelte Win+E y termine. Al volver, ya está libre.
pub fn dismiss_keeper() {
    unsafe {
        if let Ok(hwnd) = FindWindowW(KEEPER_CLASS, None) {
            let _ = SendMessageTimeoutW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 1_000, None);
        }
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

    // En claves propias: las pruebas no tocan las de Windows

    #[test]
    fn only_our_letter_is_added_and_taken_back() {
        let (advanced, ours) = (r"Software\BetterTask-prueba-e4", r"Software\BetterTask-prueba-e4-nota");
        drop_key(advanced);
        drop_key(ours);
        // Sin valor: se crea, y al devolverlo se va entero
        disable(advanced, ours);
        assert_eq!(letters(advanced), Some(("E".into(), REG_EXPAND_SZ)));
        assert_eq!(reg_dword(ours, NOTE), Some(ADDED));
        assert!(enable(advanced, ours));
        assert_eq!(inside(advanced), Some((0, 0)));
        assert_eq!(reg_dword(ours, NOTE), Some(TAKEN_BACK));
        // Con las letras de otro, que se quedan como estaban y con su tipo
        store(advanced, "Ve", REG_SZ);
        disable(advanced, ours);
        disable(advanced, ours);
        assert_eq!(letters(advanced), Some(("VeE".into(), REG_SZ)));
        enable(advanced, ours);
        assert_eq!(letters(advanced), Some(("Ve".into(), REG_SZ)));
        // Si alguien añade otra E detrás de la nuestra, la suya se queda
        disable(advanced, ours);
        store(advanced, "VeEE", REG_SZ);
        assert!(enable(advanced, ours));
        assert_eq!(letters(advanced), Some(("VeE".into(), REG_SZ)));
        // Una E que ya estaba no es nuestra: no se apunta ni se quita
        erase_note(ours);
        assert!(!exists(ours));
        store(advanced, "E", REG_SZ);
        disable(advanced, ours);
        enable(advanced, ours);
        assert_eq!(letters(advanced), Some(("E".into(), REG_SZ)));
        assert_eq!(reg_dword(ours, NOTE), None);
        drop_key(advanced);
        drop_key(ours);
    }

    #[test]
    fn windows_says_its_build() {
        assert!(build() >= 10_000);
    }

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
