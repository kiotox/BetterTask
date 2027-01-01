//! La tecla Windows pulsada sola.
//!
//! Windows no deja registrarla como atajo: la tiene él. En vez de un gancho de teclado, que
//! se mete en medio de cada pulsación, aquí se usa Raw Input: Windows avisa después, por
//! mensaje, y no se retrasa ni se cambia nada de lo que se escribe. De cada aviso solo se
//! mira si es la tecla Windows y si hubo otra tecla mientras estaba pulsada; nada se guarda.
//!
//! Para que no salga además el menú de Windows, al bajar la tecla se pulsa otra que no hace
//! nada (E8, sin asignar): Windows entiende que era una combinación. Las de verdad, como
//! Win+E, siguen igual. Con algo a pantalla completa se sigue escuchando, salvo que se pida lo
//! contrario; de ese programa no se lee ni se toca nada. Con uno abierto como administrador
//! delante, Windows no nos avisa y sale su menú.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::*;

/// Tecla sin asignar. También es el atajo con el que Windows nos deja pasar al frente.
const NOTHING: u16 = 0xE8;
/// Marca de Raw Input de que la tecla sube.
const RI_KEY_BREAK: u16 = 1;
/// Marca de las teclas que pulsa la propia barra, para no tomarlas por las de la persona.
pub const OURS: usize = 0x4254_4B31;
/// La versión de prueba escucha otra tecla, para no tocar la de verdad.
const KEYS: [u16; 2] = if cfg!(feature = "prueba") { [VK_F24.0, VK_F24.0] } else { [VK_LWIN.0, VK_RWIN.0] };
/// Al mantenerla, Windows repite el aviso: más separados son dos pulsaciones distintas.
const REPEAT: Duration = Duration::from_millis(1_200);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Do {
    Nothing,
    /// Que Windows no la tome por una pulsación sola.
    Mask,
    Open,
}

#[derive(Default)]
struct Tap {
    /// Último aviso de que está abajo.
    down: Option<Instant>,
    other: bool,
    /// Última tecla que bajó antes que ella: que suba después no es una combinación.
    before: u16,
}

impl Tap {
    const fn new() -> Self {
        Self { down: None, other: false, before: 0 }
    }

    /// `held` dice si hay otra tecla abajo en este momento.
    ///
    /// Cuando Windows atiende un atajo, como Win+A, Raw Input no avisa de que la letra ha
    /// bajado: solo de que sube, y quizá después que la tecla Windows. Por eso no basta con
    /// esperar a ver bajar otra.
    fn feed(&mut self, key: u16, up: bool, now: Instant, held: impl FnOnce() -> bool) -> Do {
        if key == NOTHING {
            return Do::Nothing;
        }
        if !KEYS.contains(&key) {
            match (self.down.is_some(), up) {
                (true, false) => self.other = true,
                (true, true) => self.other |= key != self.before,
                (false, false) => self.before = key,
                (false, true) => {}
            }
            if up && key == self.before {
                self.before = 0;
            }
            return Do::Nothing;
        }
        if up {
            return if self.down.take().is_some() && !self.other && !held() { Do::Open } else { Do::Nothing };
        }
        let repeated = self.down.replace(now).is_some_and(|t| now - t < REPEAT);
        if repeated {
            return Do::Nothing;
        }
        self.other = false;
        Do::Mask
    }
}

thread_local! {
    static TAP: RefCell<Tap> = const { RefCell::new(Tap::new()) };
    static LISTENING: Cell<bool> = const { Cell::new(false) };
    /// El próximo aviso del atajo es el de abrir, y no el de confundir a Windows.
    static OPENING: Cell<bool> = const { Cell::new(false) };
}

/// Empieza o deja de escuchar. Llamarlo de más no cuesta nada.
pub fn listen(hwnd: HWND, hotkey: i32, on: bool) {
    if LISTENING.replace(on) == on {
        return;
    }
    TAP.set(Tap::new());
    // Teclado: página 1, uso 6
    let device = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: 6,
        dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
        hwndTarget: if on { hwnd } else { HWND::default() },
    };
    unsafe {
        if !on {
            let _ = RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32);
            let _ = UnregisterHotKey(Some(hwnd), hotkey);
            return;
        }
        // Sin el atajo no podríamos abrir el menú: mejor dejar el de Windows
        let ready = RegisterHotKey(Some(hwnd), hotkey, HOT_KEY_MODIFIERS(0), NOTHING as u32).is_ok()
            && RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32).is_ok();
        if !ready {
            let _ = UnregisterHotKey(Some(hwnd), hotkey);
            crate::comun::util::log("no se puede escuchar la tecla Windows: abre su menú de siempre");
        }
    }
}

/// Atiende `WM_INPUT`. Devuelve si se ha pedido abrir el menú: el atajo debe llegar enseguida.
pub fn input(lp: LPARAM) -> bool {
    let mut raw = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    let handle = HRAWINPUT(lp.0 as *mut _);
    let read = unsafe {
        GetRawInputData(handle, RID_INPUT, Some(&mut raw as *mut _ as *mut _), &mut size, size_of::<RAWINPUTHEADER>() as u32)
    };
    if read == u32::MAX || raw.header.dwType != RIM_TYPEKEYBOARD.0 {
        return false;
    }
    let key = unsafe { raw.data.keyboard };
    if key.ExtraInformation == OURS as u32 {
        return false;
    }
    let up = key.Flags & RI_KEY_BREAK != 0;
    if key.VKey == VK_E.0 && TAP.with_borrow(|t| t.down.is_some()) && !answered(Instant::now()) {
        WIN_E.set(Some(Instant::now()));
    }
    // Las dos veces se pulsa lo mismo: la primera la confunde y la segunda es nuestro atajo
    let now = TAP.with_borrow_mut(|t| t.feed(key.VKey, up, Instant::now(), other_held));
    if now != Do::Nothing {
        OPENING.set(now == Do::Open);
        press_nothing();
    }
    now == Do::Open
}

thread_local! {
    /// Última vez que se pulsó Win+E, si aún no se ha atendido, y última vez que se atendió.
    static WIN_E: Cell<Option<Instant>> = const { Cell::new(None) };
    static ANSWERED: Cell<Option<Instant>> = const { Cell::new(None) };
}
/// Lo que puede tardar en salir la ventana que abre Windows con Win+E.
const WIN_E_WAIT: Duration = Duration::from_millis(1_500);
/// Dentro de este tiempo es la misma pulsación.
const SAME_PRESS: Duration = Duration::from_millis(600);

fn answered(now: Instant) -> bool {
    ANSWERED.get().is_some_and(|t| now - t < SAME_PRESS)
}

/// Si se acaba de pulsar Win+E. Cada pulsación se contesta una sola vez.
pub fn take_win_e() -> bool {
    let (now, down) = (Instant::now(), |k: u16| unsafe { GetAsyncKeyState(k as i32) } < 0);
    if answered(now) {
        return false;
    }
    let held = down(VK_E.0) && (down(VK_LWIN.0) || down(VK_RWIN.0));
    let pressed = held || WIN_E.take().is_some_and(|t| now - t < WIN_E_WAIT);
    if pressed {
        ANSWERED.set(Some(now));
    }
    pressed
}

/// Si hay alguna tecla abajo, aparte de la Windows. Los botones del ratón no cuentan.
fn other_held() -> bool {
    (VK_BACK.0..0xFF).any(|k| !KEYS.contains(&k) && k != NOTHING && unsafe { GetAsyncKeyState(k as i32) } < 0)
}

/// Si el atajo que acaba de llegar es para abrir el menú.
pub fn opening() -> bool {
    OPENING.take()
}

/// Hace llegar nuestro atajo, que da permiso para cambiar la ventana en uso. Falso si no lo hay.
pub fn call() -> bool {
    if LISTENING.get() {
        press_nothing();
    }
    LISTENING.get()
}

fn press_nothing() {
    press(VIRTUAL_KEY(NOTHING));
}

pub fn press(vk: VIRTUAL_KEY) {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: flags, dwExtraInfo: OURS, ..Default::default() } },
    };
    unsafe {
        SendInput(&[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: u16 = KEYS[0];

    fn run(steps: &[(u16, bool, u64)]) -> Vec<Do> {
        let (mut tap, start) = (Tap::new(), Instant::now());
        steps.iter().map(|(k, up, ms)| tap.feed(*k, *up, start + Duration::from_millis(*ms), || false)).collect()
    }

    /// Lo que avisa Raw Input cuando Windows se queda con la letra: solo que sube.
    #[test]
    fn shortcuts_taken_by_windows_do_not_open_the_menu() {
        use Do::*;
        for key in [VK_A.0, VK_N.0, VK_E.0] {
            assert_eq!(run(&[(WIN, false, 0), (key, true, 0), (WIN, true, 0)]), [Mask, Nothing, Nothing]);
            // La tecla Windows se suelta antes que la letra
            let (mut tap, now) = (Tap::new(), Instant::now());
            let steps = [(WIN, false, false), (WIN, true, true), (key, true, false)];
            let done = steps.map(|(k, up, held)| tap.feed(k, up, now, || held));
            assert_eq!(done, [Mask, Nothing, Nothing]);
            // Y la siguiente pulsación sola sí lo abre
            assert_eq!([false, true].map(|up| tap.feed(WIN, up, now, || false)), [Mask, Open]);
        }
        // Escribiendo deprisa, la letra de antes puede subir con ella ya pulsada
        assert_eq!(run(&[(65, false, 0), (WIN, false, 5), (65, true, 9), (WIN, true, 60)]), [Nothing, Mask, Nothing, Open]);
    }

    #[test]
    fn only_the_key_alone_opens_the_menu() {
        use Do::*;
        assert_eq!(run(&[(WIN, false, 0), (NOTHING, false, 1), (NOTHING, true, 1), (WIN, true, 80)]), [Mask, Nothing, Nothing, Open]);
        // Win+E
        assert_eq!(run(&[(WIN, false, 0), (69, false, 50), (69, true, 90), (WIN, true, 120)]), [Mask, Nothing, Nothing, Nothing]);
        // Escribir normal
        assert_eq!(run(&[(69, false, 0), (69, true, 9), (WIN, true, 20)]), [Nothing; 3]);
        // Mantenida
        assert_eq!(run(&[(WIN, false, 0), (WIN, false, 500), (WIN, false, 530), (WIN, true, 600)]), [Mask, Nothing, Nothing, Open]);
    }

    #[test]
    fn it_recovers_after_a_lost_release() {
        use Do::*;
        // Win+L: al bloquear no llega la subida
        let steps = [(WIN, false, 0), (76, false, 50), (WIN, false, 9_000), (WIN, true, 9_080)];
        assert_eq!(run(&steps), [Mask, Nothing, Mask, Open]);
    }
}
