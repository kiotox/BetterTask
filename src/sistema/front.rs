//! Traer ventanas ajenas al frente.
//!
//! Windows puede negarse: por ejemplo, con su menú de inicio abierto rechaza la petición y solo
//! hace parpadear el icono. Por eso se mira si ha hecho caso y, si no, se prueba de otra forma.
//! Son como mucho unos pocos intentos seguidos: en reposo aquí no corre nada.
//!
//! A un juego que se pone siempre encima de todo no se le toca: es la ventana elegida la que
//! pasa a estarlo mientras se usa, y deja de estarlo en cuanto se usa otra.

use std::cell::Cell;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::comun::util::{class_name, log};
use crate::sistema::winkey;
use crate::barra::winlist;

/// Lo que se espera entre un intento y el siguiente.
pub const WAIT_MS: u32 = 90;

const KEEP: SET_WINDOW_POS_FLAGS =
    SET_WINDOW_POS_FLAGS(SWP_NOMOVE.0 | SWP_NOSIZE.0 | SWP_NOACTIVATE.0 | SWP_NOOWNERZORDER.0 | SWP_ASYNCWINDOWPOS.0);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Try {
    /// Volver a pedirlo tras una entrada del ratón que no hace nada: quien ha recibido la
    /// última entrada puede cambiar la ventana en uso.
    Nudge,
    /// Cerrar el menú de Windows, como hace su barra al pulsar un icono.
    CloseMenu,
    /// Pedirlo al llegar nuestro atajo, que también da ese permiso.
    Hotkey,
    GiveUp,
}

/// `menu` dice si lo que está delante es el menú de Windows.
fn plan(step: u32, menu: bool) -> Try {
    match (step, menu) {
        (0, _) => Try::Nudge,
        (1 | 3, true) => Try::CloseMenu,
        (1 | 3, false) => Try::Hotkey,
        (2, _) => Try::Nudge,
        _ => Try::GiveUp,
    }
}

#[derive(Clone, Copy)]
struct Wanted {
    hwnd: HWND,
    step: u32,
    /// Lo que había delante. Si pasa a haber otra cosa, la persona ya está en otra parte.
    from: Option<HWND>,
}

thread_local! {
    static WANTED: Cell<Option<Wanted>> = const { Cell::new(None) };
    /// Ventana puesta por encima de un juego, y ese juego.
    static LIFTED: Cell<Option<HWND>> = const { Cell::new(None) };
    static GAME: Cell<Option<HWND>> = const { Cell::new(None) };
    /// El escritorio de pruebas no tiene ventana en uso: se apunta aquí.
    static PRETEND: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

/// La ventana en uso.
pub fn current() -> HWND {
    if cfg!(feature = "prueba") {
        return PRETEND.get();
    }
    unsafe { GetForegroundWindow() }
}

/// Solo en la versión de prueba: hace como si esa ventana fuera la que está en uso.
pub fn pretend(hwnd: HWND) {
    PRETEND.set(hwnd);
}

fn root(hwnd: HWND) -> HWND {
    unsafe { GetAncestor(hwnd, GA_ROOTOWNER) }
}

fn is_front(hwnd: HWND) -> bool {
    let front = current();
    !front.is_invalid() && (front == hwnd || root(front) == root(hwnd))
}

/// Si lo que está delante es el menú de inicio de Windows u otro panel suyo.
pub fn windows_menu() -> bool {
    class_name(current()) == "Windows.UI.Core.CoreWindow"
}

fn ask(hwnd: HWND) -> bool {
    unsafe {
        let _ = SetForegroundWindow(GetLastActivePopup(hwnd));
    }
    is_front(hwnd)
}

pub fn nudge() {
    let input = INPUT { r#type: INPUT_MOUSE, ..Default::default() };
    unsafe {
        SendInput(&[input], size_of::<INPUT>() as i32);
    }
}

/// Pone delante una ventana nuestra, aunque esté abierto el menú de Windows.
pub fn take(hwnd: HWND) {
    if cfg!(feature = "prueba") || ask(hwnd) {
        return;
    }
    nudge();
    ask(hwnd);
}

/// Pide una ventana. Si devuelve verdadero, hay que llamar a `check` pasado `WAIT_MS`.
pub fn bring(hwnd: HWND) -> bool {
    let from = current();
    if ask(hwnd) {
        WANTED.set(None);
        return false;
    }
    WANTED.set(Some(Wanted { hwnd, step: 0, from: Some(from).filter(|f| !f.is_invalid()) }));
    check()
}

/// Mira si Windows ha hecho caso y, si no, lo intenta de la siguiente forma. Devuelve si hay que
/// volver a mirarlo.
pub fn check() -> bool {
    let Some(mut wanted) = WANTED.get() else { return false };
    let front = current();
    let elsewhere = wanted.from.is_some_and(|f| !front.is_invalid() && front != f && !ours(front));
    if is_front(wanted.hwnd) || elsewhere || !unsafe { IsWindow(Some(wanted.hwnd)) }.as_bool() {
        WANTED.set(None);
        return false;
    }
    let now = plan(wanted.step, windows_menu());
    wanted.step += 1;
    match now {
        Try::Nudge => {
            nudge();
            ask(wanted.hwnd);
        }
        Try::CloseMenu => {
            // Al cerrarse queda delante lo que hubiera debajo
            wanted.from = None;
            winkey::press(VK_ESCAPE);
        }
        Try::Hotkey => {
            if !winkey::call() {
                ask(wanted.hwnd);
            }
        }
        Try::GiveUp => {
            log(&format!("Windows no deja traer una ventana al frente; delante hay {}", class_name(front)));
            WANTED.set(None);
            raise(wanted.hwnd);
            return false;
        }
    }
    WANTED.set(Some(wanted));
    true
}

/// La sube por encima de las demás sin darle el teclado: al menos se ve y se puede pulsar en
/// ella. Pasa un instante por las que están siempre encima, porque pedir solo que suba no vale
/// desde un programa que no está en uso.
pub fn raise(hwnd: HWND) {
    if on_top(hwnd) {
        return;
    }
    for after in [HWND_TOPMOST, HWND_NOTOPMOST] {
        unsafe {
            let _ = SetWindowPos(hwnd, Some(after), 0, 0, 0, 0, KEEP);
        }
    }
}

/// Ha llegado nuestro atajo.
pub fn hotkey() {
    if let Some(wanted) = WANTED.get() {
        ask(wanted.hwnd);
    }
}

fn ours(hwnd: HWND) -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid == std::process::id()
}

fn on_top(hwnd: HWND) -> bool {
    unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 }
}

/// Ha cambiado la ventana en uso. `game` es lo que ocupaba entera su pantalla.
pub fn changed(front: HWND, game: Option<HWND>) {
    if let Some(old) = LIFTED.get().filter(|h| root(*h) != root(front)) {
        lower(old, front);
    }
    let game = game.or(GAME.get()).filter(|g| on_top(*g) && winlist::fullscreen_monitor(*g).is_some());
    GAME.set(game);
    let Some(game) = game else { return };
    if front.is_invalid() || root(front) == root(game) || on_top(front) || !winlist::eligible(root(front)) {
        return;
    }
    let monitor = |h| unsafe {
        use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
        MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST)
    };
    if monitor(front) != monitor(game) {
        return;
    }
    // Justo por encima del juego: las islas siguen quedando delante
    unsafe {
        let above = GetWindow(game, GW_HWNDPREV).ok().filter(|h| on_top(*h)).unwrap_or(HWND_TOPMOST);
        if SetWindowPos(front, Some(above), 0, 0, 0, 0, KEEP).is_ok() {
            LIFTED.set(Some(front));
        }
    }
}

/// Deja de estar siempre encima, sin tapar a la que se usa ahora.
fn lower(hwnd: HWND, front: HWND) {
    LIFTED.set(None);
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, KEEP);
        if !front.is_invalid() && !on_top(front) {
            let _ = SetWindowPos(hwnd, Some(front), 0, 0, 0, 0, KEEP);
        }
    }
}

/// Al cerrar la barra no queda ninguna ventana marcada.
pub fn finish() {
    if let Some(hwnd) = LIFTED.get() {
        lower(hwnd, HWND::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_tries_a_few_ways_and_stops() {
        use Try::*;
        assert_eq!((0..6).map(|s| plan(s, false)).collect::<Vec<_>>(), [Nudge, Hotkey, Nudge, Hotkey, GiveUp, GiveUp]);
        // Con el menú de Windows delante, se cierra y se vuelve a pedir
        assert_eq!([plan(0, true), plan(1, true), plan(2, false), plan(3, false), plan(4, true)], [Nudge, CloseMenu, Nudge, Hotkey, GiveUp]);
    }
}