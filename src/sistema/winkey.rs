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
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::FindWindowExW;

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
    WIN_E.with_borrow_mut(|w| (w.win, w.free, w.press) = (false, None, None));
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
    if key.VKey == VK_E.0 {
        WIN_E.with_borrow_mut(|w| w.letter(up, own_windows(), Instant::now()));
    } else if [VK_LWIN.0, VK_RWIN.0].contains(&key.VKey) {
        WIN_E.with_borrow_mut(|w| w.windows(up, held(VK_E), own_windows(), Instant::now()));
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
    static WIN_E: RefCell<WinE> = const { RefCell::new(WinE { win: false, free: None, press: None, last: 0 }) };
}
/// Lo que puede tardar en salir la ventana que abre Windows con Win+E.
const WIN_E_WAIT: Duration = Duration::from_millis(1_000);
/// Y en saberse después qué enseña: pasado esto, la respuesta ya no vale.
const WIN_E_LATE: Duration = Duration::from_millis(1_800);

/// Cuenta las pulsaciones de Win+E, para contestar a cada una una sola vez. Cada una tiene su
/// número: la respuesta sobre una ventana llega más tarde y solo vale para la suya.
///
/// De la E que baja con la tecla Windows, Raw Input no suele avisar: solo de la que sube. Por eso
/// se mira cada poco mientras la tecla Windows está abajo, y una pulsación solo empieza si antes
/// se ha visto la E suelta. Así se sabe cuándo fue, y mantenerla no empieza otra.
struct WinE {
    /// La tecla Windows está abajo.
    win: bool,
    /// Última vez que se vio la E suelta con la tecla Windows abajo, y las ventanas de nuestro
    /// explorador que había. Nada desde que baja hasta que Raw Input avisa de que sube.
    free: Option<(Instant, usize)>,
    /// La última, si aún no se ha atendido.
    press: Option<Press>,
    last: usize,
}

struct Press {
    id: usize,
    /// Nunca después de la de verdad: la última vez que se vio la E suelta.
    at: Instant,
    own: usize,
    /// Ventanas que han salido y aún no se sabe qué enseñan.
    unknown: usize,
    /// Las que enseñan el sitio de Win+E.
    found: Vec<isize>,
}

impl WinE {
    /// Raw Input avisa de la tecla Windows. Al mantenerla, lo repite.
    fn windows(&mut self, up: bool, e_held: bool, own: usize, now: Instant) {
        if up || !self.win {
            self.free = (!up && !e_held).then_some((now, own));
        }
        self.win = !up;
    }

    /// Raw Input avisa de la E.
    fn letter(&mut self, up: bool, own: usize, now: Instant) {
        self.begin();
        if up && self.win {
            self.free = Some((now, own));
        }
    }

    /// Cómo están las teclas ahora. Devuelve si hay que seguir mirando.
    fn look(&mut self, win_held: bool, e_held: bool, own: usize, now: Instant) -> bool {
        if !win_held {
            (self.win, self.free) = (false, None);
        } else if e_held {
            self.begin();
        } else if self.free.is_some() {
            self.free = Some((now, own));
        }
        self.win
    }

    /// La E ha bajado. Si no se la había visto suelta, es la misma pulsación de antes.
    fn begin(&mut self) {
        if let Some((at, own)) = self.free.take() {
            self.last += 1;
            self.press = Some(Press { id: self.last, at, own, unknown: 0, found: Vec::new() });
        }
    }

    /// Ha salido una ventana en `when`: de qué pulsación puede ser. `held`: las dos teclas están
    /// abajo.
    fn shown(&mut self, held: bool, when: Instant) -> Option<usize> {
        if held {
            self.begin();
        }
        let in_time = |p: &&mut Press| when.checked_duration_since(p.at).is_some_and(|d| d < WIN_E_WAIT);
        let press = self.press.as_mut().filter(in_time)?;
        press.unknown += 1;
        Some(press.id)
    }

    /// Lo que se ha sabido de `window`: si enseña el sitio de Win+E, o nada si no se ha podido
    /// saber. Devuelve la que hay que cambiar por la nuestra, cuando se sabe de todas las que han
    /// salido y solo una puede ser. Con dos iguales, o con una de la que no se sabe, no hay forma
    /// de distinguir cuál es de la persona: se quedan todas.
    fn answer(&mut self, id: usize, window: isize, is_it: Option<bool>, own: usize, now: Instant) -> Option<isize> {
        let press = self.press.as_mut().filter(|p| p.id == id && now - p.at < WIN_E_LATE)?;
        // Sin saberlo sigue contando en `unknown`: esa pulsación ya no cierra nada
        let is_it = is_it?;
        press.unknown = press.unknown.saturating_sub(1);
        if is_it && !press.found.contains(&window) {
            press.found.push(window);
        }
        if press.unknown > 0 || press.found.is_empty() {
            return None;
        }
        // Si Windows ha hecho caso a la orden del registro, la nuestra ya ha salido
        let served = own > press.own;
        let found = std::mem::take(&mut press.found);
        self.press = None;
        (found.len() == 1 && !served).then(|| found[0])
    }
}

fn held(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(key.0 as i32) < 0 }
}

fn win_held() -> bool {
    held(VK_LWIN) || held(VK_RWIN)
}

/// La pulsación de Win+E de la que puede ser una ventana que salió en `tick`, en la cuenta de
/// Windows. Sin escuchar la tecla Windows no se sabe, y se queda la de Windows.
pub fn win_e(tick: u32) -> Option<usize> {
    let age = Duration::from_millis(unsafe { GetTickCount() }.wrapping_sub(tick) as u64);
    let when = Instant::now().checked_sub(age)?;
    WIN_E.with_borrow_mut(|w| w.shown(win_held() && held(VK_E), when))
}

/// Lo que se ha sabido de una ventana de esa pulsación. Devuelve la que hay que cambiar, si toca.
pub fn answer_win_e(id: usize, window: isize, is_it: Option<bool>) -> Option<isize> {
    WIN_E.with_borrow_mut(|w| w.answer(id, window, is_it, own_windows(), Instant::now()))
}

/// Mira cómo están las teclas de Win+E. Devuelve si hay que volver a mirar enseguida: solo
/// mientras la tecla Windows está abajo.
pub fn watch_win_e() -> bool {
    WIN_E.with_borrow_mut(|w| w.win && w.look(win_held(), held(VK_E), own_windows(), Instant::now()))
}

fn own_windows() -> usize {
    let class = windows::core::HSTRING::from(crate::archivos::CLASS_NAME);
    let mut last = None;
    std::iter::from_fn(|| {
        last = unsafe { FindWindowExW(None, last, &class, None) }.ok();
        last
    })
    .count()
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

    /// Con la tecla Windows abajo desde el principio.
    fn presses() -> (WinE, impl Fn(u64) -> Instant) {
        let start = Instant::now();
        let mut w = WinE { win: false, free: None, press: None, last: 0 };
        w.windows(false, false, 0, start);
        (w, move |ms| start + Duration::from_millis(ms))
    }

    #[test]
    fn each_win_e_is_answered_once() {
        // Un toque: la ventana sale con las teclas ya sueltas
        let (mut w, at) = presses();
        w.letter(true, 0, at(40));
        w.windows(true, false, 0, at(45));
        let id = w.shown(false, at(70)).unwrap();
        assert_eq!(w.answer(id, 7, Some(true), 0, at(90)), Some(7));
        assert_eq!(w.answer(id, 7, Some(true), 0, at(95)), None);
        assert_eq!(w.shown(false, at(800)), None);

        // Sale con ellas abajo y se sueltan enseguida: otra carpeta a los 800 ms no es suya
        let (mut w, at) = presses();
        let id = w.shown(true, at(50)).unwrap();
        assert_eq!(w.answer(id, 7, Some(true), 0, at(70)), Some(7));
        w.letter(true, 0, at(120));
        assert_eq!(w.shown(false, at(800)), None);

        // Dos seguidas sin soltar la tecla Windows: cada una la suya
        let (mut w, at) = presses();
        for (n, ms) in [(1, 100), (2, 400)] {
            w.letter(true, n - 1, at(ms));
            let id = w.shown(false, at(ms + 30)).unwrap();
            assert_eq!(w.answer(id, n as isize, Some(true), n - 1, at(ms + 60)), Some(n as isize));
            assert!(w.look(true, false, n, at(ms + 200)));
        }
    }

    #[test]
    fn holding_the_keys_is_one_press() {
        // La E se ve bajar por Raw Input, al mirar o al salir la ventana; contestada o no
        for how in 0..3 {
            for answered in [true, false] {
                let (mut w, at) = presses();
                match how {
                    0 => w.letter(false, 0, at(30)),
                    1 => assert!(w.look(true, true, 0, at(30))),
                    _ => {}
                }
                let id = w.shown(true, at(50)).unwrap();
                assert_eq!(w.answer(id, 7, Some(answered), 0, at(70)), answered.then_some(7));
                for ms in [600, 1_200, 1_500] {
                    w.letter(false, 0, at(ms));
                    assert!(w.look(true, true, 0, at(ms)));
                    w.windows(false, true, 0, at(ms));
                }
                assert_eq!(w.shown(true, at(1_510)), None);
                w.letter(true, 0, at(1_600));
                w.windows(true, false, 0, at(1_610));
                assert_eq!(w.shown(false, at(1_700)), None);
                // Y la siguiente sí cuenta
                w.windows(false, false, 0, at(2_500));
                w.letter(true, 0, at(2_540));
                assert!(w.shown(false, at(2_550)).is_some());
            }
        }
        // La primera ventana sale pasado el segundo, con las teclas aún abajo
        let (mut w, at) = presses();
        w.letter(false, 0, at(0));
        assert_eq!(w.shown(true, at(1_500)), None);
        let (mut w, at) = presses();
        w.look(true, true, 0, at(30));
        assert_eq!(w.shown(true, at(1_500)), None);
        // La barra ha estado parada y no se sabe cuándo bajó la E
        let (mut w, at) = presses();
        assert_eq!(w.shown(true, at(1_500)), None);
        // La E ya estaba abajo antes que la tecla Windows
        let (mut w, at) = presses();
        w.windows(true, false, 0, at(10));
        w.windows(false, true, 0, at(20));
        assert_eq!(w.shown(true, at(50)), None);
    }

    #[test]
    fn with_two_possible_windows_none_is_closed() {
        // Dos en el mismo sitio, contesten en el orden que contesten
        for order in [[1, 2], [2, 1]] {
            let (mut w, at) = presses();
            w.letter(true, 0, at(0));
            let id = w.shown(false, at(30)).unwrap();
            assert_eq!(w.shown(false, at(80)), Some(id));
            let done = [0, 1].map(|i| w.answer(id, order[i], Some(true), 0, at(120 + i as u64 * 90)));
            assert_eq!(done, [None, None]);
        }
        // Una es otra carpeta: se cambia la que es, cuando se sabe de las dos
        let (mut w, at) = presses();
        w.letter(true, 0, at(0));
        let id = w.shown(false, at(30)).unwrap();
        w.shown(false, at(35));
        assert_eq!(w.answer(id, 2, Some(true), 0, at(60)), None);
        assert_eq!(w.answer(id, 1, Some(false), 0, at(70)), Some(2));
    }

    #[test]
    fn a_window_that_cannot_be_read_keeps_them_all() {
        for order in [[(1, None), (2, Some(true))], [(2, Some(true)), (1, None)]] {
            let (mut w, at) = presses();
            w.letter(true, 0, at(0));
            let id = w.shown(false, at(30)).unwrap();
            w.shown(false, at(80));
            for (i, (window, is_it)) in order.into_iter().enumerate() {
                assert_eq!(w.answer(id, window, is_it, 0, at(150 + i as u64 * 580)), None);
            }
            // Ni con otra que salga después de la misma pulsación
            w.shown(false, at(900));
            assert_eq!(w.answer(id, 3, Some(false), 0, at(950)), None);
        }
    }

    #[test]
    fn an_answer_is_only_for_its_press() {
        // Llega cuando ya hay otra pulsación, y no estorba a la nueva
        let (mut w, at) = presses();
        w.letter(true, 0, at(0));
        let old = w.shown(false, at(900)).unwrap();
        w.look(true, false, 0, at(1_090));
        w.letter(true, 0, at(1_100));
        let new = w.shown(false, at(1_130)).unwrap();
        w.shown(false, at(1_135));
        assert_eq!(w.answer(new, 2, Some(true), 0, at(1_138)), None);
        assert_eq!(w.answer(old, 1, Some(true), 0, at(1_140)), None);
        assert_eq!(w.answer(new, 3, Some(false), 0, at(1_150)), Some(2));
        // Tarda demasiado
        let (mut w, at) = presses();
        w.letter(true, 0, at(0));
        let id = w.shown(false, at(50)).unwrap();
        assert_eq!(w.answer(id, 1, Some(true), 0, at(5_000)), None);
        // La nuestra ya ha salido, aunque después se vuelva a pulsar la tecla Windows
        let (mut w, at) = presses();
        w.letter(true, 0, at(20));
        w.windows(true, false, 0, at(30));
        let id = w.shown(false, at(50)).unwrap();
        w.windows(false, false, 1, at(100));
        assert_eq!(w.answer(id, 1, Some(true), 1, at(150)), None);
    }

    #[test]
    fn a_win_e_waits_only_for_its_time() {
        let (mut w, at) = presses();
        w.letter(true, 0, at(0));
        assert_eq!(w.shown(false, at(1_100)), None);
        // Salió antes de la pulsación, aunque se sepa después
        let (mut w, at) = presses();
        w.look(true, false, 0, at(500));
        w.letter(true, 0, at(520));
        assert_eq!(w.shown(false, at(400)), None);
        // Escribir una E no es Win+E
        let (mut w, at) = presses();
        w.windows(true, false, 0, at(10));
        w.letter(false, 0, at(2_000));
        w.letter(true, 0, at(2_005));
        assert_eq!(w.shown(false, at(2_010)), None);
        // No se vio soltar la tecla Windows
        let (mut w, at) = presses();
        assert!(!w.look(false, false, 0, at(10)));
        w.letter(true, 0, at(20));
        assert_eq!(w.shown(false, at(30)), None);
    }

    #[test]
    fn it_recovers_after_a_lost_release() {
        use Do::*;
        // Win+L: al bloquear no llega la subida
        let steps = [(WIN, false, 0), (76, false, 50), (WIN, false, 9_000), (WIN, true, 9_080)];
        assert_eq!(run(&steps), [Mask, Nothing, Mask, Open]);
    }
}
