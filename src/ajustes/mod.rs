//! Configuración de BetterTask: `BetterTask.exe --configurar`.
//!
//! Una ventana normal en su propio proceso, para que la barra no cargue nada suyo. El .ini lo
//! escribe siempre la barra, que es quien lo tiene en memoria: aquí se le manda cada cambio y
//! ella lo aplica al momento. Si está cerrada, se escribe desde aquí.

mod rows;
mod window;

use windows::core::{Param, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::barra::{app, winlist};
use crate::comun::settings::Config;
use crate::comun::util;

/// Identidad propia: para Windows es otra aplicación, no la barra.
pub const ID: &str = "BetterTask.Ajustes";
/// Clase de su ventana; por ella la reconocen la barra y el instalador.
pub const CLASS_NAME: &str = "BetterTaskAjustes";
pub const TITLE: &str = "Configuración de BetterTask";
/// Con lo que se abre este programa para configurarlo.
pub const OPEN: &str = "--configurar";

/// Marca de nuestros mensajes `WM_COPYDATA`.
const CHANGE: usize = 0x4254_0001;
/// Lo más largo que puede ser un cambio: el identificador de una pantalla y poco más.
const LONGEST: usize = 1024;

pub fn run() {
    std::panic::set_hook(Box::new(|info| util::log(&format!("configuración, fallo: {info}"))));
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(ID));
        // Con una basta: si ya está abierta, se trae delante
        if let Some(open) = ours(&HSTRING::from(CLASS_NAME)) {
            if IsIconic(open).as_bool() {
                let _ = ShowWindow(open, SW_RESTORE);
            }
            let _ = SetForegroundWindow(open);
            return;
        }
    }
    if let Err(e) = window::run() {
        util::log(&format!("configuración, error: {e}"));
        std::process::exit(1);
    }
}

/// La barra abierta, si es la de este mismo programa: otra copia tiene otros ajustes.
fn bar() -> Option<HWND> {
    ours(app::CONTROLLER_CLASS)
}

/// La ventana de esa clase que es de este mismo programa, no de otra copia.
fn ours(class: impl Param<PCWSTR> + Copy) -> Option<HWND> {
    let me = std::env::current_exe().ok()?;
    let mut last = None;
    unsafe {
        while let Ok(hwnd) = FindWindowExW(None, last, class, None) {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if winlist::exe_of(pid).eq_ignore_ascii_case(&me.to_string_lossy()) {
                return Some(hwnd);
            }
            last = Some(hwnd);
        }
    }
    None
}

/// Guarda un cambio, escrito como en el .ini. Devuelve si se ha podido.
fn change(config: &mut Config, line: &str) -> bool {
    if let Some(bar) = bar() {
        let data = COPYDATASTRUCT { dwData: CHANGE, cbData: line.len() as u32, lpData: line.as_ptr() as *mut _ };
        let mut taken = 0;
        let sent = unsafe {
            SendMessageTimeoutW(
                bar, WM_COPYDATA, WPARAM(0), LPARAM(&data as *const _ as isize), SMTO_ABORTIFHUNG, 2_000, Some(&mut taken),
            )
        };
        if sent.0 == 0 || taken != 1 {
            return false;
        }
        config.read(line);
        return true;
    }
    // La última palabra la tiene el archivo: puede haber cambiado desde que se leyó
    *config = Config::load();
    config.put(line)
}

/// El cambio que trae un `WM_COPYDATA`, visto desde la barra.
///
/// # Safety
/// `lp` tiene que ser el de ese mensaje.
pub unsafe fn received(lp: LPARAM) -> Option<String> {
    let data = (lp.0 as *const COPYDATASTRUCT).as_ref()?;
    let len = data.cbData as usize;
    if data.dwData != CHANGE || data.lpData.is_null() || len == 0 || len > LONGEST {
        return None;
    }
    let bytes = std::slice::from_raw_parts(data.lpData as *const u8, len);
    std::str::from_utf8(bytes).ok().map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_messages_are_taken() {
        let text = "tema=claro";
        let data = |mark, len| COPYDATASTRUCT { dwData: mark, cbData: len, lpData: text.as_ptr() as *mut _ };
        let read = |d: COPYDATASTRUCT| unsafe { received(LPARAM(&d as *const _ as isize)) };
        assert_eq!(read(data(CHANGE, 10)).as_deref(), Some(text));
        assert_eq!((read(data(7, 10)), read(data(CHANGE, 0)), read(data(CHANGE, 5000))), (None, None, None));
        assert_eq!(unsafe { received(LPARAM(0)) }, None);
    }
}
