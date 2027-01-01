//! Win+E con nuestro explorador.
//!
//! El atajo es de Windows: no deja registrarlo (error 1409) y, sin gancho de teclado, solo se
//! puede cambiar lo que abre. Al pulsarlo, el Explorador ejecuta la orden «ventana nueva» de su
//! clase; una igual en la rama del usuario va por delante de la de Windows, que no se toca.
//!
//! Windows 11 26H2 ya no mira esa orden: enseña una ventana que tiene preparada. Para eso la
//! barra vigila las ventanas del Explorador que salen justo al pulsar Win+E, las cierra y abre
//! la nuestra (`is_windows_own`).
//!
//! Solo existe mientras la barra está abierta: lo quitan ella, al salir o al fallar, y el
//! vigilante. Las claves son volátiles: si se va la luz, Windows no las conserva. Se apunta
//! cuáles se han creado para borrar esas y ninguna más.

use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Registry::*;

use crate::comun::util::{class_name, log, reg_dword, reg_string, wide};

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
