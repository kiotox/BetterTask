//! Ocultar y recuperar la barra original del Explorador, y el espacio que reserva.
//!
//! Solo se oculta la ventana y se mueve el límite del área de trabajo, que es
//! cosa de la sesión: no se guarda en el registro ni en los ajustes de Windows.

use std::time::{Duration, Instant};

use std::cell::Cell;
use std::sync::OnceLock;

use windows::core::{s, w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::barra::places;
use crate::comun::settings::Config;
use crate::sistema::wine;
use crate::barra::winlist;

const PRIMARY: PCWSTR = w!("Shell_TrayWnd");
const SECONDARY: PCWSTR = w!("Shell_SecondaryTrayWnd");

/// La barra del Explorador, que no tiene título: la nuestra receptora de iconos, sí.
pub fn primary() -> Option<HWND> {
    let mut previous = None;
    while let Ok(hwnd) = unsafe { FindWindowExW(None, previous, PRIMARY, None) } {
        let mut title = [0u16; 32];
        let n = unsafe { InternalGetWindowText(hwnd, &mut title) }.max(0) as usize;
        if n == 0 {
            return Some(hwnd);
        }
        previous = Some(hwnd);
    }
    None
}

/// Espera a que el Explorador tenga lista su barra, como mucho `limit`. Lo normal es que ya
/// esté y no se espere nada.
///
/// `again` es que nuestra barra se acaba de cerrar a la fuerza: la original sigue oculta.
pub fn wait_for_explorer(limit: Duration, again: bool) -> bool {
    // La de prueba puede abrirse en un escritorio aparte, donde no hay Explorador
    if cfg!(feature = "prueba") {
        return true;
    }
    let start = Instant::now();
    let ready = || primary().is_some_and(|h| unsafe { IsWindowVisible(h) }.as_bool()) && !unsafe { GetShellWindow() }.is_invalid();
    // Si está oculta desde antes, por ejemplo tras un cierre brusco, no se espera más de un momento
    let hidden = || primary().is_some() && (again || start.elapsed() > Duration::from_secs(3));
    while !ready() && !hidden() {
        if start.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

pub fn is_tray_class(class: &str) -> bool {
    class == "Shell_TrayWnd" || class == "Shell_SecondaryTrayWnd"
}

fn trays() -> Vec<HWND> {
    if cfg!(feature = "prueba") {
        return Vec::new();
    }
    let mut list: Vec<HWND> = primary().into_iter().collect();
    let mut previous = None;
    while let Ok(hwnd) = unsafe { FindWindowExW(None, previous, SECONDARY, None) } {
        list.push(hwnd);
        previous = Some(hwnd);
    }
    list
}

fn for_each(cmd: SHOW_WINDOW_CMD) {
    for hwnd in trays() {
        unsafe {
            let _ = ShowWindowAsync(hwnd, cmd);
        }
    }
}

pub fn hide_all() {
    for_each(SW_HIDE);
}

/// Muestra la barra original y le devuelve su espacio, y Win+E a Windows. No depende de nada que
/// hayamos guardado, así sirve también tras un cierre inesperado.
pub fn restore() {
    wine::remove();
    for_each(SW_SHOWNOACTIVATE);
    let mut data = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
    let autohide = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) } as u32 & ABS_AUTOHIDE != 0;
    // Con una isla arriba y el ocultado quitado, también habíamos reservado ese borde
    let top = (!Config::load().autohide && places::any_at_top()).then_some(0);
    for hwnd in trays() {
        unsafe {
            let mut tray = RECT::default();
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if GetWindowRect(hwnd, &mut tray).is_ok() {
                reserve(monitor, top, if autohide { 0 } else { tray.bottom - tray.top });
            }
        }
    }
}

/// Si Windows tiene la ventana acoplada a un lado o a una esquina.
fn arranged(hwnd: HWND) -> bool {
    type Ask = unsafe extern "system" fn(HWND) -> BOOL;
    static ASK: OnceLock<Option<Ask>> = OnceLock::new();
    // No está en las bibliotecas de enlace: hay que pedirla por su nombre
    let ask = ASK.get_or_init(|| unsafe {
        let found = GetProcAddress(GetModuleHandleW(w!("user32.dll")).ok()?, s!("IsWindowArranged"))?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, Ask>(found))
    });
    ask.is_some_and(|ask| unsafe { ask(hwnd) }.as_bool())
}

/// Lo que hay que bajar el borde de abajo de una ventana acoplada: solo si acababa justo donde
/// acababa el espacio anterior.
fn missing(bottom: i32, old: i32, new: i32) -> Option<i32> {
    ((bottom - old).abs() <= 1 && new != old).then_some(new - old)
}

/// Alarga o acorta una ventana acoplada. El resto de sus bordes no se mueve.
fn follow(hwnd: HWND, old: i32, new: i32) {
    unsafe {
        let (mut seen, mut r) = (RECT::default(), RECT::default());
        let size = size_of::<RECT>() as u32;
        // Sin el marco invisible de alrededor, que sobresale
        let known = DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut seen as *mut _ as *mut _, size).is_ok()
            && GetWindowRect(hwnd, &mut r).is_ok();
        let Some(more) = missing(seen.bottom, old, new).filter(|_| known) else { return };
        let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        let _ = SetWindowPos(hwnd, None, 0, 0, r.right - r.left, r.bottom - r.top + more, flags);
    }
}

thread_local! {
    /// Última ventana ajustada y cómo estaba: si no se deja, no se insiste.
    static LAST: Cell<(isize, RECT)> = const { Cell::new((0, RECT { left: 0, top: 0, right: 0, bottom: 0 })) };
}

/// Al acoplar una ventana, Windows puede contar todavía con el sitio de su barra, aunque esté
/// oculta: aquí se lleva hasta donde de verdad acaba el espacio.
pub fn refit(windows: &[HWND]) {
    let windows: Vec<HWND> = windows.iter().copied().filter(|h| arranged(*h) && !unsafe { IsIconic(*h) }.as_bool()).collect();
    // Mientras se arrastra, manda la persona
    let held = [VK_LBUTTON, VK_RBUTTON].iter().any(|k| unsafe { GetAsyncKeyState(k.0 as i32) } < 0);
    if windows.is_empty() || held {
        return;
    }
    let trays: Vec<(HMONITOR, RECT)> = trays()
        .into_iter()
        .filter_map(|h| unsafe {
            let mut r = RECT::default();
            GetWindowRect(h, &mut r).ok()?;
            Some((MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), r))
        })
        .collect();
    for hwnd in windows {
        unsafe {
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let mut r = RECT::default();
            let Some((_, tray)) = trays.iter().find(|t| t.0 == monitor) else { continue };
            if !GetMonitorInfoW(monitor, &mut info).as_bool() || GetWindowRect(hwnd, &mut r).is_err() {
                continue;
            }
            if tray.bottom != info.rcMonitor.bottom || LAST.replace((hwnd.0 as isize, r)) == (hwnd.0 as isize, r) {
                continue;
            }
            follow(hwnd, tray.top, info.rcWork.bottom);
        }
    }
}

/// Deja libres abajo, y arriba si se dice, esos píxeles para las ventanas maximizadas.
pub fn reserve(monitor: HMONITOR, top: Option<i32>, height: i32) {
    if cfg!(feature = "prueba") {
        return;
    }
    unsafe {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }
        let bottom = info.rcMonitor.bottom - height;
        let top = top.map_or(info.rcWork.top, |t| info.rcMonitor.top + t);
        if (info.rcWork.top, info.rcWork.bottom) == (top, bottom) {
            return;
        }
        let mut area = RECT { top, bottom, ..info.rcWork };
        let none = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
        if SystemParametersInfoW(SPI_SETWORKAREA, 0, Some(&mut area as *mut _ as *mut _), none).is_err() {
            return;
        }
        // No se avisa a nadie a propósito: el Explorador respondería deshaciendo el
        // cambio, y SPIF_SENDCHANGE además espera a que contesten todas las ventanas.
        // Las que ya están maximizadas se ajustan aquí; las demás leerán el dato nuevo.
        for hwnd in winlist::open_windows() {
            let mut r = RECT::default();
            if arranged(hwnd) && !IsIconic(hwnd).as_bool() && MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) == monitor {
                follow(hwnd, info.rcWork.bottom, bottom);
                continue;
            }
            if IsZoomed(hwnd).as_bool()
                && !IsIconic(hwnd).as_bool()
                && MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) == monitor
                && GetWindowRect(hwnd, &mut r).is_ok()
                && (0..=24).contains(&(r.bottom - info.rcWork.bottom))
            {
                let down = top - info.rcWork.top;
                let tall = r.bottom - r.top + bottom - info.rcWork.bottom - down;
                let still = if down == 0 { SWP_NOMOVE } else { SET_WINDOW_POS_FLAGS(0) };
                let flags = still | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
                let _ = SetWindowPos(hwnd, None, r.left, r.top + down, r.right - r.left, tall, flags);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docked_windows_follow_the_new_bottom() {
        // La pantalla vertical: la barra de Windows empezaba en 1327 y el borde está en 1375
        assert_eq!(missing(1327, 1327, 1375), Some(48));
        // Al cerrar la barra, el camino contrario
        assert_eq!(missing(1375, 1375, 1327), Some(-48));
        // La de la mitad de arriba, o una puesta a mano en otro sitio, no se toca
        assert_eq!(missing(391, 1327, 1375), None);
        assert_eq!(missing(1300, 1327, 1375), None);
        // Ya está en su sitio, o no hay diferencia
        assert_eq!(missing(1375, 1327, 1375), None);
        assert_eq!(missing(1327, 1327, 1327), None);
    }

    #[test]
    fn windows_can_tell_which_ones_are_docked() {
        // Una ventana que no existe no está acoplada; lo que importa es que la función se encuentra
        assert!(!arranged(HWND::default()));
        assert!(unsafe { GetProcAddress(GetModuleHandleW(w!("user32.dll")).unwrap(), s!("IsWindowArranged")) }.is_some());
    }
}
