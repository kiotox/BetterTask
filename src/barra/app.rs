//! Ventanas, eventos y bucle principal.
//!
//! Los procedimientos de ventana solo apuntan lo ocurrido en una cola; el estado
//! se toca únicamente desde el bucle, así no hay reentradas. Sin animaciones en
//! marcha el proceso duerme en `GetMessageW`: no hay sondeos ni más temporizadores
//! periódicos que el del reloj, una vez por minuto, y el del monitor de
//! rendimiento, que se para cuando no hay ninguna barra a la vista.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime};

use windows::core::{w, Result, BOOL, HSTRING, PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::{GetTimeFormatEx, TIME_NOSECONDS};
use windows::Win32::Graphics::Dwm::{DwmFlush, DwmSetWindowAttribute, DWMWA_EXCLUDED_FROM_PEEK};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::NetworkManagement::IpHelper::{MIB_IPINTERFACE_ROW, MIB_NOTIFICATION_TYPE};
use windows::Win32::System::ApplicationInstallationAndServicing::{
    ActivateActCtx, CreateActCtxW, ACTCTXW,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Power::{GetSystemPowerStatus, RegisterPowerSettingNotification, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Power::POWERBROADCAST_SETTING;
use windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
use windows::Win32::System::WindowsProgramming::ACTCTX_FLAG_RESOURCE_NAME_VALID;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, ShellExecuteExW, HDROP, SEE_MASK_HMONITOR, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHELLEXECUTEINFOW_0,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::barra::anim::{approach, dock, share, slots, spread, Content, Item, Tween, CLOCK, FIRST_APP, MEDIA, NET, PERF, POWER, QUICK, SOUND, START, TRAY};
use crate::paneles::calendar::{self, Calendar};
use crate::paneles::card::{self, Card, Kind, CARD_CLASS, TRAY_ICON};
use crate::inicio::catalog;
use crate::sistema::front;
use crate::sistema::startup;
use crate::sistema::wine::WINDOWS_HOME;
use crate::barra::gfx::{Fonts, Gfx, Icon, Player, Scene, Strip, View, ART, BADGE, PLAY, SHADOW};
use crate::comun::icons::{self, Origin};
use crate::barra::media::{self, Cmd, Media, Song};
use crate::barra::net::{self, Net};
use crate::barra::order;
use crate::comun::paint::Rect;
use crate::barra::perf::{self, Perf};
use crate::barra::pins;
use crate::barra::places::{self, Group, Place, Saved, Side, SIDES};
use crate::inicio::power::{self, Power};
use crate::paneles::quick::{self, Only, Quick, Tab};
use crate::barra::screens::{self, monitors, Screen};
use crate::barra::sound;
use crate::inicio::start::{Act, Start, What, START_CLASS};
use crate::ajustes;
use crate::comun::settings::{accent, centered, Config, Palette, ThemeMode};
use crate::comun::theme::System;
use crate::sistema::taskbar;
use crate::barra::tray::{self, Click};
use crate::comun::util::{class_name, from_wide, log, wide};
use crate::sistema::wine;
use crate::sistema::winkey;
use crate::barra::winlist::{self, Link, Model};

pub const CONTROLLER_CLASS: PCWSTR = w!("BetterTaskController");
const BAR_CLASS: PCWSTR = w!("BetterTaskBar");

/// Medidas de la barra, en puntos.
struct Look {
    height: f32,
    /// Margen hasta el borde de la pantalla.
    gap: f32,
    /// Aire entre una ventana maximizada y la barra, si se le reserva sitio.
    air: f32,
    slot: f32,
    icon: f32,
    pad: f32,
    line: f32,
    corner: f32,
    clock: f32,
    quick: f32,
    battery: f32,
    perf: f32,
    tray: f32,
    net: f32,
    speed: f32,
    /// Ancho máximo del reproductor.
    player: f32,
}

fn look(config: &Config) -> Look {
    let normal = Look {
        height: 56.0, gap: 12.0, air: 8.0, slot: 48.0, icon: 28.0, pad: 8.0, line: 17.0, corner: 16.0,
        clock: 88.0, quick: 40.0, battery: 78.0, perf: 132.0, tray: 28.0, net: 36.0, speed: 64.0, player: 210.0,
    };
    let small = Look {
        height: 44.0, gap: 8.0, air: 6.0, slot: 38.0, icon: 22.0, pad: 6.0, line: 15.0, corner: 13.0,
        clock: 80.0, quick: 34.0, battery: 76.0, perf: 120.0, tray: 26.0, net: 32.0, speed: 60.0, player: 190.0,
    };
    match (config.floating, config.small) {
        (true, true) => small,
        (true, false) => normal,
        (false, true) => Look { height: 40.0, icon: 20.0, gap: 0.0, air: 0.0, pad: 0.0, ..small },
        (false, false) => Look { height: 48.0, slot: 44.0, icon: 24.0, gap: 0.0, air: 0.0, pad: 0.0, ..normal },
    }
}

const MARGIN: f32 = 8.0;
/// Hueco entre dos islas.
const ISLAND_GAP: f32 = 10.0;
/// Reproductor reducido a la carátula y el botón; con menos sitio no se enseña.
const PLAYER_MIN: f32 = 66.0;
/// Monitor de rendimiento apretado: las cifras aún se leen.
const PERF_MIN: f32 = 102.0;
/// Lo que sigue a la vista después de cerrarse lo que sonaba.
const PLAYER_LINGER_MS: u32 = 5_000;
/// Cuánto cambia el volumen cada paso de la rueda.
const VOLUME_STEP: f32 = 0.05;
/// Segundos que avanza o retrocede cada paso de la rueda sobre la línea de tiempo.
const SEEK_STEP: f64 = 5.0;
/// Ficha del icono de lo que suena cuando su aplicación no está en la barra.
const PLAYER_ICON: u32 = 0;
/// La bandeja aguanta un poco más que las vistas previas al apartar el ratón.
const TRAY_CLOSE_MS: u32 = 900;
const PEEK_MS: u32 = 15_000;

// Crecimiento de los iconos en la barra flotante
const ZOOM: f32 = 1.4;
const ZOOM_NEAR: f32 = 1.14;

const HIDE_TIME: f32 = 0.280;
/// Lo que se queda a la vista tras quitar algo desde su menú, que deja el ratón fuera de ella.
const LINGER: Duration = Duration::from_millis(4_000);
/// Lo que tarda en volver a esconderse al apartar el ratón.
const HIDE_AGAIN_MS: u32 = 450;
const CARD_DELAY_MS: u32 = 250;
/// Lo que tarda una isla en asentarse al soltarla.
const SETTLE_TIME: f32 = 0.240;
/// Desde qué distancia tira el imán.
const MAGNET: f32 = 14.0;
/// Tiempo para llegar desde la línea del borde hasta una isla que está lejos de él.
const TRAVEL: Duration = Duration::from_millis(1_500);

const T_RESCAN: usize = 1;
const T_CLOCK: usize = 2;
const T_PEEK: usize = 3;
const T_REBUILD: usize = 4;
const T_COVER: usize = 5;
const T_HIDE: usize = 6;
const T_CARD: usize = 7;
const T_CARD_CLOSE: usize = 8;
const T_PERF: usize = 9;
const T_AREA: usize = 10;
const T_TRAY: usize = 11;
const T_NET: usize = 12;
const T_ADOPT: usize = 13;
const T_PLAYER: usize = 14;
const T_PROGRESS: usize = 15;
const T_RECALL: usize = 16;
const T_CATALOG: usize = 17;
const T_KEY: usize = 18;
const T_FRONT: usize = 19;
const T_TIP: usize = 20;
const T_NOTICES: usize = 21;
const T_WINE: usize = 22;
/// Esperas entre intentos de quedarse con Win+E cuando aún no está libre.
const WINE_WAITS: [u32; 4] = [1_000, 3_000, 8_000, 20_000];
/// Lo que tarda el texto de ayuda, y al pasar de un icono a otro.
const TIP_MS: u32 = 450;
const TIP_AGAIN_MS: u32 = 80;
/// Alto máximo del panel de ajustes rápidos, en puntos.
const QUICK_TALL: f32 = 720.0;
/// Lo que se espera al atajo con el que se abre el menú antes de dar paso al de Windows.
const KEY_WAIT_MS: u32 = 250;

const WM_WAKE: u32 = WM_APP + 1;
const WM_NETWORK: u32 = WM_APP + 2;
const WM_MEDIA: u32 = WM_APP + 3;
const WM_ICONS: u32 = WM_APP + 4;
const WM_CATALOG: u32 = WM_APP + 5;
const WM_LINKS: u32 = WM_APP + 6;
const WM_QUICK: u32 = WM_APP + 7;
const WM_NOTICES: u32 = WM_APP + 8;
const WM_FAKE_MOUSE: u32 = WM_APP + 9;
const WM_SOUND: u32 = WM_APP + 10;
/// Esc mientras se arrastra: la barra no tiene el teclado.
const ESCAPE_KEY: i32 = 1;
/// La tecla Windows pulsada sola, según `winkey`.
const START_KEY: i32 = 2;
/// Win+E, cuando el Explorador lo deja libre.
const EXPLORER_KEY: i32 = 3;

// Avisos del shell sin nombre en la cabecera pública.
const SHELL_HIGHBIT: u32 = 0x8000;
const SHELL_FLASH: u32 = 0x8006;
const SHELL_FULLSCREEN_ENTER: u32 = 0x35;
const SHELL_FULLSCREEN_EXIT: u32 = 0x36;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Button {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Ev {
    Paint(HWND),
    Move(HWND, POINT),
    Leave(HWND),
    Down(HWND, Button, POINT),
    Up(HWND, Button, POINT),
    Wheel(HWND, i32),
    Shell(u32, HWND),
    Rescan,
    RescanSoon,
    Clock,
    Settings,
    DisplayChanged,
    Rebuild,
    ExplorerRestarted,
    TrayShown,
    PeekEnd,
    Power,
    /// Alguna ventana puede haber tapado o destapado una barra.
    Cover,
    HideAgain,
    CardOpen,
    CardClose,
    Perf,
    Screen(bool),
    WorkArea,
    FixArea,
    Tray,
    Adopt,
    Recall,
    /// La tecla Windows.
    StartKey,
    /// Win+E.
    ExplorerKey,
    ExplorerKeyRetry,
    Catalog,
    CatalogNews,
    /// Ha llegado lo que se le pidió al ayudante sobre accesos directos.
    Links,
    /// Se han soltado archivos en la barra: están en `DROPPED`.
    Dropped,
    /// Ha llegado algún cambio desde la ventana de configuración: están en `CHANGES`.
    Changed,
    /// Lo que se escribe en el menú de inicio, y las teclas que no escriben: cuál, Ctrl y Mayús.
    Char(HWND, u16),
    Key(HWND, u16, bool, bool),
    Network,
    Inactive(HWND),
    Escape(HWND),
    /// Otro programa se ha quedado con el ratón a medio arrastrar.
    CaptureLost(HWND),
    Media,
    Icons,
    PlayerGone,
    Progress,
    /// Toca enseñar el texto de ayuda.
    Tip,
    /// Novedades para el panel de ajustes rápidos.
    Quick,
    /// Puede haber llegado o desaparecido alguna notificación.
    AskNotices,
    /// Las que hay.
    Notices(usize),
    /// Otro volumen general o, si es cierto, otra salida.
    Sound(bool),
    Quit,
}

/// Ventana a la que avisa `on_network`, que corre en otro hilo.
static NETWORK_TARGET: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static QUEUE: RefCell<Vec<Ev>> = const { RefCell::new(Vec::new()) };
    static CONTROLLER: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static SHELL_MSG: Cell<u32> = const { Cell::new(0) };
    static TRAY_OPEN: Cell<bool> = const { Cell::new(false) };
    static COVER_PENDING: Cell<bool> = const { Cell::new(false) };
    static RESTART_MSG: Cell<u32> = const { Cell::new(0) };
    static DROPPED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static CHANGES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Dónde está el ratón simulado, en la versión de prueba.
    static FAKE_MOUSE: Cell<POINT> = const { Cell::new(POINT { x: 0, y: 0 }) };
}

fn push(ev: Ev) {
    let was_empty = QUEUE.with_borrow_mut(|q| {
        let empty = q.is_empty();
        match (q.last_mut(), ev) {
            (Some(Ev::Move(h, x)), Ev::Move(h2, x2)) if *h == h2 => *x = x2,
            // Dos pasos de rueda iguales son dos pasos, y dos letras, dos letras
            (Some(last), _) if *last == ev && !matches!(ev, Ev::Wheel(..) | Ev::Char(..) | Ev::Key(..)) => {}
            _ => q.push(ev),
        }
        empty
    });
    // Los mensajes enviados se atienden dentro de GetMessage sin que retorne:
    // hace falta uno publicado para despertar al bucle.
    if was_empty {
        unsafe {
            let _ = PostMessageW(Some(CONTROLLER.get()), WM_WAKE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Agrupa las ráfagas (arrastrar una ventana) en una comprobación cada 50 ms.
fn cover_soon() {
    if !COVER_PENDING.replace(true) {
        unsafe {
            SetTimer(Some(CONTROLLER.get()), T_COVER, 50, None);
        }
    }
}

fn next_event() -> Option<Ev> {
    QUEUE.with_borrow_mut(|q| if q.is_empty() { None } else { Some(q.remove(0)) })
}

unsafe extern "system" fn controller_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            if wp.0 != T_CLOCK {
                let _ = KillTimer(Some(hwnd), wp.0);
            }
            match wp.0 {
                T_RESCAN => push(Ev::Rescan),
                T_CLOCK => push(Ev::Clock),
                T_PEEK => push(Ev::PeekEnd),
                T_REBUILD => push(Ev::Rebuild),
                T_COVER => {
                    COVER_PENDING.set(false);
                    push(Ev::Cover);
                }
                T_HIDE => push(Ev::HideAgain),
                T_CARD => push(Ev::CardOpen),
                T_CARD_CLOSE => push(Ev::CardClose),
                T_PERF => push(Ev::Perf),
                T_AREA => push(Ev::FixArea),
                T_WINE => push(Ev::ExplorerKeyRetry),
                T_TRAY => push(Ev::Tray),
                T_NET => push(Ev::Network),
                T_ADOPT => push(Ev::Adopt),
                T_PLAYER => push(Ev::PlayerGone),
                T_PROGRESS => push(Ev::Progress),
                T_RECALL => push(Ev::Recall),
                T_CATALOG => push(Ev::Catalog),
                T_TIP => push(Ev::Tip),
                T_NOTICES => push(Ev::AskNotices),
                // Un juego puede pedir que no haya atajos mientras está delante. El menú de
                // Windows ya no iba a salir: se pide, para que la tecla no se quede sin hacer nada
                T_FRONT => {
                    if front::check() {
                        SetTimer(Some(hwnd), T_FRONT, front::WAIT_MS, None);
                    }
                }
                T_KEY => {
                    if winkey::opening() {
                        tap(&[VK_LWIN]);
                    }
                }
                _ => {}
            }
        }
        WM_SETTINGCHANGE if wp.0 == SPI_SETWORKAREA.0 as usize => push(Ev::WorkArea),
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED => push(Ev::Settings),
        WM_TIMECHANGE => push(Ev::Clock),
        WM_DISPLAYCHANGE => push(Ev::DisplayChanged),
        WM_POWERBROADCAST => {
            // Al volver de la suspensión, Windows puede haber repuesto el espacio de su barra
            if wp.0 as u32 == PBT_APMRESUMEAUTOMATIC {
                push(Ev::WorkArea);
            }
            if wp.0 as u32 == PBT_POWERSETTINGCHANGE && lp.0 != 0 {
                let setting = &*(lp.0 as *const POWERBROADCAST_SETTING);
                if setting.PowerSetting == GUID_CONSOLE_DISPLAY_STATE {
                    push(Ev::Screen(setting.Data[0] != 0));
                    return LRESULT(1);
                }
            }
            push(Ev::Power);
            push(Ev::Clock);
            return LRESULT(1);
        }
        // Los cambios de red llegan en ráfaga: se mira cuando se asientan
        WM_NETWORK => {
            SetTimer(Some(hwnd), T_NET, 400, None);
        }
        WM_MEDIA => push(Ev::Media),
        WM_ICONS => push(Ev::Icons),
        WM_CATALOG => push(Ev::CatalogNews),
        WM_LINKS => push(Ev::Links),
        WM_QUICK => push(Ev::Quick),
        WM_NOTICES => push(Ev::Notices(wp.0)),
        WM_SOUND => push(Ev::Sound(wp.0 != 0)),
        WM_INPUT => {
            if winkey::input(lp) {
                SetTimer(Some(hwnd), T_KEY, KEY_WAIT_MS, None);
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        WM_HOTKEY if wp.0 == START_KEY as usize => {
            // Con lp = 1 lo pide la prueba
            if winkey::opening() || cfg!(feature = "prueba") && lp.0 == 1 {
                let _ = KillTimer(Some(hwnd), T_KEY);
                push(Ev::StartKey);
            } else {
                front::hotkey();
            }
        }
        WM_HOTKEY if wp.0 == ESCAPE_KEY as usize => push(Ev::Escape(HWND::default())),
        WM_HOTKEY if wp.0 == EXPLORER_KEY as usize => push(Ev::ExplorerKey),
        // Contestar 1 es decir a la ventana de configuración que el cambio está guardado
        WM_COPYDATA => {
            let Some(line) = ajustes::received(lp) else { return LRESULT(0) };
            // Se guarda antes de contestar: si no se puede, la ventana lo dice
            if !Config::load().put(&line) {
                return LRESULT(0);
            }
            CHANGES.with_borrow_mut(|c| c.push(line));
            push(Ev::Changed);
            return LRESULT(1);
        }
        WM_CLOSE => push(Ev::Quit),
        WM_ENDSESSION if wp.0 != 0 => {
            taskbar::restore();
            // Windows va a cerrarnos a la fuerza: así el vigilante sabe que es una salida normal
            std::process::exit(crate::sistema::guard::DONE);
        }
        m if m == SHELL_MSG.get() => push(Ev::Shell(wp.0 as u32, HWND(lp.0 as *mut _))),
        m if m == RESTART_MSG.get() => {
            if !tray::announcing() {
                push(Ev::ExplorerRestarted);
            }
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

unsafe extern "system" fn bar_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let at = POINT { x: lp.0 as u16 as i16 as i32, y: (lp.0 >> 16) as u16 as i16 as i32 };
    match msg {
        WM_PAINT => {
            let _ = ValidateRect(Some(hwnd), None);
            push(Ev::Paint(hwnd));
        }
        WM_ERASEBKGND => return LRESULT(1),
        // Ratón simulado en coordenadas del escritorio: la ventana se mueve al arrastrarla
        WM_FAKE_MOUSE if cfg!(feature = "prueba") => {
            FAKE_MOUSE.set(at);
            push(Ev::Move(hwnd, POINT { x: -1, y: -1 }));
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            // Con un ratón simulado, Windows avisaría al instante de que no está encima
            if cfg!(not(feature = "prueba")) {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut track);
            }
            push(Ev::Move(hwnd, at));
        }
        WM_MOUSELEAVE => push(Ev::Leave(hwnd)),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => push(Ev::Down(hwnd, Button::Left, at)),
        WM_LBUTTONUP => push(Ev::Up(hwnd, Button::Left, at)),
        WM_MBUTTONDOWN => push(Ev::Down(hwnd, Button::Middle, at)),
        WM_MBUTTONUP => push(Ev::Up(hwnd, Button::Middle, at)),
        WM_RBUTTONDOWN => push(Ev::Down(hwnd, Button::Right, at)),
        WM_RBUTTONUP => push(Ev::Up(hwnd, Button::Right, at)),
        WM_MOUSEWHEEL => push(Ev::Wheel(hwnd, (wp.0 >> 16) as u16 as i16 as i32)),
        WM_DPICHANGED => push(Ev::DisplayChanged),
        WM_ACTIVATE if wp.0 as u32 & 0xffff == WA_INACTIVE => push(Ev::Inactive(hwnd)),
        WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize => push(Ev::Escape(hwnd)),
        WM_KEYDOWN => push(Ev::Key(hwnd, wp.0 as u16, false, GetKeyState(VK_SHIFT.0 as i32) < 0)),
        WM_DROPFILES => {
            let drop = HDROP(wp.0 as *mut _);
            for i in 0..DragQueryFileW(drop, u32::MAX, None).min(20) {
                let mut path = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
                DragQueryFileW(drop, i, Some(&mut path));
                DROPPED.with_borrow_mut(|d| d.push(from_wide(&path)));
            }
            DragFinish(drop);
            push(Ev::Dropped);
        }
        WM_CAPTURECHANGED => push(Ev::CaptureLost(hwnd)),
        // Alt+F4 no debe llevarse solo una de las barras
        WM_CLOSE => {}
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

/// La del menú de inicio: como las demás, pero recibe el teclado.
unsafe extern "system" fn start_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_ACTIVATE as isize),
        WM_CHAR => push(Ev::Char(hwnd, wp.0 as u16)),
        WM_KEYDOWN | WM_SYSKEYDOWN if wp.0 != VK_ESCAPE.0 as usize => {
            let held = |key: VIRTUAL_KEY| GetKeyState(key.0 as i32) < 0;
            push(Ev::Key(hwnd, wp.0 as u16, held(VK_CONTROL), held(VK_SHIFT)));
            // Alt+F4 y compañía siguen su camino
            if msg == WM_SYSKEYDOWN && wp.0 != VK_F10.0 as usize {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
        }
        WM_CLOSE => push(Ev::Escape(hwnd)),
        _ => return bar_proc(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

unsafe extern "system" fn on_tray_shown(
    _: HWINEVENTHOOK, _: u32, hwnd: HWND, object: i32, _: i32, _: u32, _: u32,
) {
    if object == OBJID_WINDOW.0 && taskbar::is_tray_class(&class_name(hwnd)) {
        push(Ev::TrayShown);
    }
}

unsafe extern "system" fn on_cloak(_: HWINEVENTHOOK, _: u32, hwnd: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object == OBJID_WINDOW.0 {
        push(Ev::RescanSoon);
        if shows_notices(hwnd) {
            SetTimer(Some(CONTROLLER.get()), T_NOTICES, 1_500, None);
        }
    }
}

/// Las ventanas con las que Windows enseña un aviso o su centro de notificaciones. No hay otra
/// forma de saber que ha llegado uno: a un programa sin empaquetar no se lo dice.
unsafe fn shows_notices(hwnd: HWND) -> bool {
    if class_name(hwnd) != "Windows.UI.Core.CoreWindow" {
        return false;
    }
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    let exe = winlist::exe_of(pid).to_lowercase();
    exe.ends_with(r"\shellexperiencehost.exe") || exe.ends_with(r"\shellhost.exe")
}

/// Solo escucha a la ventana en primer plano: hacerlo con todas despertaría al
/// proceso con cada movimiento del ratón.
unsafe extern "system" fn on_moved(_: HWINEVENTHOOK, _: u32, _: HWND, object: i32, child: i32, _: u32, _: u32) {
    if object == OBJID_WINDOW.0 && child == 0 {
        cover_soon();
    }
}

/// Llega desde un hilo de Windows: solo se avisa al bucle principal.
unsafe extern "system" fn on_network(_: *const c_void, _: *const MIB_IPINTERFACE_ROW, _: MIB_NOTIFICATION_TYPE) {
    let controller = HWND(NETWORK_TARGET.load(Ordering::Relaxed) as *mut _);
    let _ = PostMessageW(Some(controller), WM_NETWORK, WPARAM(0), LPARAM(0));
}

/// Un icono de la bandeja ha cambiado. Solo despierta al proceso si se está viendo.
fn on_tray_changed() {
    if TRAY_OPEN.get() {
        unsafe {
            SetTimer(Some(CONTROLLER.get()), T_TRAY, 100, None);
        }
    }
}

/// Una ventana de la barra: una isla, o la barra entera si no se separa.
///
/// Los elementos se miden dentro del dibujo, que es la isla con sitio alrededor para la
/// sombra; la posición de la isla, dentro de su monitor.
struct Bar {
    hwnd: HWND,
    tooltip: HWND,
    monitor: HMONITOR,
    /// Nombre estable del monitor, para recordar los sitios.
    key: Rc<str>,
    /// Zona del monitor en el escritorio.
    area: RECT,
    /// Las de los demás monitores.
    neighbors: Rc<[RECT]>,
    group: Group,
    /// Sitio para la sombra a cada lado del dibujo.
    shade: f32,
    tall: f32,
    /// Margen hasta el borde de la pantalla.
    gap: f32,
    pad: f32,
    zoom: bool,
    /// Punto de la isla que marca su posición: 0, la izquierda; 0,5, el centro; 1, la derecha.
    /// Cuando cambia de ancho, crece desde ahí.
    frac: f32,
    x: Tween,
    y: Tween,
    w: f32,
    to_w: f32,
    /// Opacidad: una isla sin nada se desvanece.
    vis: f32,
    empty: bool,
    /// Borde por el que se esconde, y si está pegada a él.
    side: Side,
    stuck: bool,
    /// En la mitad de arriba: iconos y menús salen hacia abajo.
    flipped: bool,
    /// Se está arrastrando.
    held: bool,
    /// Una ventana ocupa su sitio.
    covered: bool,
    /// Desde cuándo está traída a la vista con el ratón.
    revealed: Option<Instant>,
    /// El ratón ha llegado a ella desde que salió.
    reached: bool,
    /// Hasta cuándo sigue a la vista aunque el ratón no esté en ella.
    linger: Option<Instant>,
    inside: bool,
    hide: Tween,
    scale: f32,
    fonts: Rc<Fonts>,
    items: Vec<Item>,
    hover: Option<u32>,
    pressed: Option<(u32, Button)>,
    fullscreen: Option<HWND>,
    visible: bool,
    /// Columnas pendientes de pintar (izquierda, derecha).
    dirty: Option<(f32, f32)>,
    /// Lo que enseña ahora su ventana; nada si está oculta.
    shown: Option<View>,
}

impl Bar {
    fn floating(&self) -> bool {
        self.pad > 0.0
    }

    /// Escondida, o escondiéndose.
    fn tucked(&self) -> bool {
        self.hide.to() > 0.0
    }

    fn room(&self) -> (f32, f32) {
        ((self.area.right - self.area.left) as f32, (self.area.bottom - self.area.top) as f32)
    }

    /// Donde está o va a quedar, dentro del monitor.
    fn target(&self) -> Rect {
        let left = (self.x.to() - self.frac * self.to_w).round();
        Rect { left, top: self.y.to(), right: left + self.to_w, bottom: self.y.to() + self.tall }
    }

    /// Lo mismo, en el escritorio.
    fn zone(&self) -> RECT {
        let r = self.target();
        RECT {
            left: self.area.left + r.left as i32,
            top: self.area.top + r.top as i32,
            right: self.area.left + r.right as i32,
            bottom: self.area.top + r.bottom as i32,
        }
    }

    fn left(&self) -> f32 {
        self.x.value() - self.frac * self.w
    }

    /// Cambia el punto de anclaje sin moverla.
    fn anchor(&mut self, frac: f32) {
        self.x.shift((frac - self.frac) * self.w);
        self.frac = frac;
    }

    /// La manda a un sitio. Si se está arrastrando, solo cambia de ancho.
    fn aim(&mut self, r: &Rect, frac: f32) {
        let width = r.right - r.left;
        let appears = std::mem::take(&mut self.empty) && self.vis == 0.0;
        self.to_w = width;
        if !self.held {
            if frac != self.frac {
                self.anchor(frac);
            }
            self.x.go(r.left + frac * width, SETTLE_TIME);
            self.y.go(r.top, SETTLE_TIME);
            self.orient();
        }
        if appears {
            self.settle();
        }
    }

    /// Salta a su sitio sin animación.
    fn settle(&mut self) {
        self.x.snap();
        self.y.snap();
        self.w = self.to_w;
    }

    /// Lo que depende de en qué parte de la pantalla está.
    fn orient(&mut self) {
        let (r, room) = (self.target(), self.room());
        let near = self.gap + 2.0 * self.scale;
        let zone = self.zone();
        // Bordes que dan a otro monitor
        let shared = SIDES.map(|side| {
            self.neighbors.iter().any(|n| {
                let (across, along) = (n.left < zone.right && zone.left < n.right, n.top < zone.bottom && zone.top < n.bottom);
                match side {
                    Side::Left => along && n.right == self.area.left,
                    Side::Right => along && n.left == self.area.right,
                    Side::Top => across && n.bottom == self.area.top,
                    Side::Bottom => across && n.top == self.area.bottom,
                }
            })
        });
        let side = places::side(&r, room, near, shared);
        let stuck = places::gaps(&r, room)[SIDES.iter().position(|s| *s == side).unwrap_or(3)] <= near;
        let flipped = self.floating() && r.top + r.bottom < room.1;
        if (side, stuck, flipped) != (self.side, self.stuck, self.flipped) {
            (self.side, self.stuck, self.flipped) = (side, stuck, flipped);
            self.mark_all();
        }
    }

    /// Tamaño del dibujo, con el sitio para la sombra.
    fn size(&self) -> (i32, i32) {
        ((self.w.round() + self.shade * 2.0) as i32, (self.tall + self.shade * 2.0) as i32)
    }

    /// Parte del dibujo que se ve ahora: lo que sale del monitor se recorta, para que al
    /// esconderse no asome en el de al lado.
    fn view(&self) -> Option<View> {
        let hide = self.hide.value();
        if !self.visible || hide >= 1.0 || self.vis <= 0.0 {
            return None;
        }
        let ((w, h), room) = (self.size(), self.room());
        let (mut x, mut y) = (self.left().round() - self.shade, self.y.value().round() - self.shade);
        if hide > 0.0 {
            match self.side {
                Side::Bottom => y += hide * (room.1 - y),
                Side::Top => y -= hide * (y + h as f32),
                Side::Left => x -= hide * (x + w as f32),
                Side::Right => x += hide * (room.0 - x),
            }
        }
        let (x, y) = (x.round() as i32, y.round() as i32);
        let (left, top) = (x.max(0), y.max(0));
        let size = ((x + w).min(room.0 as i32) - left, (y + h).min(room.1 as i32) - top);
        (size.0 > 0 && size.1 > 0).then(|| View {
            at: POINT { x: self.area.left + left, y: self.area.top + top },
            size,
            from: POINT { x: left - x, y: top - y },
            alpha: (self.vis * 255.0).round() as u8,
        })
    }

    /// De la ventana al dibujo.
    fn local(&self, at: POINT) -> POINT {
        let from = self.shown.map_or(POINT::default(), |v| v.from);
        POINT { x: at.x + from.x, y: at.y + from.y }
    }

    fn mark(&mut self, left: f32, right: f32) {
        let (l, r) = self.dirty.unwrap_or((left, right));
        self.dirty = Some((l.min(left), r.max(right)));
    }

    fn mark_all(&mut self) {
        self.dirty = Some((0.0, f32::MAX));
    }

    /// Punto del dibujo si cae en la isla. Entre ella y el borde al que está pegada también
    /// vale: así se acierta lanzando el ratón contra el borde.
    fn on_panel(&self, at: POINT) -> Option<(f32, f32)> {
        if self.tucked() || self.held {
            return None;
        }
        let at = self.local(at);
        let (mut x, mut y) = (at.x as f32, at.y as f32);
        let (from, to) = (self.shade + self.pad, self.shade + self.w - self.pad - 1.0);
        match self.side {
            _ if !self.stuck => {}
            Side::Bottom => y = y.min(self.shade + self.tall - 1.0),
            Side::Top => y = y.max(self.shade),
            Side::Left if x < self.shade => x = from,
            Side::Right if x >= self.shade + self.w => x = to,
            _ => {}
        }
        let inside = x >= self.shade && x < self.shade + self.w && y >= self.shade && y < self.shade + self.tall;
        inside.then_some((x, y))
    }

    fn hit(&self, at: POINT) -> Option<u32> {
        let (x, _) = self.on_panel(at)?;
        self.items.iter().find(|i| i.shown && x >= i.to_x && x < i.to_x + i.to_w).map(|i| i.id)
    }

    fn set_flags(&mut self) {
        let over = self.items.iter().find(|i| Some(i.id) == self.hover && i.grows()).map(|i| (i.to_x, i.to_w));
        for item in &mut self.items {
            item.to_zoom = match over {
                Some((x, w)) if self.zoom && item.grows() => match (item.to_x - x).abs() / w.max(1.0) {
                    d if d < 0.5 => ZOOM,
                    d if d < 1.5 => ZOOM_NEAR,
                    _ => 1.0,
                },
                _ => 1.0,
            };
            item.hovered = self.hover == Some(item.id);
            item.pressed = item.hovered && self.pressed.is_some_and(|(id, _)| id == item.id);
        }
    }

    /// Pone un elemento en su sitio dentro del dibujo.
    fn place(&mut self, id: u32, x: f32, width: f32) {
        let index = self.items.iter().position(|i| i.id == id).unwrap_or_else(|| {
            // Los nuevos aparecen ya en su sitio
            self.items.push(Item { x, w: width, ..Item::new(id) });
            self.items.len() - 1
        });
        let item = &mut self.items[index];
        (item.shown, item.to_w) = (true, width);
        // El que se arrastra va donde esté el ratón
        if !item.lifted {
            item.to_x = x;
        }
    }

    fn goal(&self) -> f32 {
        if self.empty { 0.0 } else { 1.0 }
    }

    fn step(&mut self, dt: f32, animate: bool) {
        for tween in [&mut self.hide, &mut self.x, &mut self.y] {
            if animate {
                tween.step(dt);
            } else {
                tween.snap();
            }
        }
        let hidden = self.hide.done() && self.tucked();
        if !animate || hidden {
            if self.w != self.to_w {
                self.mark_all();
            }
            self.settle();
            self.vis = self.goal();
        } else {
            if approach(&mut self.w, self.to_w, dt, 0.070, 0.2) {
                self.mark_all();
            }
            let goal = self.goal();
            approach(&mut self.vis, goal, dt, 0.070, 0.01);
        }
        let mut zone: Option<(f32, f32)> = None;
        for item in &mut self.items {
            if item.settled() {
                continue;
            }
            let before = (item.x, item.x + item.w);
            if animate && !hidden {
                item.step(dt);
            } else {
                item.snap();
            }
            // Un icono crecido puede asomar de su hueco
            let spill = if self.zoom { 8.0 * self.scale } else { 1.0 };
            let (l, r) = (before.0.min(item.x) - spill, before.1.max(item.x + item.w) + spill);
            zone = Some(zone.map_or((l, r), |z: (f32, f32)| (z.0.min(l), z.1.max(r))));
        }
        // Una isla que se desvanece conserva su contenido hasta el final
        if !self.empty || self.vis == 0.0 {
            self.items.retain(|i| !i.gone());
        }
        if let Some((l, r)) = zone {
            self.mark(l, r);
        }
    }

    fn moving(&self) -> bool {
        self.visible
            && (![self.hide, self.x, self.y].iter().all(Tween::done)
                || self.w != self.to_w
                || self.vis != self.goal()
                || self.items.iter().any(|i| !i.settled()))
    }
}

/// Franja de un borde con la línea de una isla escondida en él, o de varias que están pegadas.
struct Edge {
    hwnd: HWND,
    /// Ventana de la primera de esas islas.
    lead: HWND,
    /// Lo último que se pintó: dónde, intensidad, aviso, tema y cambios de colores.
    shown: Option<(View, f32, bool, f32, u32)>,
}

/// Una isla cogida, que quizá se esté arrastrando.
struct Grab {
    hwnd: HWND,
    /// Punto de la pantalla en el que se cogió.
    start: POINT,
    /// Ese mismo punto dentro de la isla.
    offset: (f32, f32),
    active: bool,
    /// Lo que la desvía el imán ahora mismo.
    pull: (f32, f32),
    /// Dónde quedaría al soltarla.
    drop: (f32, f32),
    /// Tiempo entre fotogramas, en la versión de prueba.
    frames: Vec<f32>,
}

/// Un icono pulsado, que quizá se esté arrastrando.
struct Drag {
    /// Ventana en la que está: una barra o la tarjeta de la bandeja.
    hwnd: HWND,
    id: u32,
    start: POINT,
    /// Punto del icono por el que se ha cogido.
    grab: (f32, f32),
    /// Ya ha superado el umbral: no es un clic.
    active: bool,
    /// Orden de la barra al empezar, para poder cancelar.
    before: Vec<u32>,
    /// Es el icono de sonido, que puede pasar del desplegable a una isla: dónde estaba.
    sound: Option<Option<Group>>,
}

/// Iconos leídos por el ayudante.
struct IconBatch {
    sizes: (i32, i32),
    list: Vec<icons::Request>,
    found: Option<Vec<Option<icons::Found>>>,
}

/// Si ha cambiado la lista de aplicaciones, y los archivos recientes.
type CatalogNews = Option<(bool, Vec<catalog::Recent>)>;

/// Lo que contesta el ayudante sobre accesos directos; nada si ha fallado.
enum LinkNews {
    /// Los anclados de Windows.
    Windows(Option<Vec<Link>>),
    /// Los que hay que añadir a la barra, elegidos por la persona.
    Chosen(Option<Vec<Link>>),
    /// Los que ha soltado encima.
    Dropped(Option<Vec<Link>>),
}

struct State {
    gfx: Gfx,
    bars: Vec<Bar>,
    edges: Vec<Edge>,
    /// Todas las pantallas con su escala, tengan barra o no.
    every: Vec<(HMONITOR, f32)>,
    /// Sitios elegidos arrastrando.
    places: Vec<Saved>,
    grab: Option<Grab>,
    /// Monitores en los que hemos reservado sitio arriba.
    topped: HashSet<isize>,
    model: Model,
    icons: HashMap<u32, Option<Icon>>,
    /// Iconos pedidos que aún no han llegado.
    icons_asked: HashSet<u32>,
    icon_news: (Sender<IconBatch>, Receiver<IconBatch>),
    /// Tamaño de los iconos en reposo y crecidos, en píxeles.
    icon_size: (i32, i32),
    config: Config,
    link_news: (Sender<LinkNews>, Receiver<LinkNews>),
    /// Última vez que cambiaron los anclados de Windows.
    pinned_stamp: Option<SystemTime>,
    /// Hay abierta una ventana para elegir un archivo.
    choosing: bool,
    calendar: Calendar,
    /// Parte de un paso de la rueda sobre el calendario o los ajustes rápidos.
    turned: i32,
    quick: Quick,
    /// Notificaciones sin cerrar, para el contador.
    notices: usize,
    /// Botón del que sale el panel de ajustes rápidos: el suyo o el de sonido.
    quick_from: u32,
    /// Isla en la que se ve el icono de sonido: la elegida o, al arrastrarlo, la que tiene debajo.
    sound: Option<Group>,
    /// Solo con el icono en una isla.
    ear: Option<sound::Ear>,
    speaker: &'static str,
    /// Punto de la tarjeta por el que va el ratón.
    card_at: (f32, f32),
    card: Card,
    perf: Perf,
    net: Net,
    net_watch: HANDLE,
    /// Último clic izquierdo en la bandeja, para reconocer el doble.
    last_click: (u32, Instant),
    /// Quién tenía el foco antes de abrir la bandeja.
    before_tray: HWND,
    start: Start,
    catalog_news: (Sender<CatalogNews>, Receiver<CatalogNews>),
    /// Quién tenía el foco antes de abrir el menú de inicio.
    before_start: HWND,
    /// Pantalla con algo a pantalla completa en la que se han llamado las islas con la tecla
    /// Windows. Se van al volver a ello o al dejar de usarlas.
    summoned: Option<HMONITOR>,
    announce_tray: bool,
    drag: Option<Drag>,
    /// Clic de bandeja que se entrega al soltar, cuando ya se sabe que no es un arrastre.
    tray_click: Click,
    media: Option<Media>,
    player: Option<Player>,
    player_shown: bool,
    /// Icono de lo que suena, si no está en la barra: de qué aplicación y cuál.
    player_icon: Option<(String, Option<Icon>)>,
    /// Lado de la carátula en la barra y en la tarjeta, en píxeles.
    art_sizes: (i32, i32),
    /// Barra con el ratón sobre el botón de reproducir.
    over_play: Option<HWND>,
    /// Zona pulsada de la tarjeta del reproductor.
    card_pressed: Option<usize>,
    measuring: bool,
    screen_on: bool,
    /// Escucha los movimientos de la ventana en primer plano.
    move_hook: HWINEVENTHOOK,
    hooked: u32,
    /// Correcciones recientes del área de trabajo, para no pelearse con otro programa.
    area_fixes: (Instant, u32),
    /// Win+E está registrado a nuestro nombre.
    explorer_key: bool,
    explorer_tries: usize,
    light: bool,
    theme: f32,
    accent: crate::comun::paint::Color,
    /// Transparencia y alto contraste de Windows.
    system: System,
    /// Cuenta los cambios de colores, para saber qué franjas hay que repintar.
    restyled: u32,
    centered: bool,
    animate: bool,
    active: HWND,
    time: HSTRING,
    date: HSTRING,
    battery: HSTRING,
    peeking: bool,
    tray_hook: HWINEVENTHOOK,
    /// Barra original, para reconocer cuándo el Explorador se ha reiniciado de verdad.
    original: Option<HWND>,
    quit: bool,
}

pub fn run() -> Result<()> {
    unsafe {
        use_modern_controls();
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let cursor = LoadCursorW(None, IDC_ARROW)?;
        for (name, proc) in [
            (CONTROLLER_CLASS, controller_proc as unsafe extern "system" fn(_, _, _, _) -> _),
            (BAR_CLASS, bar_proc),
            (CARD_CLASS, bar_proc),
            (START_CLASS, start_proc),
        ] {
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc),
                hInstance: instance,
                hCursor: cursor,
                lpszClassName: name,
                ..Default::default()
            });
        }
        // Invisible, pero de nivel superior: los avisos generales no llegan a las
        // ventanas de solo mensajes.
        let controller = CreateWindowExW(
            WS_EX_TOOLWINDOW, CONTROLLER_CLASS, w!("BetterTask"), WS_POPUP,
            0, 0, 0, 0, None, None, Some(instance), None,
        )?;
        CONTROLLER.set(controller);
        SHELL_MSG.set(RegisterWindowMessageW(w!("SHELLHOOK")));
        RESTART_MSG.set(RegisterWindowMessageW(w!("TaskbarCreated")));

        let mut state = State::new()?;
        state.rebuild()?;

        let _ = RegisterShellHookWindow(controller);
        let _ = RegisterPowerSettingNotification(
            controller.into(),
            &windows::Win32::System::SystemServices::GUID_BATTERY_PERCENTAGE_REMAINING,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        );
        let _ = RegisterPowerSettingNotification(
            controller.into(),
            &GUID_CONSOLE_DISPLAY_STATE,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        );
        // Avisos poco frecuentes: soltar una ventana arrastrada y minimizar
        let hooks = [(EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND), (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND)]
            .map(|(from, to)| {
                SetWinEventHook(from, to, None, Some(on_moved), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS)
            });
        let cloak_hook = SetWinEventHook(
            EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED, None, Some(on_cloak),
            0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        state.take_over();
        NETWORK_TARGET.store(controller.0 as isize, Ordering::Relaxed);
        state.apply_services();
        state.hear();
        state.update_key();
        state.ask_notices();
        // La primera vez: así el menú ya se abre lleno
        if state.config.start && !catalog::exists() {
            state.later(T_CATALOG, 6000);
        }
        let result = state.main_loop();

        winkey::listen(controller, START_KEY, false);
        net::unwatch(state.net_watch);
        tray::stop();
        let _ = UnhookWinEvent(cloak_hook);
        for hook in hooks.into_iter().chain([state.move_hook]) {
            let _ = UnhookWinEvent(hook);
        }
        let _ = UnhookWinEvent(state.tray_hook);
        let _ = DeregisterShellHookWindow(controller);
        for hwnd in state.bars.iter().map(|b| b.hwnd).chain(state.edges.iter().map(|e| e.hwnd)) {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        state.card.drop_now();
        state.start.drop_now(&state.gfx);
        taskbar::restore();
        result
    }
}

impl State {
    fn new() -> Result<Self> {
        let config = Config::load();
        let light = config.theme.is_light();
        let quick = Quick::new(&config.tiles);
        let mut state = Self {
            gfx: Gfx::new()?,
            bars: Vec::new(),
            edges: Vec::new(),
            every: Vec::new(),
            places: places::load(),
            grab: None,
            topped: HashSet::new(),
            model: Model::new(),
            icons: HashMap::new(),
            icons_asked: HashSet::new(),
            icon_news: channel(),
            icon_size: (0, 0),
            config,
            link_news: channel(),
            pinned_stamp: winlist::pinned_stamp(),
            choosing: false,
            calendar: Calendar::new(),
            turned: 0,
            quick,
            notices: 0,
            quick_from: QUICK,
            sound: None,
            ear: None,
            speaker: sound::glyph(None),
            card_at: (0.0, 0.0),
            card: Card::new()?,
            perf: Perf::new(),
            net: Net::new(),
            net_watch: HANDLE::default(),
            last_click: (0, Instant::now()),
            before_tray: HWND::default(),
            start: Start::new()?,
            catalog_news: channel(),
            before_start: HWND::default(),
            summoned: None,
            announce_tray: false,
            drag: None,
            tray_click: Click::LeftDown,
            media: None,
            player: None,
            player_shown: false,
            player_icon: None,
            art_sizes: (0, 0),
            over_play: None,
            card_pressed: None,
            measuring: false,
            screen_on: true,
            move_hook: HWINEVENTHOOK::default(),
            hooked: 0,
            area_fixes: (Instant::now(), 0),
            explorer_key: false,
            explorer_tries: 0,
            light,
            theme: if light { 1.0 } else { 0.0 },
            accent: accent(),
            system: System::read(),
            restyled: 0,
            centered: centered(),
            animate: animations_enabled(),
            active: HWND::default(),
            time: HSTRING::new(),
            date: HSTRING::new(),
            battery: battery_text(),
            peeking: false,
            tray_hook: HWINEVENTHOOK::default(),
            original: None,
            quit: false,
        };
        style_menus(light);
        let (apps, icons) = order::load();
        state.model.order = apps;
        tray::set_order(icons);
        state.sound = state.config.sound;
        state.model.own_files = state.config.files;
        state.model.rescan();
        state.active = front::current();
        state.update_clock();
        Ok(state)
    }

    fn main_loop(&mut self) -> Result<()> {
        let mut msg = MSG::default();
        let mut last: Option<Instant> = None;
        let mut trace = Trace::default();
        loop {
            trace.wake(last.is_some());
            unsafe {
                if last.is_some() {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                } else {
                    if GetMessageW(&mut msg, None, 0, 0).0 <= 0 {
                        return Ok(());
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            while let Some(ev) = next_event() {
                trace.event(ev);
                self.handle(ev)?;
                if self.quit {
                    return Ok(());
                }
            }

            self.update_perf_timer();

            let now = Instant::now();
            let dt = last.map_or(1.0 / 120.0, |t| (now - t).as_secs_f32()).min(0.05);
            let moving = self.step(dt);
            self.paint()?;
            trace.frame(moving);
            if moving {
                last = Some(now);
                wait_frame(now);
            } else {
                last = None;
                self.gfx.rest();
            }
        }
    }

    /// Avanza las animaciones. Devuelve si queda algo en movimiento.
    fn step(&mut self, dt: f32) -> bool {
        let goal = if self.light { 1.0 } else { 0.0 };
        if self.theme != goal {
            self.card.dirty = self.card.kind.is_some();
            self.start.recolor();
        }
        if !self.animate {
            if self.theme != goal {
                self.theme = goal;
                self.bars.iter_mut().for_each(Bar::mark_all);
            }
        } else if crate::barra::anim::approach(&mut self.theme, goal, dt, 0.080, 0.01) {
            self.bars.iter_mut().for_each(Bar::mark_all);
        }
        let animate = self.animate;
        let following = self.follow(dt);
        for bar in &mut self.bars {
            bar.step(dt, animate && bar.visible);
        }
        if self.calendar.step(dt, animate) {
            self.card.dirty |= self.card.kind == Some(Kind::Calendar);
        }
        let sliding = self.card.kind == Some(Kind::Quick) && self.quick.step(dt, animate);
        self.card.dirty |= sliding;
        let card = self.card.step(dt, animate) || self.calendar.turning() || sliding;
        if self.quick.is_open() && self.card.kind != Some(Kind::Quick) {
            self.quick.end();
            if !self.card.shows(Kind::Calendar) && !self.start.is_open() {
                self.gfx.keep_text(0);
            }
        }
        let start = self.start.step(&self.gfx, dt, animate);
        following || self.theme != goal || card || start || self.bars.iter().any(Bar::moving)
    }

    fn paint(&mut self) -> Result<()> {
        if !self.card.dirty {
            self.card.present(false);
        }
        let palette = self.palette(self.theme);
        let look = look(&self.config);
        let mut lost = false;
        for bar in &mut self.bars {
            let Some(view) = bar.view() else {
                if bar.shown.take().is_some() {
                    hide_tip(bar.tooltip, bar.hwnd);
                    unsafe {
                        let _ = ShowWindow(bar.hwnd, SW_HIDE);
                    }
                }
                continue;
            };
            let (size, old) = (bar.size(), bar.shown.replace(view));
            // Solo ha cambiado de sitio, o ni eso: el dibujo que ya tiene la ventana vale
            let same = old.is_some_and(|o| View { at: view.at, ..o } == view);
            let whole = (0, size.0);
            let columns = bar.dirty.take().map(|(l, r)| {
                ((l.floor() as i32).clamp(0, size.0), (r.ceil().min(size.0 as f32) as i32).clamp(0, size.0))
            });
            let columns = columns.filter(|(l, r)| r > l);
            if same && columns.is_none() {
                if old != Some(view) {
                    let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOREDRAW;
                    unsafe {
                        let _ = SetWindowPos(bar.hwnd, None, view.at.x, view.at.y, 0, 0, flags);
                    }
                }
                continue;
            }
            // Al recortarse por un borde basta con volver a enseñar lo ya pintado
            let paint = if same || self.gfx.holds(bar.hwnd) { columns } else { Some(whole) };
            if let Some(columns) = paint {
                let scene = Scene {
                    player: self.player.as_ref(),
                    over_play: self.over_play == Some(bar.hwnd),
                    corner: look.corner,
                    net: &self.net,
                    speed: self.config.network && self.config.speed,
                    perf: self.measuring.then_some(self.perf.now),
                    floating: bar.floating(),
                    zoom: bar.zoom,
                    icon: look.icon,
                    panel: [bar.shade, bar.shade, bar.shade + bar.w.round(), bar.shade + bar.tall],
                    whole: bar.group == Group::Whole,
                    flipped: bar.flipped,
                    stuck: bar.stuck.then_some(bar.side),
                    items: &bar.items,
                    palette: &palette,
                    fonts: &bar.fonts,
                    time: &self.time,
                    date: &self.date,
                    battery: &self.battery,
                    notices: if self.config.quick { self.notices } else { 0 },
                    speaker: self.speaker,
                    scale: bar.scale,
                };
                lost |= self.gfx.draw(bar.hwnd, size, columns, &scene).is_err();
            }
            let changed = paint.filter(|c| same && *c != whole).map(|(l, r)| {
                ((l - view.from.x).clamp(0, view.size.0), (r - view.from.x).clamp(0, view.size.0))
            });
            lost |= self.gfx.show(bar.hwnd, &view, changed).is_err();
            if old.is_none() {
                show_on_top(bar.hwnd);
            }
        }
        lost |= self.paint_edges(&palette).is_err();
        self.start.paint(&self.gfx, &palette);
        if std::mem::take(&mut self.card.dirty) {
            let size = self.card.size();
            if let Some(bar) = self.bars.iter().find(|b| b.hwnd == self.card.bar) {
                // Las aplicaciones eligen el color de su icono según el tema de Windows, no el de
                // la barra: con el fondo contrario, los iconos blancos o negros no se verían.
                let palette = if self.card.kind == Some(Kind::Tray) && self.config.theme != ThemeMode::Auto {
                    let theme = if ThemeMode::Auto.is_light() { 1.0 } else { 0.0 };
                    self.palette(theme)
                } else {
                    palette
                };
                card::style_border(self.card.hwnd, &palette);
                lost |= self.gfx.draw_card(&self.card, size, &palette, &bar.fonts, &self.perf.history, self.player.as_ref(), &self.calendar, &self.quick).is_err();
            }
            self.card.present(true);
        }
        if lost {
            // Por ejemplo, tras bloquear la sesión: se reintenta con calma.
            self.later(T_REBUILD, 1000);
        }
        Ok(())
    }

    fn palette(&self, theme: f32) -> Palette {
        Palette::new(theme, self.accent, self.config.floating, &self.config.look, &self.system)
    }

    /// Han cambiado los colores: se repinta todo lo que esté a la vista, sin rehacer nada.
    fn restyle(&mut self) {
        self.bars.iter_mut().for_each(Bar::mark_all);
        self.card.dirty |= self.card.kind.is_some();
        self.start.recolor();
        self.restyled = self.restyled.wrapping_add(1);
    }

    fn later(&self, timer: usize, ms: u32) {
        unsafe {
            SetTimer(Some(CONTROLLER.get()), timer, ms, None);
        }
    }

    fn cancel(&self, timer: usize) {
        unsafe {
            let _ = KillTimer(Some(CONTROLLER.get()), timer);
        }
    }

    // ---------------------------------------------------------------- barras

    /// Crea las barras de cada monitor, desde cero.
    fn rebuild(&mut self) -> Result<()> {
        self.end_drag(false)?;
        self.end_grab(false);
        self.card.drop_now();
        self.start.drop_now(&self.gfx);
        for bar in self.bars.drain(..) {
            unsafe {
                let _ = DestroyWindow(bar.tooltip);
                let _ = DestroyWindow(bar.hwnd);
            }
        }
        for edge in self.edges.drain(..) {
            unsafe {
                let _ = DestroyWindow(edge.hwnd);
            }
        }
        self.icons.clear();
        self.icons_asked.clear();
        self.player_icon = None;
        self.gfx.rest();

        let every = monitors();
        let chosen = chosen(&every, &self.config.screen);
        self.every = every.iter().map(|s| (s.monitor, s.scale)).collect();
        let scale = chosen.iter().map(|i| every[*i].scale).fold(1.0, f32::max);
        let floating = self.config.floating;
        let look = look(&self.config);
        let grown = if floating { look.icon } else { 28.0 } * ZOOM;
        self.icon_size = ((look.icon * scale).round() as i32, (grown * scale).ceil() as i32);
        self.art_sizes = ((ART * scale).round() as i32, (card::COVER_SIZE * scale).round() as i32);
        if self.media.as_ref().is_some_and(|m| m.sizes != self.art_sizes) {
            self.start_media();
        }
        // Los dibujos pertenecen al lienzo anterior
        if let Some(song) = self.player.take().map(|p| p.song) {
            self.player = Some(self.make_player(song, None));
            self.ask_player_icon();
        }

        let groups: &[Group] =
            if floating && self.config.islands { &[Group::Left, Group::Apps, Group::Status] } else { &[Group::Whole] };
        for i in chosen {
            let Screen { monitor, area, scale, .. } = every[i];
            let key: Rc<str> = every[i].key.as_str().into();
            let neighbors: Rc<[RECT]> = every.iter().filter(|m| m.monitor != monitor).map(|m| m.area).collect();
            let fonts = Rc::new(self.gfx.fonts(scale)?);
            for group in groups {
                let hwnd = layer(w!("Barra de tareas"), &area)?;
                if matches!(group, Group::Apps | Group::Whole) {
                    unsafe { DragAcceptFiles(hwnd, true) };
                }
                self.bars.push(Bar {
                    hwnd,
                    tooltip: create_tooltip(hwnd, self.light, (360.0 * scale) as i32),
                    monitor,
                    key: key.clone(),
                    area,
                    neighbors: neighbors.clone(),
                    group: *group,
                    shade: if floating { (SHADOW * scale).round() } else { 0.0 },
                    tall: (look.height * scale).round(),
                    gap: (look.gap * scale).round(),
                    pad: (look.pad * scale).round(),
                    zoom: floating && self.animate,
                    frac: 0.0,
                    x: Tween::at(0.0),
                    y: Tween::at(0.0),
                    w: 0.0,
                    to_w: 0.0,
                    vis: 1.0,
                    empty: false,
                    side: Side::Bottom,
                    stuck: true,
                    flipped: false,
                    held: false,
                    covered: false,
                    revealed: None,
                    reached: false,
                    linger: None,
                    inside: false,
                    hide: Tween::at(0.0),
                    scale,
                    fonts: fonts.clone(),
                    items: Vec::new(),
                    hover: None,
                    pressed: None,
                    fullscreen: None,
                    visible: false,
                    dirty: None,
                    shown: None,
                });
            }
        }
        self.sync();
        for bar in &mut self.bars {
            bar.settle();
            bar.vis = bar.goal();
            bar.items.iter_mut().for_each(Item::snap);
        }
        self.watch_front();
        self.update_cover();
        for bar in &mut self.bars {
            bar.hide.snap();
        }
        self.find_fullscreen();
        self.update_fullscreen();
        self.later(T_AREA, 400);
        Ok(())
    }

    /// Lleva el modelo (aplicaciones y ventanas) a los elementos de cada barra.
    fn sync(&mut self) {
        self.ask_icons();
        let model = &self.model;
        self.icons.retain(|id, _| model.get(*id).is_some());
        let mut done: Vec<HMONITOR> = Vec::new();
        for i in 0..self.bars.len() {
            let monitor = self.bars[i].monitor;
            if !done.contains(&monitor) {
                done.push(monitor);
                self.arrange(monitor);
            }
        }

        let active = unsafe { GetAncestor(self.active, GA_ROOTOWNER) };
        for bar in &mut self.bars {
            let mut repaint = false;
            for item in &mut bar.items {
                let Some(app) = self.model.get(item.id) else { continue };
                item.icon = self.icons.get(&app.id).cloned().flatten();
                item.running = !app.windows.is_empty();
                item.active = app.windows.iter().any(|h| *h == self.active || *h == active);
                repaint |= item.attention != app.attention;
                item.attention = app.attention;
            }
            bar.set_flags();
            if repaint {
                bar.mark_all();
            }
        }
    }

    fn place_of(&self, bar: &Bar) -> Option<Place> {
        let same = |s: &&Saved| s.group == bar.group && *s.monitor == *bar.key;
        self.places.iter().find(same).map(|s| s.place).filter(|_| bar.floating())
    }

    /// Reparte los elementos entre las barras de un monitor y decide dónde va cada una.
    fn arrange(&mut self, monitor: HMONITOR) {
        let look = look(&self.config);
        let quick = if self.battery.is_empty() { look.quick } else { look.battery };
        let Some(first) = self.bars.iter().find(|b| b.monitor == monitor) else { return };
        let (s, pad, shade, tall, margin, room) = (first.scale, first.pad, first.shade, first.tall, first.gap, first.room());
        let (floating, split) = (first.floating(), first.group != Group::Whole);
        // Sin islas, los botones de encendido y de sonido van con el reloj
        let power = self.config.power.map(|g| if split { g } else { Group::Status });
        let sound = self.sound.map(|g| if split { g } else { Group::Status });
        let docked = self.config.docked;
        let whole = |v: f32| (v * s).round();
        let on = |yes: bool, v: f32| if yes { whole(v) } else { 0.0 };
        let c = &self.config;
        let status = [
            (TRAY, on(c.tray, look.tray)),
            (NET, on(c.network, if c.speed { look.speed } else { look.net })),
            (SOUND, on(sound == Some(Group::Status), look.quick)),
            (QUICK, whole(quick)),
            (CLOCK, whole(look.clock)),
            (POWER, on(power == Some(Group::Status), look.quick)),
        ];
        let extra = [(SOUND, on(sound == Some(Group::Left), look.quick)), (POWER, on(power == Some(Group::Left), look.quick))];
        let fixed = extra[0].1 + extra[1].1;
        let status_w: f32 = status.iter().map(|i| i.1).sum();
        let player = (on(self.player_shown, look.player), on(self.player_shown, PLAYER_MIN));
        let perf = (on(c.monitor, look.perf), on(c.monitor, PERF_MIN));
        let last = [(SOUND, sound), (POWER, power)].into_iter().filter(|i| i.1 == Some(Group::Apps)).map(|i| i.0);
        let apps: Vec<u32> = std::iter::once(START).chain(self.model.apps.iter().map(|a| a.id)).chain(last).collect();
        let (count, slot) = (apps.len(), look.slot * s);
        let top = room.1 - margin - tall;
        let place_of = |group: Group| self.bars.iter().find(|b| b.monitor == monitor && b.group == group).and_then(|b| self.place_of(b));
        // Donde se dejó o, si solo pueden ir en los bordes, en el más cercano. No se cambia lo
        // guardado: al volver a dejarlas libres, regresan
        let gap = whole(ISLAND_GAP);
        let settle = |place: &Place, width: f32, taken: &[Rect]| {
            let r = place.rect((width, tall), room, s);
            if docked { places::docked(&r, taken, margin, gap, room) } else { r }
        };
        let grows = |place: &Place, r: &Rect| if docked { Place::of(r, room, s).x.0 } else { place.x.0 };

        // Qué lleva cada barra, dónde empieza cada cosa dentro de ella, y su sitio
        let mut result: Vec<(Group, Vec<(u32, f32, f32)>, Rect, f32)> = Vec::new();
        let row = |from: f32, list: &mut dyn Iterator<Item = (u32, f32)>| {
            let mut x = from;
            let mut out = Vec::new();
            for (id, width) in list.filter(|i| i.1 > 0.0) {
                out.push((id, x.round(), width));
                x += width;
            }
            out
        };
        let start = shade + pad;
        if !split {
            let line = whole(look.line);
            let sides = if floating { pad * 2.0 + line + look.gap * 2.0 * s } else { (MARGIN * 2.0 + 4.0) * s };
            // El reproductor se queda con lo que sobra: cede sitio antes que los iconos
            let spare = room.0 - sides - perf.0 - status_w - slot * count as f32;
            let player_w = if self.player_shown && spare >= PLAYER_MIN * s { spare.min(look.player * s).floor() } else { 0.0 };
            let place_all = |perf_w: f32| {
                let rest = player_w + perf_w + status_w;
                if floating {
                    let (left, slot) = dock(room.0, pad * 2.0 + line + rest, count, slot, look.gap * s);
                    let x = left + pad;
                    (x, slot, (x + slot * count as f32 + line).round())
                } else {
                    let (x, slot) = slots(room.0, rest, count, slot, MARGIN * s, self.centered);
                    (x, slot, room.0 - rest - (4.0 * s).round())
                }
            };
            let mut perf_w = perf.0;
            let (mut x, mut slot, mut rest) = place_all(perf_w);
            // Con muchas aplicaciones, mejor iconos legibles que medidores
            if perf_w > 0.0 && slot < 32.0 * s {
                perf_w = 0.0;
                (x, slot, rest) = place_all(perf_w);
            }
            let end = rest + player_w + perf_w + status_w;
            let r = if floating {
                Rect { left: x - pad, top, right: end + pad, bottom: top + tall }
            } else {
                Rect { left: 0.0, top, right: room.0, bottom: room.1 }
            };
            let from = shade - r.left;
            let mut items = row(x + from, &mut apps.iter().map(|id| (*id, slot)));
            items.extend(row(rest + from, &mut [(MEDIA, player_w), (PERF, perf_w)].into_iter().chain(status)));
            let (r, frac) = match place_of(Group::Whole) {
                Some(place) => {
                    let r = settle(&place, r.right - r.left, &[]);
                    (r, grows(&place, &r))
                }
                None => (r, if floating { 0.5 } else { 0.0 }),
            };
            result.push((Group::Whole, items, r, frac));
        } else {
            let places = [Group::Left, Group::Apps, Group::Status].map(place_of);
            let none = (0.0, 0.0);
            // Las que siguen en su sitio se reparten el borde de abajo
            let spot = spread(&Content {
                width: room.0,
                margin,
                gap,
                pad,
                player: if places[0].is_none() { player } else { none },
                perf: if places[0].is_none() { perf } else { none },
                fixed: if places[0].is_none() { fixed } else { 0.0 },
                right: if places[2].is_none() { status_w } else { 0.0 },
                count: if places[1].is_none() { count } else { 0 },
                slot,
            });
            let mut taken: Vec<Rect> = Vec::new();
            let mut wide = [0.0f32; 3];
            let mut spots: [Option<(Rect, f32)>; 3] = [None; 3];
            let at = |left: f32, width: f32| Rect { left, top, right: left + width, bottom: top + tall };
            if places[0].is_none() && spot.player + spot.perf + fixed > 0.0 {
                wide[0] = spot.player + spot.perf + fixed;
                spots[0] = Some((at(margin, wide[0] + pad * 2.0), 0.0));
            }
            if places[1].is_none() {
                wide[1] = spot.slot * count as f32;
                spots[1] = Some((at((spot.apps - pad).round(), wide[1] + pad * 2.0), 0.5));
            }
            if places[2].is_none() {
                wide[2] = status_w;
                spots[2] = Some((at(room.0 - margin - pad * 2.0 - status_w, status_w + pad * 2.0), 1.0));
            }
            taken.extend(spots.iter().flatten().map(|s| s.0));
            // Las que se han movido, donde se dejaron o lo más cerca posible
            let most = room.0 - (margin + pad) * 2.0;
            let sizes = [
                (player.0 + perf.0 + fixed, player.1 + perf.1 + fixed),
                ((slot * count as f32).min(most), 0.0),
                (status_w, status_w),
            ];
            for (i, place) in places.iter().enumerate() {
                let (Some(place), (full, least)) = (place, sizes[i]) else { continue };
                if full <= 0.0 {
                    continue;
                }
                let least = if i == 0 { least } else { full };
                let mut width = full;
                // La del reproductor encoge antes de apartarse
                let found = loop {
                    let r = settle(place, width + pad * 2.0, &[]);
                    if !taken.iter().any(|t| places::touch(&r, t, gap)) {
                        break r;
                    }
                    if width <= least {
                        width = full;
                        let r = settle(place, width + pad * 2.0, &taken);
                        break if docked { r } else { places::free(&r, &taken, gap, room) };
                    }
                    width = (width - whole(8.0)).max(least);
                };
                wide[i] = width;
                taken.push(found);
                spots[i] = Some((found, grows(place, &found)));
            }
            let (player_w, perf_w) = if places[0].is_none() { (spot.player, spot.perf) } else { share(wide[0] - fixed, player, perf) };
            let slot = wide[1] / count as f32;
            let rows = [
                (Group::Left, row(start, &mut [(MEDIA, player_w), (PERF, perf_w)].into_iter().chain(extra))),
                (Group::Apps, row(start, &mut apps.iter().map(|id| (*id, slot)))),
                (Group::Status, row(start, &mut status.into_iter())),
            ];
            for ((group, items), spot) in rows.into_iter().zip(spots) {
                if let Some((r, frac)) = spot {
                    result.push((group, items, r, frac));
                }
            }
        }

        for bar in self.bars.iter_mut().filter(|b| b.monitor == monitor) {
            bar.items.iter_mut().for_each(|i| i.shown = false);
            match result.iter().find(|r| r.0 == bar.group) {
                Some((_, items, r, frac)) => {
                    items.iter().for_each(|(id, x, width)| bar.place(*id, *x, *width));
                    bar.aim(r, *frac);
                }
                // Sin nada que enseñar
                None => bar.empty = true,
            }
        }
    }

    /// Pide los iconos que falten. Los primeros se esperan, para que la barra no salga vacía;
    /// los de una aplicación que se abre después llegan enseguida con `WM_ICONS`.
    fn ask_icons(&mut self) {
        let list: Vec<_> = self
            .model
            .apps
            .iter()
            .filter(|a| !self.icons.contains_key(&a.id) && !self.icons_asked.contains(&a.id))
            .map(|a| {
                let link = a.pinned.as_ref().filter(|p| a.own && pins::is_file_link(p));
                let link = link.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                icons::Request { id: a.id, aumid: a.key.aumid.clone(), exe: a.key.exe.clone(), link }
            })
            .collect();
        if list.is_empty() {
            return;
        }
        let first = self.icons.is_empty() && self.icons_asked.is_empty();
        self.icons_asked.extend(list.iter().map(|r| r.id));
        self.fetch_icons(list);
        if first {
            if let Ok(batch) = self.icon_news.1.recv_timeout(Duration::from_secs(2)) {
                self.take_icons(batch);
            }
        }
    }

    /// Los lee el ayudante, sin esperar: avisa con `WM_ICONS`.
    fn fetch_icons(&self, list: Vec<icons::Request>) {
        let (tx, sizes) = (self.icon_news.0.clone(), self.icon_size);
        let hwnd = CONTROLLER.get().0 as isize;
        std::thread::spawn(move || {
            let found = icons::fetch(&list, sizes);
            let _ = tx.send(IconBatch { sizes, list, found });
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_ICONS, WPARAM(0), LPARAM(0));
            }
        });
    }

    fn take_icons(&mut self, batch: IconBatch) {
        // De antes de cambiar de tamaño: los buenos ya están pedidos
        if batch.sizes != self.icon_size {
            return;
        }
        let IconBatch { sizes, list, found } = batch;
        // Sin ayudante se leen aquí mismo: gasta más, pero la barra nunca se queda sin iconos
        let found = found.unwrap_or_else(|| list.iter().map(|r| icons::find(&r.aumid, &r.exe, &r.link, sizes)).collect());
        for (request, found) in list.iter().zip(found) {
            if request.id == PLAYER_ICON {
                let load = |(pixels, w, h): icons::Image| self.gfx.upload(pixels, w, h);
                let icon = found.and_then(|f| Some(Icon { small: load(f.small)?, big: load(f.big)? }));
                self.player_icon = Some((request.aumid.clone(), icon));
                continue;
            }
            self.icons_asked.remove(&request.id);
            if let Some(app) = self.model.get(request.id) {
                let icon = self.make_icon(app, found);
                self.icons.insert(request.id, icon);
            }
        }
        // El reproductor puede estar esperando el icono de su aplicación
        if let Some(player) = self.player.take_if(|p| p.badge.is_none()) {
            self.player = Some(self.make_player(player.song, None));
        }
    }

    fn make_icon(&self, app: &winlist::App, found: Option<icons::Found>) -> Option<Icon> {
        let ready = |f: icons::Found| {
            let load = |(pixels, w, h): icons::Image| self.gfx.upload(pixels, w, h);
            Some(Icon { small: load(f.small)?, big: load(f.big)? })
        };
        if found.as_ref().is_some_and(|f| f.origin == Origin::App) {
            return found.and_then(ready);
        }
        // Los .exe suelen traer el icono a más resolución que la ventana. Preguntar a la
        // ventana puede tardar: solo si hace falta
        if app.key.is_runtime() || found.is_none() {
            if let Some(icon) = app.windows.first().and_then(|w| winlist::own_icon(*w)) {
                let load = |size| self.gfx.window_icon(icon, size);
                if let (Some(small), Some(big)) = (load(self.icon_size.0), load(self.icon_size.1)) {
                    return Some(Icon { small, big });
                }
            }
        }
        found.and_then(ready)
    }
    // ------------------------------------------------------------ barra original

    /// Oculta la barra original y vigila que el Explorador no la vuelva a mostrar.
    fn take_over(&mut self) {
        unsafe {
            if !self.tray_hook.is_invalid() {
                let _ = UnhookWinEvent(self.tray_hook);
                self.tray_hook = HWINEVENTHOOK::default();
            }
            self.original = taskbar::primary();
            if let Some(tray) = self.original {
                let mut pid = 0;
                let thread = GetWindowThreadProcessId(tray, Some(&mut pid));
                self.tray_hook = SetWinEventHook(
                    EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, None, Some(on_tray_shown),
                    pid, thread, WINEVENT_OUTOFCONTEXT,
                );
            }
        }
        if !self.peeking {
            taskbar::hide_all();
        }
    }

    fn set_peek(&mut self, on: bool) {
        self.peeking = on;
        if on {
            taskbar::restore();
            self.later(T_PEEK, PEEK_MS);
        } else {
            taskbar::hide_all();
            self.later(T_AREA, 400);
        }
        self.update_cover();
        self.update_fullscreen();
    }

    /// Lo que ya estaba a pantalla completa al crear las barras. Puede no ser la ventana en
    /// uso: por ejemplo, un vídeo en la otra pantalla.
    fn find_fullscreen(&mut self) {
        let mut seen: Vec<HMONITOR> = Vec::new();
        for hwnd in winlist::open_windows().into_iter().filter(|h| !unsafe { IsIconic(*h) }.as_bool()) {
            // Vienen de delante a atrás: en cada pantalla solo cuenta la primera
            let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            if seen.contains(&monitor) {
                continue;
            }
            seen.push(monitor);
            if winlist::fullscreen_monitor(hwnd) == Some(monitor) {
                self.bars.iter_mut().filter(|b| b.monitor == monitor).for_each(|b| b.fullscreen = Some(hwnd));
            }
        }
    }

    /// Aparta la barra de los monitores con una aplicación a pantalla completa.
    fn update_fullscreen(&mut self) {
        let front = front::current();
        let covered = winlist::fullscreen_monitor(front);
        let front_monitor = unsafe { MonitorFromWindow(front, MONITOR_DEFAULTTONULL) };
        // Con algo nuestro delante, lo que hay detrás sigue a pantalla completa
        let menu = [self.start.hwnd, self.card.hwnd, CONTROLLER.get()].contains(&front);
        for bar in &mut self.bars {
            if covered == Some(bar.monitor) {
                bar.fullscreen = Some(front);
            } else if front_monitor == bar.monitor && !menu
                || bar.fullscreen.is_some_and(|h| winlist::fullscreen_monitor(h) != Some(bar.monitor))
            {
                bar.fullscreen = None;
            }
        }
        // Lo que se había llamado ya está a la vista como siempre
        if self.summoned.is_some_and(|m| !self.bars.iter().any(|b| b.monitor == m && b.fullscreen.is_some())) {
            self.summoned = None;
            self.later(T_HIDE, HIDE_AGAIN_MS);
        }
        for bar in &mut self.bars {
            let visible = shows(bar.fullscreen.is_some(), self.summoned == Some(bar.monitor), self.peeking);
            if visible != bar.visible {
                bar.visible = visible;
                bar.hide.snap();
                if !visible {
                    // Oculta ya no recibe el aviso de que el ratón se ha ido
                    (bar.revealed, bar.inside, bar.hover, bar.pressed) = (None, false, None, None);
                    bar.set_flags();
                }
                bar.mark_all();
            }
        }
        if self.bars.iter().any(|b| b.held && !b.visible) {
            self.end_grab(false);
        }
        self.update_key();
    }

    /// Saca las islas de una pantalla por encima de lo que la ocupa entera.
    fn summon(&mut self, monitor: HMONITOR) {
        self.summoned = Some(monitor);
        for bar in self.bars.iter_mut().filter(|b| b.monitor == monitor) {
            (bar.revealed, bar.reached) = (Some(Instant::now()), true);
        }
        self.apply_hide();
        self.update_fullscreen();
    }

    /// Se van las islas llamadas con `summon`.
    fn dismiss(&mut self) {
        if self.summoned.take().is_some() {
            self.update_fullscreen();
        }
    }

    /// La ventana en uso que no es nuestra: a la que hay que volver.
    fn outside(&self) -> HWND {
        match front::current() {
            h if h == self.start.hwnd => self.before_start,
            h if h == self.card.hwnd => self.before_tray,
            h => h,
        }
    }

    /// Con algo a pantalla completa, por ejemplo un juego, la tecla Windows puede ser la de siempre.
    fn update_key(&self) {
        // Lo que ocupa la pantalla en uso cuenta aunque en ella no haya barra
        let clear = || {
            let front = front::current();
            self.bars.iter().all(|b| b.fullscreen.is_none()) && winlist::fullscreen_monitor(front).is_none()
        };
        let on = self.config.start && !self.peeking && (self.config.games || clear());
        winkey::listen(CONTROLLER.get(), START_KEY, on);
    }

    // --------------------------------------------------------- menú de inicio

    /// Abre o cierra el menú. Sin `hwnd` se ha pedido con la tecla: sale donde está el ratón.
    fn toggle_start(&mut self, hwnd: Option<HWND>) -> Result<()> {
        // Con el botón de otra pantalla no se cierra: se pasa a ella
        let moves = self.start.is_open() && hwnd.is_some_and(|h| h != self.start.bar);
        if self.start.is_open() && !moves {
            self.close_start(true);
            return Ok(());
        }
        // En un juego no hay islas a la vista: salen con el menú
        let central = |b: &&Bar| (b.visible || b.fullscreen.is_some()) && !b.empty && matches!(b.group, Group::Apps | Group::Whole);
        let here = unsafe { MonitorFromPoint(mouse(), MONITOR_DEFAULTTONEAREST) };
        let bars = || self.bars.iter().filter(central);
        let bar = bars().find(|b| hwnd.map_or(b.monitor == here, |h| b.hwnd == h)).or_else(|| bars().next());
        let Some(bar) = bar else {
            // La tecla nunca se queda sin hacer nada
            if hwnd.is_none() {
                tap(&[VK_LWIN]);
            }
            return Ok(());
        };
        let (hwnd, zone, scale, below, area) = (bar.hwnd, bar.zone(), bar.scale, bar.flipped, bar.area);
        let hidden = (!bar.visible).then_some(bar.monitor);
        // En la clásica alineada a la izquierda, sobre el botón
        let button = bar.items.iter().find(|i| i.id == START && !bar.floating() && !self.centered);
        let center = button.map_or((zone.left + zone.right) as f32 / 2.0, |i| zone.left as f32 + i.to_x);
        self.close_card();
        self.before_start = self.outside();
        if let Some(monitor) = hidden {
            self.summon(monitor);
        }
        self.start.open(&self.gfx, hwnd, scale, center, &zone, below, &area, self.config.sections, self.config.power.is_none())?;
        self.start.take_focus = !cfg!(feature = "prueba");
        if moves {
            // La isla de la otra pantalla ya puede volver a esconderse
            self.later(T_HIDE, HIDE_AGAIN_MS);
        }
        // Si la isla estaba escondida, sale con él
        if let Some(bar) = self.bar(hwnd) {
            (bar.revealed, bar.reached) = (Some(Instant::now()), true);
        }
        self.apply_hide();
        self.read_catalog(scale);
        Ok(())
    }

    /// Pone al día la lista de aplicaciones con el ayudante, sin esperarlo.
    fn read_catalog(&self, scale: f32) {
        let (tx, sizes) = (self.catalog_news.0.clone(), Start::icon_sizes(scale));
        let hwnd = CONTROLLER.get().0 as isize;
        std::thread::spawn(move || {
            let _ = tx.send(catalog::refresh(sizes));
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_CATALOG, WPARAM(0), LPARAM(0));
            }
        });
    }

    fn close_start(&mut self, give_back: bool) {
        if !self.start.is_open() {
            return;
        }
        self.start.close();
        self.later(T_HIDE, HIDE_AGAIN_MS);
        unsafe {
            if give_back && front::current() == self.start.hwnd {
                let _ = SetForegroundWindow(self.before_start);
            }
        }
        if give_back {
            self.dismiss();
        }
    }

    /// Lo que pasa en el menú de inicio. Devuelve si el suceso ya está atendido.
    fn start_event(&mut self, ev: Ev) -> bool {
        let ours = self.start.hwnd;
        let act = match ev {
            Ev::Paint(h) if h == ours => {
                self.start.repaint();
                None
            }
            Ev::Move(h, at) if h == ours => {
                self.start.pointer(at);
                None
            }
            Ev::Leave(h) if h == ours => {
                self.start.unpoint();
                None
            }
            Ev::Down(h, button, at) if h == ours => {
                if button == Button::Left {
                    self.start.down(at);
                    capture(h);
                }
                None
            }
            Ev::Up(h, Button::Left, at) if h == ours => {
                let act = self.start.up(at);
                unsafe {
                    let _ = ReleaseCapture();
                }
                act
            }
            Ev::Up(h, Button::Right, at) if h == ours => self.start.right_up(at),
            Ev::Up(h, ..) if h == ours => None,
            Ev::Wheel(h, delta) if h == ours => {
                self.start.wheel(delta);
                None
            }
            Ev::Char(h, c) if h == ours => char::from_u32(c as u32).and_then(|c| self.start.char(c)),
            Ev::Key(h, key, ctrl, shift) if h == ours => self.start.key(VIRTUAL_KEY(key), ctrl, shift),
            Ev::CaptureLost(h) if h == ours => {
                self.start.cancel_drag();
                None
            }
            Ev::Escape(h) if h == ours => (!self.start.cancel_drag()).then_some(Act::Close),
            Ev::Inactive(h) if h == ours => {
                // Al pasar de una pantalla a otra lo pierde un instante
                if !self.start.take_focus {
                    self.close_start(false);
                }
                None
            }
            // Pulsar en otra parte de la barra lo cierra; en Inicio, lo cierra el propio clic
            Ev::Down(h, _, at) if self.start.is_open() => {
                let button = self.bars.iter().find(|b| b.hwnd == h).and_then(|b| b.hit(at)) == Some(START);
                if !button {
                    // Con las islas sobre un juego, devolverle el foco las quitaría a medio clic
                    self.close_start(self.summoned.is_none());
                }
                return false;
            }
            _ => return false,
        };
        if let Some(act) = act {
            self.do_start(act);
        }
        true
    }

    fn do_start(&mut self, act: Act) {
        // Se abre antes de cerrar el menú: así lo nuevo puede ponerse delante
        match act {
            Act::App(i) => {
                if let Some((_, id, _)) = self.start.app(i) {
                    let windows = HSTRING::from(format!(r"shell:AppsFolder\{id}"));
                    // Con el explorador que esté puesto, como desde la barra
                    // With whichever explorer is set, as from the bar
                    if self.config.files && winlist::starts_explorer(id) {
                        open_files(&[], windows);
                    } else {
                        shell_open(&windows);
                    }
                }
            }
            Act::File(path) => shell_open(&path.into()),
            Act::Find(text) => {
                // Con el explorador que esté puesto: el propio, o el de Windows
                let windows = HSTRING::from(format!("search-ms:query={}", percent(&text)));
                if self.config.files {
                    open_files(&["--buscar", &text], windows);
                } else {
                    shell_open(&windows);
                }
            }
            Act::User => shell_open(&"ms-settings:yourinfo".into()),
            Act::Settings => shell_open(&"ms-settings:".into()),
            Act::Power(power) => {
                self.close_start(true);
                note(&format!("energía {}", power.name()));
                power.run();
            }
            Act::Menu(what) => return self.start_menu(what),
            Act::Fold(open) => {
                self.config.sections = open;
                self.config.save();
                return;
            }
            Act::Close => self.close_start(true),
        }
        self.close_start(false);
    }

    /// Clic derecho en una aplicación del menú de inicio.
    fn start_menu(&mut self, what: What) {
        const OPEN: usize = 1;
        const ADMIN: usize = 2;
        const WHERE: usize = 3;
        const PIN: usize = 4;
        const BAR: usize = 5;
        let Some(app) = self.start.app_of(what) else { return };
        let Some((name, id, target)) = self.start.app(app).map(|(name, id, target)| (name.to_string(), id.to_string(), target.to_string()))
        else {
            return;
        };
        let pinned = self.start.pinned(app);
        let key = winlist::start_key(&id, &target);
        // Las de la Tienda: solo las de escritorio se abren como administrador
        let (admin, folder) = match target.is_empty() {
            true => catalog::package(&id),
            false => (true, std::path::Path::new(&target).parent().map(|p| p.to_string_lossy().into_owned())),
        };
        let on_bar = self.model.is_pinned(&key);
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let add = |id: usize, text: PCWSTR| drop(AppendMenuW(menu, MF_STRING, id, text));
            add(OPEN, w!("Abrir"));
            if admin {
                add(ADMIN, w!("Ejecutar como administrador"));
            }
            if folder.is_some() {
                add(WHERE, w!("Abrir ubicación del archivo"));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            if pinned {
                add(PIN, w!("Desanclar de Inicio"));
            } else if self.start.can_pin() {
                add(PIN, w!("Anclar en Inicio"));
            }
            add(BAR, if on_bar { w!("Quitar de la barra de tareas") } else { w!("Anclar a la barra de tareas") });
            let at = self.start.menu_point(what, mouse());
            let chosen = pick(menu, TPM_LEFTALIGN | TPM_TOPALIGN, at, self.start.hwnd);
            let _ = DestroyMenu(menu);
            chosen
        };
        match chosen {
            OPEN => return self.do_start(Act::App(app)),
            ADMIN => shell_run(w!("runas"), &HSTRING::from(format!(r"shell:AppsFolder\{id}")), &HSTRING::new()),
            WHERE => {
                let folder = folder.unwrap_or_default();
                // Con el explorador que esté puesto; el de Windows deja además el .exe señalado
                let windows = match target.is_empty() {
                    true => format!("\"{folder}\""),
                    false => format!("/select,\"{target}\""),
                };
                if self.config.files {
                    open_files(&[&folder], "explorer.exe".into());
                } else {
                    shell_run(w!("open"), &"explorer.exe".into(), &windows.into());
                }
            }
            PIN => return self.start.toggle_pin(app),
            BAR if on_bar => return self.unpin(&key),
            BAR => {
                let path = format!(r"shell:AppsFolder\{id}").into();
                return self.pin(vec![Link { path, name, key, args: String::new() }]);
            }
            _ => return,
        }
        self.close_start(false);
    }

    // ------------------------------------------------- aplicaciones de la barra

    /// Añade a la barra las que no estén.
    fn pin(&mut self, links: Vec<Link>) {
        let mut added = false;
        for link in links {
            added |= self.model.pin(link);
        }
        if added {
            self.pins_changed();
        }
    }

    fn unpin(&mut self, key: &winlist::AppKey) {
        self.model.unpin(key);
        self.pins_changed();
    }

    fn pins_changed(&mut self) {
        self.model.rescan();
        self.sync();
        self.update_cover();
    }

    /// Pregunta algo sobre accesos directos sin esperar: la respuesta llega con `WM_LINKS`.
    fn ask_links(&self, ask: impl FnOnce() -> LinkNews + Send + 'static) {
        let tx = self.link_news.0.clone();
        let hwnd = CONTROLLER.get().0 as isize;
        std::thread::spawn(move || {
            let _ = tx.send(ask());
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_LINKS, WPARAM(0), LPARAM(0));
            }
        });
    }

    /// Abre la ventana de Windows para elegir un programa o un acceso directo.
    fn choose_app(&mut self) {
        // La de prueba no enseña ventanas: lee de un archivo lo que se habría elegido
        if cfg!(feature = "prueba") {
            let text = crate::comun::util::beside_exe("archivo.txt").and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
            let files = text.lines().map(String::from).collect();
            return self.ask_links(move || LinkNews::Chosen(winlist::describe(files)));
        }
        if std::mem::replace(&mut self.choosing, true) {
            return;
        }
        unsafe {
            // La enseña el ayudante, que tiene que poder ponerse delante
            let _ = AllowSetForegroundWindow(ASFW_ANY);
        }
        self.ask_links(|| LinkNews::Chosen(winlist::choose_file()));
    }

    /// Si se ancla o se desancla algo en la barra de Windows, aquí también.
    fn watch_pinned(&mut self) {
        let stamp = winlist::pinned_stamp();
        if stamp != self.pinned_stamp {
            self.pinned_stamp = stamp;
            self.ask_links(|| LinkNews::Windows(winlist::windows_links()));
        }
    }

    fn take_links(&mut self) {
        while let Ok(news) = self.link_news.1.try_recv() {
            match news {
                LinkNews::Windows(Some(links)) => {
                    self.model.set_links(links);
                    self.pins_changed();
                }
                LinkNews::Chosen(links) => {
                    self.choosing = false;
                    self.pin(links.unwrap_or_default());
                }
                LinkNews::Dropped(links) => self.pin(links.unwrap_or_default()),
                LinkNews::Windows(None) => {}
            }
        }
    }

    // ------------------------------------------------------- ocultado y espacio

    /// Comprueba qué barras tienen una ventana encima y las esconde o las saca.
    fn update_cover(&mut self) {
        let rects = if self.config.autohide { winlist::window_rects() } else { Vec::new() };
        for bar in &mut self.bars {
            let zone = bar.zone();
            bar.covered = !bar.empty && rects.iter().any(|r| winlist::overlap(r, &zone));
        }
        self.apply_hide();
    }

    fn apply_hide(&mut self) {
        for bar in &mut self.bars {
            let hide = bar.covered && bar.revealed.is_none() && !bar.held;
            if hide == bar.tucked() {
                continue;
            }
            bar.hide.go(if hide { 1.0 } else { 0.0 }, HIDE_TIME);
            // Al irse deja pasar el ratón a la ventana que tiene debajo
            click_through(bar.hwnd, hide);
            if hide {
                bar.hover = None;
                bar.inside = false;
                bar.set_flags();
            }
        }
    }

    /// Junta las islas que van seguidas en el mismo borde: comparten línea y salen a la vez. Las
    /// demás van por su cuenta, estén en el borde que estén. Para cada una, la primera de las suyas.
    fn bands(&self) -> Vec<usize> {
        let mut lead: Vec<usize> = (0..self.bars.len()).collect();
        for i in 0..self.bars.len() {
            let one = &self.bars[i];
            let mates: Vec<usize> = (0..self.bars.len())
                .filter(|j| {
                    let b = &self.bars[*j];
                    b.monitor == one.monitor && b.side == one.side && !b.empty
                })
                .collect();
            // Cada grupo se mira una vez, desde su primera isla
            if mates.first() != Some(&i) {
                continue;
            }
            let flat = matches!(one.side, Side::Top | Side::Bottom);
            let spans: Vec<(f32, f32)> = mates
                .iter()
                .map(|j| self.bars[*j].target())
                .map(|r| if flat { (r.left, r.right) } else { (r.top, r.bottom) })
                .collect();
            for (j, first) in mates.iter().zip(places::chains(&spans, ISLAND_GAP * 2.0 * one.scale)) {
                lead[*j] = mates[first];
            }
        }
        lead
    }

    /// El ratón ha tocado una línea: salen las islas que esconde.
    fn reveal(&mut self, lead: HWND) {
        let bands = self.bands();
        let Some(first) = self.bars.iter().position(|b| b.hwnd == lead) else { return };
        for (bar, _) in self.bars.iter_mut().zip(bands).filter(|(b, band)| *band == first && b.tucked()) {
            (bar.revealed, bar.reached) = (Some(Instant::now()), false);
        }
        self.apply_hide();
        self.later(T_HIDE, HIDE_AGAIN_MS);
    }

    /// Vuelve a esconder las islas que el ratón ya ha dejado.
    fn hide_again(&mut self) {
        let open = self.card.is_open().then_some(self.card.bar);
        let mouse = mouse();
        let has = |r: &RECT| (r.left..r.right).contains(&mouse.x) && (r.top..r.bottom).contains(&mouse.y);
        // La isla con el camino hasta su borde
        let reach = |b: &Bar| {
            let mut r = b.zone();
            match b.side {
                Side::Left => r.left = b.area.left,
                Side::Top => r.top = b.area.top,
                Side::Right => r.right = b.area.right,
                Side::Bottom => r.bottom = b.area.bottom,
            }
            r
        };
        let menu = self.start.is_open().then_some(self.start.bar);
        let lingers = |b: &Bar| b.linger.is_some_and(|t| Instant::now() < t);
        let used = |b: &Bar| b.inside || lingers(b) || open == Some(b.hwnd) || menu == Some(b.hwnd);
        // Las llamadas sobre un juego se quedan todas mientras se use alguna
        let on = |b: &&Bar| self.summoned == Some(b.monitor);
        if self.summoned.is_some() && !self.bars.iter().filter(on).any(|b| used(b) || b.held || has(&reach(b))) {
            self.dismiss();
        }
        let summoned = self.summoned;
        // Todavía de camino desde la línea
        let coming = |b: &Bar| !b.reached && b.revealed.is_some_and(|t| t.elapsed() < TRAVEL) && {
            let (r, m) = (reach(b), (12.0 * b.scale) as i32);
            has(&RECT { left: r.left - m, top: r.top - m, right: r.right + m, bottom: r.bottom + m })
        };
        let out = |b: &&Bar| b.revealed.is_some();
        // Las que comparten línea salen y se van juntas, y el hueco entre ellas cuenta
        let bands = self.bands();
        let together = |b: &Bar, band: usize| {
            let mates = || self.bars.iter().zip(&bands).filter(|(o, n)| **n == band && o.stuck).map(|o| o.0).filter(out);
            let band = mates().map(reach).reduce(|a, r| RECT {
                left: a.left.min(r.left),
                top: a.top.min(r.top),
                right: a.right.max(r.right),
                bottom: a.bottom.max(r.bottom),
            });
            b.stuck && (mates().any(used) || band.is_some_and(|r| has(&r)))
        };
        let called = |b: &Bar| summoned == Some(b.monitor);
        let keep: Vec<bool> =
            self.bars.iter().zip(&bands).map(|(b, band)| called(b) || used(b) || coming(b) || together(b, *band)).collect();
        // Mientras el ratón esté cerca sin estar encima no habrá ningún aviso de que se va
        let waiting = self.bars.iter().zip(&keep).any(|(b, keep)| {
            out(&b) && *keep && (!used(b) || lingers(b)) && (lingers(b) || !called(b) || has(&reach(b)))
        });
        for (bar, keep) in self.bars.iter_mut().zip(keep) {
            if !keep {
                (bar.revealed, bar.linger) = (None, None);
            }
        }
        if waiting {
            self.later(T_HIDE, HIDE_AGAIN_MS);
        }
        self.apply_hide();
    }

    /// Las franjas de los bordes: una por isla o grupo de islas seguidas, solo mientras están escondidas.
    fn paint_edges(&mut self, palette: &Palette) -> Result<()> {
        let attention = self.model.apps.iter().any(|a| a.attention);
        let bands = self.bands();
        for first in 0..self.bars.len() {
            let lead = self.bars[first].hwnd;
            let mates = || {
                let tucked = |b: &&Bar| b.visible && !b.empty && (b.tucked() || b.hide.value() > 0.5);
                self.bars.iter().zip(&bands).filter(|(_, band)| **band == first).map(|b| b.0).filter(tucked)
            };
            let known = self.edges.iter().position(|e| e.lead == lead);
            let Some(one) = mates().next() else {
                if let Some(edge) = known.map(|i| &mut self.edges[i]).filter(|e| e.shown.is_some()) {
                    edge.shown = None;
                    unsafe {
                        let _ = ShowWindow(edge.hwnd, SW_HIDE);
                    }
                }
                continue;
            };
            let side = one.side;
            let flat = matches!(side, Side::Top | Side::Bottom);
            let (s, area, room) = (one.scale, one.area, one.room());
            let long = if flat { room.0 } else { room.1 };
            let ends = mates().map(|b| b.target()).map(|r| if flat { (r.left, r.right) } else { (r.top, r.bottom) });
            let (from, to) = ends.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).unwrap_or_default();
            // Las de las esquinas llegan hasta el final del borde
            let near = one.gap * 2.0;
            let (from, to) = (if from <= near { 0.0 } else { from }, if to >= long - near { long } else { to });
            let (from, len, thick) = (from as i32, (to - from) as i32, (8.0 * s).round() as i32);
            let (x, y) = match side {
                Side::Bottom => (area.left + from, area.bottom - thick),
                Side::Top => (area.left + from, area.top),
                Side::Left => (area.left, area.top + from),
                Side::Right => (area.right - thick, area.top + from),
            };
            let size = if flat { (len, thick) } else { (thick, len) };
            let view = View { at: POINT { x, y }, size, from: POINT::default(), alpha: 255 };
            let strength = mates().map(|b| (b.hide.value() * 2.0 - 1.0).max(0.0)).fold(0.0, f32::max);
            let attention = attention && mates().any(|b| b.group == Group::Apps || b.group == Group::Whole);
            let now = Some((view, strength, attention, self.theme, self.restyled));
            let index = match known {
                Some(i) => i,
                None => {
                    let hwnd = layer(w!("Borde de la barra de tareas"), &area)?;
                    self.edges.push(Edge { hwnd, lead, shown: None });
                    self.edges.len() - 1
                }
            };
            if self.edges[index].shown == now {
                continue;
            }
            let hwnd = self.edges[index].hwnd;
            self.gfx.draw_strip(hwnd, &view, palette, &Strip { side, strength, attention, scale: s })?;
            if std::mem::replace(&mut self.edges[index].shown, now).is_none() {
                show_on_top(hwnd);
            }
        }
        Ok(())
    }

    /// Sigue los movimientos de la ventana que está en primer plano.
    fn watch_front(&mut self) {
        unsafe {
            let mut pid = 0;
            let thread = GetWindowThreadProcessId(front::current(), Some(&mut pid));
            let wanted = if pid != std::process::id() { thread } else { 0 };
            if wanted == self.hooked {
                return;
            }
            if !self.move_hook.is_invalid() {
                let _ = UnhookWinEvent(self.move_hook);
                self.move_hook = HWINEVENTHOOK::default();
            }
            self.hooked = wanted;
            if wanted != 0 {
                self.move_hook = SetWinEventHook(
                    EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, None, Some(on_moved),
                    pid, thread, WINEVENT_OUTOFCONTEXT,
                );
            }
        }
    }

    /// Si la barra se esconde sola, las ventanas maximizadas usan toda la pantalla;
    /// si no, se les reserva el sitio de la barra.
    fn fix_area(&mut self) {
        if self.peeking {
            return;
        }
        let look = look(&self.config);
        // También en las que no tienen barra: la original, oculta, dejaría su hueco
        for (monitor, scale) in self.every.clone() {
            // Solo cuentan las pegadas arriba o abajo: una en medio no quita sitio a nadie
            let height = |side: Side| {
                let there = self.bars.iter().any(|b| b.monitor == monitor && !b.empty && b.stuck && b.side == side);
                let tall = if there && !self.config.autohide { look.height + look.gap + look.air } else { 0.0 };
                (tall * scale).round() as i32
            };
            let top = height(Side::Top);
            // Arriba puede haber algo de otro programa: solo se toca si es cosa nuestra
            let ours = self.topped.remove(&(monitor.0 as isize)) || top > 0;
            if top > 0 {
                self.topped.insert(monitor.0 as isize);
            }
            taskbar::reserve(monitor, ours.then_some(top), height(Side::Bottom));
        }
        taskbar::refit(&winlist::open_windows());
    }

    /// Enciende o apaga lo que depende de las opciones de bandeja y red.
    fn apply_services(&mut self) {
        if self.config.tray {
            tray::start(on_tray_changed);
            // Lo que tardan de sobra las aplicaciones en volver a mandar sus iconos
            self.later(T_ADOPT, 3000);
        } else {
            tray::stop();
        }
        if !self.config.player {
            self.media = None;
            self.player_shown = false;
        } else if self.media.is_none() {
            self.start_media();
        }
        let watching = !self.net_watch.is_invalid();
        if self.config.network && !watching {
            self.net.refresh();
            self.net_watch = net::watch(Some(on_network));
        } else if !self.config.network && watching {
            net::unwatch(std::mem::take(&mut self.net_watch));
        }
    }

    // ----------------------------------------------------------- reproductor

    fn start_media(&mut self) {
        self.media = Some(Media::start(CONTROLLER.get(), WM_MEDIA, self.art_sizes));
    }

    fn send_media(&self, cmd: Cmd) {
        if let Some(media) = &self.media {
            media.send(cmd);
        }
    }

    /// Prepara los dibujos de una canción, aprovechando los que ya valgan.
    fn make_player(&self, mut song: Song, old: Option<Player>) -> Player {
        let app = self.player_app(&song);
        let name = app.map(|a| a.name.clone()).unwrap_or_else(|| {
            std::path::Path::new(&song.exe).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
        });
        let mut letters = name.chars();
        let name: String = letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect();
        if song.title.is_empty() {
            song.title = if name.is_empty() { "Reproduciendo".into() } else { name.as_str().into() };
        }
        let source = song.source.clone();
        // Mientras siga la misma aplicación, su icono no se vuelve a preparar
        let known = old.as_ref().filter(|o| o.source == source && o.badge.is_some()).and_then(|o| o.badge.clone());
        let icon = || {
            let asked = self.player_icon.as_ref().filter(|i| i.0 == source).and_then(|i| i.1.clone());
            app.and_then(|a| self.icons.get(&a.id).cloned().flatten()).or(asked)
        };
        let scale = self.art_sizes.0 as f32 / ART;
        let badge = known.or_else(|| {
            let big = icon()?.big;
            let side = |points: f32| self.gfx.reduced(&big, (points * scale).round() as i32);
            Some((side(BADGE)?, side(card::APP_SIZE)?))
        });
        let Some(art) = &song.art else {
            // Sin carátula, el icono de la aplicación
            let icon = icon();
            return Player { small: icon.as_ref().map(|i| i.small.clone()), big: icon.map(|i| i.big), badge, source, name, song };
        };
        if let Some(old) = old.filter(|o| o.song.art.as_ref().is_some_and(|a| std::sync::Arc::ptr_eq(a, art))) {
            return Player { song, badge, source, name, ..old };
        }
        let load = |(pixels, side): &(Vec<u8>, i32)| self.gfx.upload(pixels.clone(), *side, *side);
        Player { small: load(&art.small), big: load(&art.big), badge, source, name, song }
    }

    /// La aplicación de la barra que está sonando.
    fn player_app(&self, song: &Song) -> Option<&winlist::App> {
        let by_exe = |a: &&winlist::App| !song.exe.is_empty() && a.key.exe.eq_ignore_ascii_case(&song.exe);
        let apps = || self.model.apps.iter();
        apps().find(|a| media::belongs(&song.source, &a.key.aumid, &a.key.exe)).or_else(|| apps().find(by_exe))
    }

    /// Si lo que suena no está en la barra, por ejemplo escondido en segundo plano, pide su icono aparte.
    fn ask_player_icon(&mut self) {
        let Some(player) = self.player.as_ref().filter(|p| p.badge.is_none()) else { return };
        if self.player_app(&player.song).is_some() || self.player_icon.as_ref().is_some_and(|i| i.0 == player.source) {
            return;
        }
        let request = icons::Request { id: PLAYER_ICON, aumid: player.source.clone(), exe: player.song.exe.clone(), link: String::new() };
        self.player_icon = Some((player.source.clone(), None));
        self.fetch_icons(vec![request]);
    }

    /// Trae al frente la aplicación que suena, o la abre si está escondida en segundo plano.
    fn show_player_app(&mut self) {
        let Some(song) = self.player.as_ref().map(|p| p.song.clone()) else { return };
        let window = self.player_app(&song).and_then(|a| a.windows.first().copied());
        self.close_card();
        match window {
            Some(window) => activate(window),
            // Las de la Tienda, por su identidad; las demás, por su programa
            None if song.source.contains('!') => shell_open(&HSTRING::from(format!(r"shell:AppsFolder\{}", song.source))),
            None if !song.exe.is_empty() => shell_open(&HSTRING::from(song.exe.as_str())),
            None => {}
        }
    }

    /// Salta a un segundo de lo que suena.
    fn seek(&mut self, to: f64) {
        let Some(song) = self.player.as_mut().map(|p| &mut p.song).filter(|s| s.seekable()) else { return };
        // El final justo haría pasar a la siguiente
        let to = to.clamp(0.0, (song.length - 0.5).max(0.0));
        song.jump(to);
        self.send_media(Cmd::Seek(to));
        self.card.dirty |= self.card.shows(Kind::Media);
    }

    /// Mueve el punto de destino sin saltar todavía.
    fn point_seek(&mut self, x: i32) {
        self.card.seek = Some(self.card.seek_at(x));
        self.card.dirty = true;
    }

    fn media_news(&mut self) {
        let Some(news) = self.media.as_ref().and_then(Media::take) else { return };
        match news {
            Some(mut song) => {
                self.cancel(T_PLAYER);
                let old = self.player.take();
                // Mientras se mueve el control manda el ratón
                if self.card_pressed == Some(card::VOLUME) {
                    song.volume = old.as_ref().and_then(|o| o.song.volume);
                }
                self.player = Some(self.make_player(song, old));
                self.ask_player_icon();
                if !std::mem::replace(&mut self.player_shown, true) {
                    self.sync();
                }
                if self.card.shows(Kind::Media) {
                    self.later(T_PROGRESS, 1000);
                }
            }
            None => {
                let Some(player) = self.player.as_mut().filter(|_| self.player_shown) else { return };
                let song = &mut player.song;
                (song.playing, song.can_toggle, song.can_previous, song.can_next) = (false, false, false, false);
                (song.volume, song.can_seek) = (None, false);
                self.card.seek = None;
                // Entre canción y canción algunas aplicaciones cierran y vuelven a abrir
                self.later(T_PLAYER, PLAYER_LINGER_MS);
            }
        }
        self.mark_item(MEDIA);
        self.card.dirty |= self.card.shows(Kind::Media);
    }

    fn set_volume(&mut self, volume: f32) {
        let Some(level) = self.player.as_mut().and_then(|p| p.song.volume.as_mut()) else { return };
        *level = (volume.clamp(0.0, 1.0), false);
        let volume = level.0;
        self.send_media(Cmd::Volume(volume));
        self.card.dirty |= self.card.shows(Kind::Media);
    }

    fn turn_volume(&mut self, delta: i32) {
        if let Some((level, _)) = self.player.as_ref().and_then(|p| p.song.volume) {
            self.set_volume(level + delta as f32 / 120.0 * VOLUME_STEP);
        }
    }

    /// Clic en una zona de la tarjeta del reproductor.
    fn media_click(&mut self, zone: usize) {
        let Some(song) = self.player.as_ref().map(|p| &p.song) else { return };
        match zone {
            card::PREVIOUS if song.can_previous => self.send_media(Cmd::Previous),
            card::TOGGLE if song.can_toggle => self.send_media(Cmd::Toggle),
            card::NEXT if song.can_next => self.send_media(Cmd::Next),
            card::MUTE => {
                if let Some((_, muted)) = song.volume {
                    self.send_media(Cmd::Mute(!muted));
                }
            }
            card::COVER | card::APP => self.show_player_app(),
            _ => {}
        }
    }

    // -------------------------------------------------------------- arrastrar

    /// Un icono pulsado con el botón izquierdo: puede ser un clic o el principio de un arrastre.
    fn hold(&mut self, hwnd: HWND, id: u32, start: POINT, corner: (f32, f32)) {
        let grab = (start.x as f32 - corner.0, start.y as f32 - corner.1);
        let before = self.model.apps.iter().map(|a| a.id).collect();
        // Los números de la tarjeta son los de la bandeja, no los de la barra
        let sound = if hwnd == self.card.hwnd { tray::system(id) == Some(tray::System::Sound) } else { id == SOUND };
        let sound = sound.then_some(self.config.sound);
        self.drag = Some(Drag { hwnd, id, start, grab, active: false, before, sound });
        capture(hwnd);
    }

    /// Suelta el icono sin decidir qué pasa con el orden.
    fn drop_drag(&mut self) -> Option<Drag> {
        let drag = self.drag.take()?;
        unsafe {
            let _ = ReleaseCapture();
            if drag.active {
                let _ = UnregisterHotKey(Some(CONTROLLER.get()), ESCAPE_KEY);
            }
        }
        for item in self.bars.iter_mut().flat_map(|b| &mut b.items) {
            item.lifted = false;
        }
        self.card.dragged = None;
        if drag.active && drag.sound.is_some() {
            self.bars.iter_mut().for_each(|b| b.hover = None);
            self.show_sound(self.config.sound);
        }
        Some(drag)
    }

    /// Termina el arrastre guardando el orden nuevo o volviendo al de antes.
    fn end_drag(&mut self, keep: bool) -> Result<()> {
        let sound = self.sound;
        let Some(drag) = self.drop_drag().filter(|d| d.active) else { return Ok(()) };
        if drag.sound.is_some() {
            return self.drop_sound(sound, keep);
        }
        if drag.hwnd == self.card.hwnd {
            if keep {
                let ids: Vec<u32> = self.card.cells.iter().map(|c| c.tray).collect();
                tray::commit_order(&ids);
            }
            if self.card.shows(Kind::Tray) {
                self.open_card(self.card.bar, Kind::Tray)?;
                if !self.card.inside {
                    self.later(T_CARD_CLOSE, TRAY_CLOSE_MS);
                }
            }
        } else {
            if keep {
                self.model.commit_order();
            } else {
                let place = |id: u32| drag.before.iter().position(|b| *b == id).unwrap_or(usize::MAX);
                self.model.apps.sort_by_key(|a| place(a.id));
            }
            self.sync();
            self.later(T_HIDE, HIDE_AGAIN_MS);
        }
        if keep {
            order::save(&self.model.order, &tray::order());
        }
        Ok(())
    }

    /// El ratón se mueve con un icono cogido. Devuelve si se está arrastrando.
    fn drag_move(&mut self, at: POINT) -> bool {
        let Some(drag) = &mut self.drag else { return false };
        let (hwnd, id) = (drag.hwnd, drag.id);
        if !drag.active {
            let (x, y) = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
            if (at.x - drag.start.x).abs() <= x && (at.y - drag.start.y).abs() <= y {
                return false;
            }
            drag.active = true;
            self.last_click.0 = 0;
            // La versión de prueba no toca el teclado de verdad
            if cfg!(not(feature = "prueba")) {
                unsafe {
                    let _ = RegisterHotKey(Some(CONTROLLER.get()), ESCAPE_KEY, HOT_KEY_MODIFIERS(0), VK_ESCAPE.0 as u32);
                }
            }
            if hwnd != self.card.hwnd {
                let sound = drag.sound.is_some();
                self.close_card();
                if let Some(bar) = self.bar(hwnd) {
                    (bar.hover, bar.pressed, bar.revealed) = (None, None, Some(Instant::now()));
                    bar.set_flags();
                    if let Some(item) = bar.items.iter_mut().find(|i| i.id == id) {
                        item.lifted = !sound;
                    }
                    hide_tip(bar.tooltip, hwnd);
                }
                if sound {
                    self.open_flyout_near(hwnd);
                }
            }
        }
        if let Some(home) = self.drag.as_ref().and_then(|d| d.sound) {
            self.carry_sound(home);
            return true;
        }
        let Some(grab) = self.drag.as_ref().map(|d| d.grab) else { return false };
        let (x, y) = (at.x as f32 - grab.0, at.y as f32 - grab.1);
        if hwnd == self.card.hwnd {
            self.card.drag_to(id, x, y);
            return true;
        }
        let last = self.model.apps.len().max(1) - 1;
        let Some(bar) = self.bar(hwnd) else { return true };
        let Some((first, slot)) = bar.items.iter().find(|i| i.id == START).map(|i| (i.to_x + i.to_w, i.to_w)) else {
            return true;
        };
        let x = x.clamp(first, first + slot * last as f32);
        if let Some(item) = bar.items.iter_mut().find(|i| i.id == id) {
            let (l, r) = (item.x.min(x) - 1.0, item.x.max(x) + item.w + 1.0);
            (item.x, item.to_x) = (x, x);
            bar.mark(l, r);
        }
        if self.model.move_to(id, ((x - first) / slot.max(1.0)).round() as usize) {
            self.sync();
        }
        true
    }

    /// El desplegable de la pantalla de esa isla, para poder devolver a él el icono de sonido.
    fn open_flyout_near(&mut self, hwnd: HWND) {
        let Some(monitor) = self.bars.iter().find(|b| b.hwnd == hwnd).map(|b| b.monitor) else { return };
        let holds = |b: &&Bar| b.monitor == monitor && b.items.iter().any(|i| i.id == TRAY && i.shown);
        if let Some(bar) = self.bars.iter().find(holds).map(|b| b.hwnd) {
            let _ = self.open_card(bar, Kind::Tray);
        }
        // Se coge por el centro de su casilla
        let half = card::TRAY_CELL * self.card.scale / 2.0;
        if let Some(drag) = &mut self.drag {
            drag.grab = (half, half);
        }
    }

    /// Si el ratón está sobre el desplegable, con `margin` puntos alrededor.
    fn over_flyout(&self, margin: f32) -> bool {
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.card.hwnd, &mut r);
        }
        self.card.shows(Kind::Tray) && near(&r, mouse(), margin * self.card.scale)
    }

    /// Lleva el icono de sonido a lo que hay bajo el ratón: una isla o el desplegable. Se ve ya
    /// como quedaría al soltarlo; lejos de todo, donde estaba.
    fn carry_sound(&mut self, home: Option<Group>) {
        let at = mouse();
        let under = |b: &&Bar| b.visible && !b.empty && !b.tucked() && near(&b.zone(), at, 6.0 * b.scale);
        let island = self.bars.iter().find(under).map(|b| (b.hwnd, b.group));
        let id = tray::find(tray::System::Sound);
        // Al entrar o salir el icono, la isla cambia de ancho y la tarjeta se mueve con ella: con
        // menos margen iría y vendría
        let flyout = island.is_none() && id.is_some() && self.over_flyout(40.0);
        let to = match island {
            Some((_, Group::Whole)) => home.or(Some(Group::Status)),
            Some((_, group)) => Some(group),
            None if flyout => None,
            None => home,
        };
        if to != self.sound {
            self.show_sound(to);
            if self.card.shows(Kind::Tray) {
                let _ = self.open_card(self.card.bar, Kind::Tray);
            }
        }
        for bar in &mut self.bars {
            let over = island.is_some_and(|i| i.0 == bar.hwnd);
            bar.hover = over.then_some(SOUND);
            bar.set_flags();
            if over {
                bar.revealed = Some(Instant::now());
            }
        }
        self.card.dragged = None;
        if let (Some(id), Some(grab), true) = (id, self.drag.as_ref().map(|d| d.grab), flyout) {
            let mut r = RECT::default();
            unsafe {
                let _ = GetWindowRect(self.card.hwnd, &mut r);
            }
            self.card.drag_to(id, (at.x - r.left) as f32 - grab.0, (at.y - r.top) as f32 - grab.1);
        }
    }

    /// Enseña el icono de sonido en esa isla, o en ninguna, sin guardarlo todavía.
    fn show_sound(&mut self, place: Option<Group>) {
        self.sound = place;
        self.sync();
        self.bars.iter_mut().for_each(Bar::mark_all);
    }

    /// Termina el arrastre del icono de sonido.
    fn drop_sound(&mut self, place: Option<Group>, keep: bool) -> Result<()> {
        if keep {
            let before = std::mem::replace(&mut self.config.sound, place);
            if place != before && !self.config.save() {
                // No duraría: se queda donde estaba, a la vista
                crate::comun::util::log("no se puede guardar dónde va el icono de sonido");
                self.config.sound = before;
                self.show_sound(before);
                return self.drop_sound(before, false);
            }
            if place.is_none() && self.over_flyout(40.0) {
                let ids: Vec<u32> = self.card.cells.iter().map(|c| c.tray).collect();
                tray::commit_order(&ids);
                order::save(&self.model.order, &tray::order());
            }
            self.show_sound(place);
        }
        self.hear();
        if self.card.shows(Kind::Tray) {
            self.card.inside = self.over_flyout(0.0);
            self.open_card(self.card.bar, Kind::Tray)?;
            if !self.card.inside {
                self.later(T_CARD_CLOSE, TRAY_CLOSE_MS);
            }
        }
        self.later(T_HIDE, HIDE_AGAIN_MS);
        Ok(())
    }

    /// Atiende al volumen general mientras el icono de sonido esté en una isla.
    fn hear(&mut self) {
        if self.config.sound.is_none() {
            self.ear = None;
            return;
        }
        if self.ear.is_none() {
            self.ear = sound::Ear::new(CONTROLLER.get(), WM_SOUND);
        }
        let speaker = sound::glyph(self.ear.as_ref().and_then(sound::Ear::level));
        if speaker != self.speaker {
            self.speaker = speaker;
            self.mark_item(SOUND);
        }
    }

    /// Soltar lejos de la barra o de la tarjeta cancela.
    fn dropped_inside(&self, hwnd: HWND, at: POINT) -> bool {
        const REACH: i32 = 24;
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut r);
        }
        let across = at.x >= -REACH && at.x < r.right + REACH;
        // En la barra los iconos no pasan de su isla: a los lados no hay por dónde salirse
        (across || hwnd != self.card.hwnd) && at.y >= -REACH && at.y < r.bottom + REACH
    }

    // --------------------------------------------------------- mover las islas

    /// Lo que pasa mientras hay una isla cogida. Devuelve si el suceso ya está atendido.
    fn grab_event(&mut self, ev: Ev) -> bool {
        let Some(grab) = &self.grab else { return false };
        let (hwnd, active, start) = (grab.hwnd, grab.active, grab.start);
        match ev {
            Ev::Move(h, _) if h == hwnd && !active => {
                let at = mouse();
                let (x, y) = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
                if (at.x - start.x).abs() <= x && (at.y - start.y).abs() <= y {
                    return false;
                }
                self.start_grab();
                true
            }
            Ev::Up(h, Button::Left, _) if h == hwnd => {
                self.end_grab(true);
                active
            }
            Ev::CaptureLost(h) if h == hwnd => {
                self.end_grab(false);
                active
            }
            Ev::Escape(_) if active => {
                self.end_grab(false);
                true
            }
            Ev::Leave(h) if active => {
                if let Some(bar) = self.bar(h) {
                    bar.inside = false;
                }
                true
            }
            Ev::Move(..) | Ev::Down(..) | Ev::Up(..) | Ev::Wheel(..) | Ev::HideAgain | Ev::CardOpen | Ev::CardClose => active,
            _ => false,
        }
    }

    fn start_grab(&mut self) {
        let Some(grab) = &mut self.grab else { return };
        let hwnd = grab.hwnd;
        grab.active = true;
        self.close_card();
        self.close_start(self.summoned.is_none());
        self.over_play = None;
        if let Some(bar) = self.bar(hwnd) {
            bar.held = true;
            (bar.hover, bar.pressed) = (None, None);
            bar.set_flags();
            bar.mark_all();
            let (left, top) = (bar.left(), bar.y.value());
            (bar.frac, bar.x, bar.y) = (0.0, Tween::at(left), Tween::at(top));
            hide_tip(bar.tooltip, hwnd);
        }
        // Por encima de las otras islas
        show_on_top(hwnd);
        // La versión de prueba no toca ni el teclado ni el cursor de verdad
        if cfg!(not(feature = "prueba")) {
            unsafe {
                let _ = RegisterHotKey(Some(CONTROLLER.get()), ESCAPE_KEY, HOT_KEY_MODIFIERS(0), VK_ESCAPE.0 as u32);
                if let Ok(cursor) = LoadCursorW(None, IDC_SIZEALL) {
                    SetCursor(Some(cursor));
                }
            }
        }
    }

    /// Zonas de las demás islas del mismo monitor.
    fn others(&self, hwnd: HWND, monitor: HMONITOR) -> Vec<Rect> {
        let other = |b: &&Bar| b.monitor == monitor && b.hwnd != hwnd && !b.empty;
        self.bars.iter().filter(other).map(Bar::target).collect()
    }

    /// Lleva la isla cogida donde está el ratón. Devuelve si sigue habiendo movimiento.
    fn follow(&mut self, dt: f32) -> bool {
        let Some(mut grab) = self.grab.take_if(|g| g.active) else { return false };
        let mut moving = false;
        if let Some(i) = self.bars.iter().position(|b| b.hwnd == grab.hwnd) {
            let bar = &self.bars[i];
            let (size, room, s) = ((bar.to_w, bar.tall), bar.room(), bar.scale);
            let at = mouse();
            let want = ((at.x - bar.area.left) as f32 - grab.offset.0, (at.y - bar.area.top) as f32 - grab.offset.1);
            let raw = places::inside(want, size, room);
            let free = unsafe { GetAsyncKeyState(VK_MENU.0 as i32) } < 0;
            let goal = if free {
                (raw.left, raw.top)
            } else {
                let others = self.others(bar.hwnd, bar.monitor);
                places::magnet(&raw, &others, bar.gap, (ISLAND_GAP * s).round(), MAGNET * s, room)
            };
            // Sin imán la isla va clavada al ratón; al entrar o salir de él no da saltos
            let pull = (goal.0 - raw.left, goal.1 - raw.top);
            if self.animate {
                moving |= approach(&mut grab.pull.0, pull.0, dt, 0.035, 0.5);
                moving |= approach(&mut grab.pull.1, pull.1, dt, 0.035, 0.5);
            } else {
                grab.pull = pull;
            }
            grab.drop = goal;
            let now = ((raw.left + grab.pull.0).round(), (raw.top + grab.pull.1).round());
            let bar = &mut self.bars[i];
            moving |= now != (bar.x.value(), bar.y.value());
            (bar.x, bar.y) = (Tween::at(now.0), Tween::at(now.1));
            if cfg!(feature = "prueba") && moving {
                grab.frames.push(dt * 1000.0);
            }
        }
        self.grab = Some(grab);
        moving
    }

    /// Suelta la isla: se queda donde está, en el hueco más cercano, o vuelve a su sitio.
    fn end_grab(&mut self, keep: bool) {
        let Some(grab) = self.grab.take() else { return };
        unsafe {
            let _ = ReleaseCapture();
        }
        if !grab.active {
            return;
        }
        if cfg!(not(feature = "prueba")) {
            unsafe {
                let _ = UnregisterHotKey(Some(CONTROLLER.get()), ESCAPE_KEY);
                if let Ok(cursor) = LoadCursorW(None, IDC_ARROW) {
                    SetCursor(Some(cursor));
                }
            }
        } else {
            log_frames(&grab.frames);
        }
        let Some(i) = self.bars.iter().position(|b| b.hwnd == grab.hwnd) else { return };
        self.bars[i].held = false;
        self.bars[i].revealed = Some(Instant::now());
        self.bars[i].reached = true;
        if keep {
            let bar = &self.bars[i];
            let (room, s, group, key) = (bar.room(), bar.scale, bar.group, bar.key.clone());
            let want = places::inside(grab.drop, (bar.to_w, bar.tall), room);
            let (others, gap) = (self.others(bar.hwnd, bar.monitor), (ISLAND_GAP * s).round());
            let r = if self.config.docked {
                places::docked(&want, &others, bar.gap, gap, room)
            } else {
                places::free(&want, &others, gap, room)
            };
            self.places.retain(|p| p.group != group || *p.monitor != *key);
            // Devuelta a mano a su sitio de siempre, vuelve a repartirse con las demás
            self.sync();
            let home = self.bars[i].target();
            let near = 3.0 * s;
            if (home.left - r.left).abs() > near && (home.right - r.right).abs() > near || (home.top - r.top).abs() > near {
                self.places.push(Saved { monitor: key.to_string(), group, place: Place::of(&r, room, s) });
            }
            places::save(&self.places);
        }
        self.sync();
        self.fix_area();
        self.update_cover();
        self.later(T_HIDE, HIDE_AGAIN_MS);
    }

    /// Las islas de un monitor vuelven a su sitio de siempre.
    fn reset_places(&mut self, hwnd: HWND) {
        let Some(key) = self.bar(hwnd).map(|b| b.key.clone()) else { return };
        self.places.retain(|p| *p.monitor != *key);
        places::save(&self.places);
        self.sync();
        self.fix_area();
        self.update_cover();
    }

    /// Lo que pasa mientras hay un icono cogido. Devuelve si el suceso ya está atendido.
    fn drag_event(&mut self, ev: Ev) -> Result<bool> {
        let Some((hwnd, active)) = self.drag.as_ref().map(|d| (d.hwnd, d.active)) else { return Ok(false) };
        let local = |at: POINT| self.bars.iter().find(|b| b.hwnd == hwnd).map_or(at, |b| b.local(at));
        let ev = match ev {
            Ev::Move(h, at) if h == hwnd => Ev::Move(h, local(at)),
            _ => ev,
        };
        match ev {
            Ev::Move(h, at) if h == hwnd => return Ok(self.drag_move(at)),
            Ev::Up(h, Button::Left, at) if h == hwnd => {
                if active {
                    // El de sonido ya está donde se ve
                    let sound = self.drag.as_ref().is_some_and(|d| d.sound.is_some());
                    let keep = sound || self.dropped_inside(h, at);
                    self.end_drag(keep)?;
                    return Ok(true);
                }
                self.drop_drag();
            }
            Ev::CaptureLost(h) if h == hwnd => self.end_drag(false)?,
            Ev::Escape(_) if active => {
                self.end_drag(false)?;
                return Ok(true);
            }
            Ev::Leave(h) if active => {
                if h == self.card.hwnd {
                    self.card.inside = false;
                } else if let Some(bar) = self.bar(h) {
                    bar.inside = false;
                }
                return Ok(true);
            }
            Ev::Inactive(_) if active => self.end_drag(false)?,
            // Al soltar se vuelve a mirar todo esto
            Ev::Rescan if active => {
                self.later(T_RESCAN, 300);
                return Ok(true);
            }
            Ev::Tray if active => return Ok(true),
            Ev::Move(..) | Ev::Down(..) | Ev::Up(..) | Ev::HideAgain | Ev::CardOpen | Ev::CardClose if active => {
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }

    // --------------------------------------------------------------- tarjeta

    /// Abre la tarjeta sobre un elemento de la barra.
    fn open_card(&mut self, hwnd: HWND, kind: Kind) -> Result<()> {
        let id = match kind {
            Kind::Windows(id) => id,
            Kind::Perf => PERF,
            Kind::Tray => TRAY,
            Kind::Media => MEDIA,
            Kind::Calendar => CLOCK,
            Kind::Power => POWER,
            Kind::Quick => self.quick_from,
        };
        let Some(bar) = self.bars.iter().find(|b| b.hwnd == hwnd && b.visible && !b.tucked()) else { return Ok(()) };
        let Some(item) = bar.items.iter().find(|i| i.id == id && i.shown) else { return Ok(()) };
        hide_tip(bar.tooltip, hwnd);
        self.card.bar = hwnd;
        self.card.scale = bar.scale;
        let size = match kind {
            Kind::Perf => self.card.set_perf(),
            Kind::Media => {
                // La posición y el volumen pueden haber cambiado sin aviso
                self.send_media(Cmd::Watch(true));
                self.later(T_PROGRESS, 1000);
                self.card.set_media()
            }
            Kind::Power => self.card.set_power(),
            Kind::Calendar => self.card.set_fixed(kind, &calendar::AREAS, self.calendar.size()),
            Kind::Quick => {
                // Hasta donde llegue el lado de la isla con más sitio, y sin pasarse de alto
                let zone = bar.zone();
                let room = (zone.top - bar.area.top).max(bar.area.bottom - zone.bottom) as f32 / bar.scale - 18.0;
                self.quick.set_limit(room.min(QUICK_TALL));
                self.card.set_fixed(kind, &[], self.quick.size())
            }
            Kind::Tray => {
                let size = (TRAY_ICON * bar.scale).round() as i32;
                let icons = tray::list()
                    .into_iter()
                    // El que está en una isla no se repite
                    .filter(|i| self.sound.is_none() || tray::system(i.id) != Some(tray::System::Sound))
                    .map(|i| (i.id, i.tip, i.icon.and_then(|icon| self.gfx.tray_icon(icon, size))))
                    .collect();
                let zone = bar.zone();
                let left = zone.left + (item.to_x - bar.shade) as i32;
                tray::set_anchor(RECT { left, right: left + item.to_w as i32, ..zone });
                self.card.set_tray(icons)
            }
            Kind::Windows(id) => {
                let Some(app) = self.model.get(id).filter(|a| !a.windows.is_empty()) else { return Ok(()) };
                self.card.icon = self.icons.get(&id).cloned().flatten();
                let room = (bar.area.right - bar.area.left) as f32 - 16.0 * bar.scale;
                self.card.set_windows(id, &app.name, app.windows.clone(), room)
            }
        };
        let zone = bar.zone();
        let center = zone.left as f32 - bar.shade + item.to_x + item.to_w / 2.0;
        self.card.place(size, center, &zone, bar.flipped, &bar.area)?;
        TRAY_OPEN.set(kind == Kind::Tray);
        Ok(())
    }

    /// Abre la bandeja, el calendario o las opciones de encendido y le da el teclado: así se
    /// cierra con Esc o al pulsar fuera.
    fn open_focused(&mut self, hwnd: HWND, kind: Kind) -> Result<()> {
        // Si ya estaba abierta en la otra pantalla, el foco es de la propia tarjeta
        self.before_tray = self.outside();
        if kind == Kind::Calendar {
            self.calendar.open(self.config.month);
            self.turned = 0;
            // Con un mes entero no bastan los textos ya formados que guarda la barra
            self.gfx.keep_text(200);
        }
        self.open_card(hwnd, kind)?;
        // La versión de prueba nunca quita el foco
        self.card.take_focus = self.card.shows(kind) && !cfg!(feature = "prueba");
        if kind == Kind::Tray {
            // Cuando la tarjeta ya haya salido, para no retrasarla
            self.later(T_RECALL, 260);
        }
        Ok(())
    }

    /// Abre el panel de ajustes rápidos por una de sus pestañas, sobre el botón `from`; o solo lo
    /// del sonido o del micrófono, según `only`.
    fn open_quick(&mut self, hwnd: HWND, from: u32, tab: Tab, only: Only) -> Result<()> {
        self.quick_from = from;
        self.quick.open(CONTROLLER.get(), WM_QUICK, tab, only);
        self.quick.light_theme = ThemeMode::Auto.is_light();
        self.quick.net = self.net.describe();
        self.turned = 0;
        self.gfx.keep_text(200);
        self.open_focused(hwnd, Kind::Quick)
    }

    /// Clic en un icono de Windows de la bandeja.
    fn open_system(&mut self, system: tray::System) -> Result<()> {
        let bar = self.card.bar;
        self.close_card();
        match system {
            // Son paneles propios aunque la configuración rápida sea la de Windows
            tray::System::Sound => return self.open_quick(bar, QUICK, Tab::Settings, Only::Sound),
            tray::System::Microphone => return self.open_quick(bar, QUICK, Tab::Settings, Only::Mic),
            tray::System::Security => shell_open(&tray::SECURITY.into()),
            tray::System::Update => shell_open(&"ms-settings:windowsupdate".into()),
        }
        Ok(())
    }

    /// Algo ha cambiado en el panel: se repinta y, si ahora mide otra cosa, se recoloca.
    fn quick_changed(&mut self) -> Result<()> {
        if !self.card.shows(Kind::Quick) {
            return Ok(());
        }
        self.quick.after(self.card.scale);
        self.card.dirty = true;
        if let Some(count) = self.quick.count() {
            self.set_notices(count);
        }
        if (self.quick.size().1 * self.card.scale).round() != self.card.size().1 {
            self.open_card(self.card.bar, Kind::Quick)?;
        }
        Ok(())
    }

    fn quick_act(&mut self, act: Option<quick::Act>) {
        use quick::Act;
        let Some(act) = act else { return };
        if act == Act::Save {
            let order = self.quick.order_text();
            if order != self.config.tiles {
                self.config.tiles = order;
                self.config.save();
            }
            return;
        }
        // Lo demás se abre fuera: el panel ya no pinta nada
        self.close_card();
        self.give_focus_back();
        match act {
            Act::Page(page) => shell_open(&page.into()),
            Act::App(aumid) => shell_open(&format!(r"shell:AppsFolder\{aumid}").into()),
            Act::Keys(keys) => tap(keys),
            Act::Save => {}
        }
    }

    /// Lo que pasa sobre el panel de ajustes rápidos. Devuelve si el aviso era para él.
    fn quick_event(&mut self, ev: Ev) -> Result<bool> {
        let card = self.card.hwnd;
        if !self.card.shows(Kind::Quick) {
            return Ok(false);
        }
        let s = self.card.scale;
        let points = |at: POINT| (at.x as f32 / s, at.y as f32 / s);
        match ev {
            Ev::Move(h, at) if h == card => {
                let (x, y) = points(at);
                self.card_at = (x, y);
                self.card.inside = true;
                self.card.dirty |= if self.quick.dragging() { self.quick.follow(x, y) } else { self.quick.point(x, y) };
            }
            Ev::Leave(h) if h == card => {
                self.card.inside = false;
                if !self.quick.dragging() {
                    self.card.dirty |= self.quick.hover.take().is_some();
                }
            }
            Ev::Down(h, Button::Left, at) if h == card => {
                let (x, y) = points(at);
                if self.quick.press(x, y) {
                    capture(h);
                }
                self.card.dirty = true;
            }
            Ev::Up(h, Button::Left, at) if h == card => {
                let (x, y) = points(at);
                let held = self.quick.dragging();
                let act = self.quick.release(x, y);
                if held {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                self.quick_act(act);
                self.quick_changed()?;
            }
            Ev::Down(h, ..) | Ev::Up(h, ..) if h == card => {}
            Ev::Wheel(h, delta) if h == card => {
                self.turned += delta;
                let steps = self.turned / 120;
                self.turned -= steps * 120;
                for _ in 0..steps.abs() {
                    self.quick.wheel(self.card_at.0, self.card_at.1, steps > 0);
                    self.card.dirty = true;
                }
            }
            Ev::Key(h, key, _, shift) if h == card => {
                let act = self.quick.key(VIRTUAL_KEY(key), shift);
                self.quick_act(act);
                self.quick_changed()?;
            }
            Ev::CaptureLost(h) if h == card && self.quick.dragging() => {
                self.quick.let_go();
                self.quick_act(Some(quick::Act::Save));
                self.card.dirty = true;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn quick_news(&mut self) -> Result<()> {
        let Some(bar) = self.bars.iter().find(|b| b.hwnd == self.card.bar) else { return Ok(()) };
        if self.quick.take_news(&self.gfx, &bar.fonts, bar.scale) {
            self.quick_changed()?;
        }
        // Windows no ha dejado cambiar de salida: que se haga en su página
        if let Some(page) = self.quick.take_refusal().filter(|_| self.card.shows(Kind::Quick)) {
            self.quick_act(Some(quick::Act::Page(page)));
        }
        Ok(())
    }

    /// Cuenta las notificaciones sin entretener a la barra: la respuesta llega como aviso.
    fn ask_notices(&self) {
        if !self.config.quick {
            return;
        }
        let controller = CONTROLLER.get().0 as isize;
        std::thread::spawn(move || {
            let count = crate::paneles::notices::count().unwrap_or(0);
            unsafe {
                let _ = PostMessageW(Some(HWND(controller as *mut _)), WM_NOTICES, WPARAM(count), LPARAM(0));
            }
        });
    }

    fn set_notices(&mut self, count: usize) {
        if self.notices != count {
            self.notices = count;
            self.mark_item(QUICK);
        }
    }

    /// Lo que se pulsa en las opciones de encendido. Todo menos bloquear espera a la segunda vez.
    fn power_click(&mut self, row: usize) {
        let Some(power) = power::ALL.get(row).copied() else { return };
        if power.asks() && self.card.armed != Some(power) {
            self.card.armed = Some(power);
            self.card.dirty = true;
            return;
        }
        self.close_card();
        self.give_focus_back();
        self.run_power(power);
    }

    fn power_key(&mut self, key: VIRTUAL_KEY, shift: bool) {
        let count = power::ALL.len();
        let next = match (key, self.card.hover) {
            (VK_RETURN | VK_SPACE, Some(row)) => return self.power_click(row),
            (VK_HOME, _) => 0,
            (VK_END, _) => count - 1,
            (VK_DOWN, now) => now.map_or(0, |i| (i + 1) % count),
            (VK_TAB, now) if !shift => now.map_or(0, |i| (i + 1) % count),
            (VK_UP | VK_TAB, now) => now.map_or(count - 1, |i| (i + count - 1) % count),
            _ => return,
        };
        self.card.point(Some(next));
    }

    fn run_power(&self, power: Power) {
        note(&format!("energía {}", power.name()));
        power.run();
    }

    /// Lo que se pulsa en el calendario, con el ratón o con el teclado.
    fn calendar_click(&mut self, zone: usize) -> Result<()> {
        match zone {
            calendar::BELL => {
                if self.config.quick {
                    return self.open_quick(self.card.bar, QUICK, Tab::Notices, Only::All);
                }
                self.close_card();
                self.give_focus_back();
                tap(&[VK_LWIN, VK_N]);
                return Ok(());
            }
            calendar::TODAY => self.calendar.go_today(),
            calendar::BACK => self.calendar.turn_by(-1),
            calendar::NEXT => self.calendar.turn_by(1),
            _ => {
                let month = zone == calendar::MONTH;
                if month != self.config.month {
                    self.config.month = month;
                    self.config.save();
                    self.calendar.set_month(month);
                    // Cambia de alto: vuelve a colocarse junto a la barra
                    return self.open_card(self.card.bar, Kind::Calendar);
                }
            }
        }
        self.card.dirty = true;
        Ok(())
    }

    fn calendar_key(&mut self, key: VIRTUAL_KEY, shift: bool) -> Result<()> {
        // Recorrido del tabulador: de arriba abajo, y la campana al final
        const ORDER: [usize; 6] =
            [calendar::WEEK, calendar::MONTH, calendar::TODAY, calendar::BACK, calendar::NEXT, calendar::BELL];
        let zone = match key {
            VK_LEFT | VK_UP | VK_PRIOR => calendar::BACK,
            VK_RIGHT | VK_DOWN | VK_NEXT => calendar::NEXT,
            VK_HOME | VK_H => calendar::TODAY,
            VK_S => calendar::WEEK,
            VK_M => calendar::MONTH,
            VK_RETURN | VK_SPACE => match self.card.hover {
                Some(zone) => zone,
                None => return Ok(()),
            },
            VK_TAB => {
                let now = ORDER.iter().position(|z| Some(*z) == self.card.hover);
                let next = match now {
                    None => if shift { ORDER.len() - 1 } else { 0 },
                    Some(i) => (i + if shift { ORDER.len() - 1 } else { 1 }) % ORDER.len(),
                };
                self.card.hover = Some(ORDER[next]);
                self.card.dirty = true;
                return Ok(());
            }
            _ => return Ok(()),
        };
        self.calendar_click(zone)
    }

    fn close_card(&mut self) {
        self.cancel(T_CARD);
        self.cancel(T_CARD_CLOSE);
        self.cancel(T_PROGRESS);
        TRAY_OPEN.set(false);
        self.card_pressed = None;
        if self.card.kind == Some(Kind::Media) {
            self.send_media(Cmd::Watch(false));
        }
        if self.drag.as_ref().is_some_and(|d| d.hwnd == self.card.hwnd) {
            self.drop_drag();
        }
        if self.card.is_open() {
            if self.card.shows(Kind::Calendar) && !self.start.is_open() {
                self.gfx.keep_text(0);
            }
            self.card.close();
            self.later(T_HIDE, HIDE_AGAIN_MS);
        }
    }

    /// Las ventanas han cambiado con la tarjeta abierta.
    fn refresh_card(&mut self) -> Result<()> {
        let Some(Kind::Windows(id)) = self.card.kind.filter(|_| self.card.is_open()) else { return Ok(()) };
        let Some(app) = self.model.get(id).filter(|a| !a.windows.is_empty()) else {
            self.close_card();
            return Ok(());
        };
        let known = |h: &HWND| self.card.cells.iter().any(|c| c.hwnd == *h);
        let same = self.card.cells.iter().all(|c| app.windows.contains(&c.hwnd))
            && (app.windows.len() == self.card.cells.len() || self.card.crowded)
            && (self.card.crowded || app.windows.iter().all(known));
        if same { Ok(()) } else { self.open_card(self.card.bar, Kind::Windows(id)) }
    }

    /// Decide qué hacer con la tarjeta según lo que hay bajo el ratón.
    fn card_follows(&mut self, hwnd: HWND, hit: Option<u32>) -> Result<()> {
        // El calendario se ha pedido con un clic: pasar por encima de un icono no lo quita
        let app = hit.filter(|id| {
            self.config.previews
                && !self.card.shows(Kind::Calendar)
                && !self.card.shows(Kind::Power)
                && !self.card.shows(Kind::Quick)
                && *id >= FIRST_APP
                && self.model.get(*id).is_some_and(|a| !a.windows.is_empty())
        });
        match app {
            Some(id) => {
                self.cancel(T_CARD_CLOSE);
                if self.card.shows_windows() {
                    if self.card.kind != Some(Kind::Windows(id)) || self.card.bar != hwnd {
                        return self.open_card(hwnd, Kind::Windows(id));
                    }
                } else {
                    self.later(T_CARD, CARD_DELAY_MS);
                }
            }
            // Al saltar de una isla a otra, el aviso de la que se deja puede llegar el último
            None if self.bars.iter().any(|b| b.hwnd != hwnd && b.inside && b.hover.is_some_and(|id| id >= FIRST_APP)) => {}
            None => {
                self.cancel(T_CARD);
                if self.card.shows_windows() {
                    self.later(T_CARD_CLOSE, CARD_DELAY_MS);
                } else if self.card.lingers() {
                    if hit == Some(if self.card.shows(Kind::Tray) { TRAY } else { MEDIA }) {
                        self.cancel(T_CARD_CLOSE);
                    } else {
                        self.later(T_CARD_CLOSE, TRAY_CLOSE_MS);
                    }
                }
            }
        }
        Ok(())
    }

    // ----------------------------------------------------------- rendimiento

    /// Solo se mide si hay alguna barra a la vista y nada a pantalla completa.
    fn update_perf_timer(&mut self) {
        let wanted = (self.config.monitor || self.shows_speed())
            && self.screen_on
            && self.bars.iter().all(|b| b.fullscreen.is_none())
            && self.bars.iter().any(|b| b.visible && !b.tucked());
        if wanted == self.measuring {
            return;
        }
        self.measuring = wanted;
        if wanted {
            if self.config.monitor {
                self.perf.baseline();
            }
            self.net.baseline();
            self.later(T_PERF, 1_000);
        } else {
            self.cancel(T_PERF);
        }
        self.mark_item(PERF);
        self.mark_item(NET);
    }

    fn shows_speed(&self) -> bool {
        self.config.network && self.config.speed
    }

    fn mark_item(&mut self, id: u32) {
        for bar in self.bars.iter_mut().filter(|b| !b.tucked()) {
            if let Some((l, r)) = bar.items.iter().find(|i| i.id == id).map(|i| (i.x, i.x + i.w)) {
                bar.mark(l, r);
            }
        }
    }

    fn measure(&mut self) {
        if !self.measuring {
            return;
        }
        if self.config.monitor && self.perf.sample() {
            self.mark_item(PERF);
        }
        if self.config.network && self.net.sample() {
            self.mark_item(NET);
        }
        if self.card.is_open() && self.card.kind == Some(Kind::Perf) {
            self.card.dirty = true;
        }
        unsafe {
            // Con margen para que Windows lo junte con otros y despierte menos al procesador
            SetCoalescableTimer(Some(CONTROLLER.get()), T_PERF, perf::EVERY_MS, None, 500);
        }
    }

    // --------------------------------------------------------------- eventos

    fn bar(&mut self, hwnd: HWND) -> Option<&mut Bar> {
        self.bars.iter_mut().find(|b| b.hwnd == hwnd)
    }

    fn handle(&mut self, ev: Ev) -> Result<()> {
        if self.grab_event(ev) || self.drag_event(ev)? || self.start_event(ev) || self.quick_event(ev)? {
            return Ok(());
        }
        // Las franjas de los bordes solo sirven para sacar lo que esconden
        if let Ev::Move(h, _) = ev {
            if let Some(lead) = self.edges.iter().find(|e| e.hwnd == h).map(|e| e.lead) {
                self.reveal(lead);
                return Ok(());
            }
        }
        match ev {
            Ev::Paint(h) => {
                if h == self.card.hwnd {
                    self.card.repaint();
                } else if let Some(bar) = self.bar(h) {
                    bar.mark_all();
                }
            }
            Ev::Move(h, at) if h == self.card.hwnd => {
                self.cancel(T_CARD_CLOSE);
                self.card.inside = self.card.is_open();
                if self.card_pressed == Some(card::VOLUME) {
                    self.set_volume(self.card.volume_at(at.x));
                    return Ok(());
                }
                if self.card.seek.is_some() {
                    self.point_seek(at.x);
                    return Ok(());
                }
                let hit = self.card.hit(at);
                self.card.point(hit);
                let over = self.card.close_hit(at).is_some();
                self.card.point_close(over);
            }
            Ev::Leave(h) if h == self.card.hwnd => {
                self.card.inside = false;
                if self.card_pressed == Some(card::VOLUME) || self.card.seek.is_some() {
                    return Ok(());
                }
                self.card.point(None);
                self.card.point_close(false);
                if self.card.shows_windows() {
                    self.later(T_CARD_CLOSE, CARD_DELAY_MS);
                } else if self.card.lingers() {
                    self.later(T_CARD_CLOSE, TRAY_CLOSE_MS);
                }
            }
            Ev::Down(h, button, at) if h == self.card.hwnd => {
                if self.card.shows(Kind::Media) {
                    let zone = self.card.hit(at).filter(|_| button == Button::Left);
                    self.card_pressed = zone;
                    if zone == Some(card::VOLUME) {
                        capture(h);
                        self.set_volume(self.card.volume_at(at.x));
                    } else if zone == Some(card::SEEK) && self.player.as_ref().is_some_and(|p| p.song.seekable()) {
                        capture(h);
                        self.point_seek(at.x);
                    }
                    return Ok(());
                }
                if let Some(id) = self.tray_hit(at) {
                    let twice = Duration::from_millis(unsafe { GetDoubleClickTime() } as u64);
                    let double = self.last_click.0 == id && self.last_click.1.elapsed() < twice;
                    let click = match button {
                        Button::Left if double => Click::LeftDouble,
                        Button::Left => Click::LeftDown,
                        Button::Middle => Click::MiddleDown,
                        Button::Right => Click::RightDown,
                    };
                    if button == Button::Left {
                        self.last_click = (if double { 0 } else { id }, Instant::now());
                        self.tray_click = click;
                        let corner = self.card.cells.iter().find(|c| c.tray == id).map_or([0.0; 2], |c| c.at);
                        self.hold(h, id, at, (corner[0], corner[1]));
                        return Ok(());
                    }
                    tray::click(id, click);
                }
            }
            Ev::Up(h, button, at) if h == self.card.hwnd && self.card.shows(Kind::Tray) => {
                if let Some(id) = self.tray_hit(at) {
                    if let Some(system) = tray::system(id).filter(|_| button == Button::Left) {
                        return self.open_system(system);
                    }
                    if let Some(icon) = tray::adopted(id) {
                        self.close_card();
                        match (button, &icon.target) {
                            (Button::Left, Some(target)) => shell_open(target),
                            (Button::Middle, _) => {}
                            _ => self.adopted_menu(h, &icon),
                        }
                        return Ok(());
                    }
                    if button == Button::Left {
                        tray::click(id, self.tray_click);
                    }
                    tray::click(id, match button {
                        Button::Left => Click::LeftUp,
                        Button::Middle => Click::MiddleUp,
                        Button::Right => Click::RightUp,
                    });
                }
            }
            Ev::Up(h, button, at) if h == self.card.hwnd && self.card.shows(Kind::Calendar) => {
                if let Some(zone) = self.card.hit(at).filter(|_| button == Button::Left) {
                    self.calendar_click(zone)?;
                }
            }
            Ev::Up(h, button, at) if h == self.card.hwnd && self.card.shows(Kind::Power) => {
                if let Some(row) = self.card.hit(at).filter(|_| button == Button::Left) {
                    self.power_click(row);
                }
            }
            Ev::Key(h, key, _, shift) if h == self.card.hwnd && self.card.shows(Kind::Power) => {
                self.power_key(VIRTUAL_KEY(key), shift);
            }
            Ev::Key(h, key, _, shift) if h == self.card.hwnd && self.card.shows(Kind::Calendar) => {
                self.calendar_key(VIRTUAL_KEY(key), shift)?;
            }
            Ev::Wheel(h, delta) if h == self.card.hwnd && self.card.shows(Kind::Calendar) => {
                self.turned += delta;
                let steps = self.turned / 120;
                if steps != 0 {
                    self.turned -= steps * 120;
                    // Hacia arriba, atrás en el tiempo
                    self.calendar.turn_by(-steps);
                    self.card.dirty = true;
                }
            }
            Ev::Inactive(h) => {
                // Al pulsar otra vez la flecha el foco no cambia: la cierra ese clic
                if h == self.card.hwnd && self.card.takes_keys() {
                    self.close_card();
                }
            }
            Ev::Escape(h) => {
                if h == self.card.hwnd && self.card.takes_keys() {
                    self.close_card();
                    self.give_focus_back();
                    self.dismiss();
                }
            }
            Ev::Tray => {
                if self.card.shows(Kind::Tray) {
                    self.open_card(self.card.bar, Kind::Tray)?;
                }
            }
            Ev::Adopt => tray::adopt(),
            Ev::StartKey => self.toggle_start(None)?,
            Ev::ExplorerKeyRetry => {
                if self.apply_win_e() {
                    self.explorer_tries += 1;
                    if let Some(&wait) = WINE_WAITS.get(self.explorer_tries) {
                        self.later(T_WINE, wait);
                    }
                }
            }
            Ev::ExplorerKey => {
                self.close_start(false);
                // Con la opción quitada, el atajo sigue siendo nuestro hasta que el Explorador
                // vuelva a arrancar: abre el suyo, como haría él
                if self.config.files && self.config.win_e && self.config.win_e26 {
                    open_files(&[], WINDOWS_HOME.into());
                } else {
                    make_way();
                    shell_open(&WINDOWS_HOME.into());
                }
            }
            Ev::Catalog => {
                let scale = self.bars.iter().map(|b| b.scale).fold(1.0, f32::max);
                self.read_catalog(scale);
            }
            Ev::CatalogNews => {
                while let Ok(news) = self.catalog_news.1.try_recv() {
                    let (changed, files) = news.unwrap_or_default();
                    self.start.news(&self.gfx, changed, files);
                }
            }
            Ev::Links => self.take_links(),
            Ev::Changed => {
                let mut new = self.config.clone();
                CHANGES.take().iter().for_each(|line| new.read(line));
                self.adopt(new)?;
            }
            Ev::Dropped => {
                let files = DROPPED.take();
                self.ask_links(move || LinkNews::Dropped(winlist::describe(files)));
            }
            Ev::Char(..) | Ev::Key(..) => {}
            // Los que se han escapado: se les vuelve a pedir, y al que no conteste se le adopta
            Ev::Recall => {
                if tray::recall() {
                    self.later(T_ADOPT, 700);
                }
            }
            Ev::Network => {
                if self.net.refresh() {
                    self.mark_item(NET);
                }
            }
            Ev::CaptureLost(_) => {
                if matches!(self.card_pressed, Some(card::VOLUME | card::SEEK)) {
                    self.card_pressed = None;
                    // Sin soltar no hay salto
                    self.card.dirty |= self.card.seek.take().is_some();
                }
            }
            Ev::Media => self.media_news(),
            Ev::Icons => {
                while let Ok(batch) = self.icon_news.1.try_recv() {
                    self.take_icons(batch);
                }
                self.sync();
                self.bars.iter_mut().for_each(Bar::mark_all);
            }
            Ev::PlayerGone => {
                self.player_shown = false;
                if self.card.shows(Kind::Media) {
                    self.close_card();
                }
                self.sync();
            }
            Ev::Progress => {
                // Solo con la tarjeta abierta, y calculado aquí
                if self.card.shows(Kind::Media) && self.player.as_ref().is_some_and(|p| p.song.playing) {
                    self.card.dirty = true;
                    self.later(T_PROGRESS, 1000);
                }
            }
            Ev::Up(h, button, at) if h == self.card.hwnd && self.card.shows(Kind::Media) => {
                let pressed = self.card_pressed.take();
                let seek = self.card.seek.take();
                if let (Some(part), Some(length)) = (seek, self.player.as_ref().map(|p| p.song.length)) {
                    self.seek(part as f64 * length);
                    self.card.hover = self.card.hit(at);
                }
                if pressed == Some(card::VOLUME) || seek.is_some() {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    if self.card.hit(at).is_none() {
                        self.later(T_CARD_CLOSE, TRAY_CLOSE_MS);
                    }
                } else if let Some(zone) = self.card.hit(at).filter(|z| button == Button::Left && pressed == Some(*z)) {
                    self.media_click(zone);
                }
            }
            Ev::Up(h, button, at) if h == self.card.hwnd => {
                // Botón de cerrar, o clic central como en Windows: cierra esa ventana
                let shut = match button {
                    Button::Left => self.card.close_hit(at),
                    Button::Middle => self.card.hit(at).filter(|_| self.card.shows_windows()),
                    _ => None,
                };
                if let Some(i) = shut.filter(|_| self.card.is_open()) {
                    let w = self.card.cells[i].hwnd;
                    unsafe {
                        let _ = PostMessageW(Some(w), WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0));
                    }
                    self.card.point_close(false);
                    return Ok(());
                }
                if button == Button::Left && self.card.is_open() {
                    let target = self.card.hit(at).map(|i| self.card.cells[i].hwnd);
                    if target.is_some() || self.card.kind == Some(Kind::Perf) {
                        self.close_card();
                    }
                    if let Some(target) = target {
                        self.bring(target);
                    }
                }
            }
            Ev::Move(h, at) => {
                if let Some(bar) = self.bar(h) {
                    // Si se está escondiendo no se la llama: se vuelve a sacar desde el borde
                    if bar.tucked() {
                        return Ok(());
                    }
                    (bar.inside, bar.reached, bar.linger) = (true, true, None);
                }
                self.point_play(h, Some(at));
                self.hover(h, Some(at))?;
            }
            Ev::Leave(h) => {
                if let Some(bar) = self.bar(h) {
                    bar.inside = false;
                    if bar.revealed.is_some() {
                        self.later(T_HIDE, HIDE_AGAIN_MS);
                    }
                }
                self.point_play(h, None);
                self.hover(h, None)?;
            }
            Ev::Down(h, button, at) => {
                let movable = self.config.floating && !self.config.locked;
                self.cancel(T_TIP);
                if let Some(bar) = self.bar(h) {
                    hide_tip(bar.tooltip, h);
                    bar.hover = bar.hit(at);
                    bar.pressed = bar.hover.map(|id| (id, button));
                    bar.set_flags();
                    let app = bar.hover.filter(|id| button == Button::Left && (*id >= FIRST_APP || *id == SOUND));
                    if let Some((id, x)) = bar.items.iter().find(|i| Some(i.id) == app).map(|i| (i.id, i.x)) {
                        let at = bar.local(at);
                        self.hold(h, id, at, (x, 0.0));
                    } else if let Some((x, y)) = bar.on_panel(at).filter(|_| movable && button == Button::Left) {
                        // Todo lo que no es un icono sirve para mover la isla
                        let corner = bar.shown.map_or(POINT::default(), |v| v.at);
                        let start = POINT { x: corner.x + at.x, y: corner.y + at.y };
                        let offset = (x - bar.shade, y - bar.shade);
                        self.grab = Some(Grab { hwnd: h, start, offset, active: false, pull: (0.0, 0.0), drop: (0.0, 0.0), frames: Vec::new() });
                        capture(h);
                    }
                }
            }
            Ev::Up(h, button, at) => {
                let Some(bar) = self.bar(h) else { return Ok(()) };
                let hit = bar.hit(at);
                let pressed = bar.pressed.take();
                bar.set_flags();
                if button == Button::Right {
                    self.close_card();
                    self.context_menu(h, hit)?;
                } else if let Some(id) = hit.filter(|id| pressed == Some((*id, button))) {
                    if id == MEDIA && button == Button::Left && self.over_play == Some(h) {
                        self.media_click(card::TOGGLE);
                        return Ok(());
                    }
                    let open = self.card.kind.filter(|_| self.card.is_open() && self.card.bar == h);
                    self.close_card();
                    match (id, button) {
                        (PERF, Button::Left) if open != Some(Kind::Perf) => self.open_card(h, Kind::Perf)?,
                        (MEDIA, Button::Left) if open != Some(Kind::Media) => self.open_card(h, Kind::Media)?,
                        (TRAY, Button::Left) if open != Some(Kind::Tray) => self.open_focused(h, Kind::Tray)?,
                        (CLOCK, Button::Left) if open != Some(Kind::Calendar) => self.open_focused(h, Kind::Calendar)?,
                        (POWER, Button::Left) if open != Some(Kind::Power) => self.open_focused(h, Kind::Power)?,
                        (QUICK | SOUND, Button::Left)
                            if (self.config.quick || id == SOUND)
                                && (open != Some(Kind::Quick) || !self.quick.opened_by(self.quick_from, id)) =>
                        {
                            let only = if id == SOUND { Only::Sound } else { Only::All };
                            self.open_quick(h, id, Tab::Settings, only)?
                        }
                        (QUICK | SOUND, Button::Left) if self.config.quick || id == SOUND => self.give_focus_back(),
                        (TRAY | CLOCK | POWER, Button::Left) => self.give_focus_back(),
                        (START, Button::Left) if self.config.start => return self.toggle_start(Some(h)),
                        _ => {}
                    }
                    self.click(id, button);
                }
            }
            Ev::Cover => {
                if !self.peeking {
                    taskbar::refit(&[front::current()]);
                }
                self.update_cover();
                self.update_fullscreen();
            }
            Ev::HideAgain => self.hide_again(),
            Ev::CardOpen => {
                let over = self.bars.iter().find_map(|b| Some((b.hwnd, b.hover.filter(|id| *id >= FIRST_APP)?)));
                if let Some((h, id)) = over {
                    self.open_card(h, Kind::Windows(id))?;
                }
            }
            Ev::CardClose => {
                let sliding = self.card_pressed == Some(card::VOLUME) || self.card.seek.is_some();
                if (self.card.shows_windows() || self.card.lingers()) && !self.card.inside && !sliding {
                    self.close_card();
                }
            }
            Ev::Perf => self.measure(),
            Ev::Screen(on) => self.screen_on = on,
            // Al ocultar su barra, el Explorador recalcula el espacio varias veces
            // seguidas: se corrige cuando se calma.
            Ev::WorkArea => self.later(T_AREA, 400),
            Ev::FixArea => {
                // Aquí ya se ha ido el vigilante de una barra anterior, que lo quitaría
                let _ = self.apply_win_e();
                if self.area_fixes.0.elapsed() > Duration::from_secs(30) {
                    self.area_fixes = (Instant::now(), 0);
                }
                self.area_fixes.1 += 1;
                if self.area_fixes.1 <= 8 {
                    self.fix_area();
                } else {
                    // Han sido demasiadas seguidas: se vuelve a mirar una vez cuando se calme
                    self.later(T_AREA, 31_000);
                }
            }
            Ev::Wheel(h, delta) => {
                let on_card = h == self.card.hwnd && self.card.shows(Kind::Media);
                match self.bar(h).and_then(|b| b.hover) {
                    Some(QUICK | SOUND) => tap(&[if delta > 0 { VK_VOLUME_UP } else { VK_VOLUME_DOWN }]),
                    Some(MEDIA) => self.turn_volume(delta),
                    _ if on_card && self.card.hover == Some(card::SEEK) => {
                        if let Some(now) = self.player.as_ref().map(|p| p.song.position()) {
                            self.seek(now + delta as f64 / 120.0 * SEEK_STEP);
                        }
                    }
                    _ if on_card => self.turn_volume(delta),
                    _ => {}
                }
            }
            Ev::Shell(code, hwnd) => self.shell_event(code, hwnd),
            Ev::RescanSoon => self.later(T_RESCAN, 40),
            Ev::Rescan => {
                self.watch_pinned();
                self.model.rescan();
                self.sync();
                self.update_cover();
                self.update_fullscreen();
                self.refresh_card()?;
            }
            Ev::Clock => {
                if self.update_clock() {
                    self.mark_status();
                }
            }
            Ev::Power => {
                let text = battery_text();
                if text != self.battery {
                    self.battery = text;
                    self.sync();
                    self.mark_status();
                }
            }
            Ev::Settings => self.reload_settings(),
            Ev::DisplayChanged => self.later(T_REBUILD, 300),
            Ev::Rebuild => {
                self.rebuild()?;
                if !self.peeking {
                    taskbar::hide_all();
                }
                // Algunas aplicaciones habrán contestado solo al Explorador nuevo
                if std::mem::take(&mut self.announce_tray) {
                    tray::raise();
                    tray::announce();
                    self.later(T_ADOPT, 3000);
                }
            }
            // Otros programas también mandan este aviso
            Ev::ExplorerRestarted if self.original.is_some() && taskbar::primary() == self.original => {}
            Ev::ExplorerRestarted => {
                // El Explorador nuevo puede haber soltado Win+E, o haberlo recuperado
                self.retry_win_e();
                self.take_over();
                tray::raise();
                self.announce_tray = true;
                self.later(T_REBUILD, 500);
            }
            Ev::TrayShown => {
                if !self.peeking {
                    taskbar::hide_all();
                }
            }
            Ev::PeekEnd => self.set_peek(false),
            Ev::Tip => self.show_tip(),
            Ev::Quick => self.quick_news()?,
            Ev::AskNotices => self.ask_notices(),
            Ev::Notices(count) => self.set_notices(count),
            Ev::Sound(other) => {
                if let Some(ear) = self.ear.as_mut().filter(|_| other) {
                    ear.follow();
                }
                self.hear();
            }
            Ev::Quit => {
                front::finish();
                self.quit = true;
            }
        }
        Ok(())
    }

    /// Ilumina el botón de reproducir cuando el ratón está sobre él.
    fn point_play(&mut self, hwnd: HWND, at: Option<POINT>) {
        let over = self.bars.iter().find(|b| b.hwnd == hwnd).zip(at).is_some_and(|(bar, at)| {
            let x = bar.local(at).x as f32;
            bar.hit(at) == Some(MEDIA)
                && bar
                    .items
                    .iter()
                    .find(|i| i.id == MEDIA)
                    .is_some_and(|i| x >= i.to_x + i.to_w - PLAY * bar.scale)
        });
        let over = over.then_some(hwnd);
        if over != self.over_play {
            self.over_play = over;
            self.mark_item(MEDIA);
        }
    }

    fn tray_hit(&self, at: POINT) -> Option<u32> {
        if !self.card.shows(Kind::Tray) {
            return None;
        }
        self.card.hit(at).map(|i| self.card.cells[i].tray)
    }

    fn give_focus_back(&self) {
        unsafe {
            if front::current() == self.card.hwnd {
                let _ = SetForegroundWindow(self.before_tray);
            }
        }
    }

    fn shell_event(&mut self, code: u32, hwnd: HWND) {
        match code {
            SHELL_FLASH => {
                if hwnd != self.active {
                    if let Some(app) = self.model.owner_of(hwnd) {
                        app.attention = true;
                        self.sync();
                    }
                }
            }
            SHELL_FULLSCREEN_ENTER | SHELL_FULLSCREEN_EXIT => self.update_fullscreen(),
            _ => match code & !SHELL_HIGHBIT {
                HSHELL_WINDOWACTIVATED => {
                    if cfg!(feature = "prueba") {
                        front::pretend(hwnd);
                    }
                    self.set_active();
                    self.later(T_RESCAN, 40);
                }
                HSHELL_WINDOWCREATED | HSHELL_WINDOWDESTROYED => self.later(T_RESCAN, 40),
                _ => {}
            },
        }
    }

    fn set_active(&mut self) {
        let front = front::current();
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(front, Some(&mut pid)) };
        if pid == std::process::id() {
            return;
        }
        self.watch_front();
        tray::raise();
        if front != self.active && self.card.is_open() && !self.card.inside {
            self.close_card();
        }
        if front != self.active {
            self.close_start(false);
        }
        self.active = front;
        let monitor = unsafe { MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST) };
        front::changed(front, self.bars.iter().find(|b| b.monitor == monitor).and_then(|b| b.fullscreen));
        if let Some(app) = self.model.owner_of(front) {
            app.attention = false;
        }
        self.sync();
        self.update_fullscreen();
    }

    fn reload_settings(&mut self) {
        let light = self.config.theme.is_light();
        let new_accent = accent();
        // El desplegable sigue a Windows aunque la barra tenga un tema fijo
        if self.card.shows(Kind::Tray) {
            self.card.dirty = true;
        }
        if light != self.light {
            self.light = light;
            style_menus(light);
            for bar in &self.bars {
                style_tooltip(bar.tooltip, light);
            }
        }
        // Transparencia y alto contraste se cambian en Windows con la barra abierta
        let system = System::read();
        if new_accent != self.accent || system != self.system {
            (self.accent, self.system) = (new_accent, system);
            self.restyle();
        }
        self.animate = animations_enabled();
        for bar in &mut self.bars {
            bar.zoom = bar.floating() && self.animate;
        }
        if centered() != self.centered {
            self.centered = !self.centered;
            self.sync();
        }
    }

    fn hover(&mut self, hwnd: HWND, at: Option<POINT>) -> Result<()> {
        let Some(bar) = self.bar(hwnd) else { return Ok(()) };
        let hit = at.and_then(|at| bar.hit(at));
        if at.is_none() {
            bar.pressed = None;
        }
        if hit == bar.hover {
            return Ok(());
        }
        bar.hover = hit;
        bar.set_flags();
        let tooltip = bar.tooltip;
        let text = match hit {
            None => String::new(),
            Some(START) => "Inicio".into(),
            Some(QUICK) if self.config.quick => match self.notices {
                0 => "Ajustes rápidos y notificaciones (rueda: volumen)".into(),
                1 => "Ajustes rápidos · 1 notificación (rueda: volumen)".into(),
                n => format!("Ajustes rápidos · {n} notificaciones (rueda: volumen)"),
            },
            Some(QUICK) => "Configuración rápida (rueda: volumen)".into(),
            Some(SOUND) => "Volumen de cada programa (rueda: volumen general)".into(),
            Some(CLOCK) => "Calendario".into(),
            Some(POWER) => "Encendido".into(),
            Some(TRAY) => "Aplicaciones en segundo plano".into(),
            Some(NET) => self.net.describe().into(),
            Some(MEDIA) => self.player.as_ref().map(|p| {
                let parts = [p.song.title.to_string(), p.song.artist.to_string(), p.name.clone()];
                parts.into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ")
            }).unwrap_or_default(),
            Some(PERF) => "Rendimiento: pulsa para ver el historial".into(),
            // La vista previa ya dice qué es
            Some(id) if self.config.previews && self.model.get(id).is_some_and(|a| !a.windows.is_empty()) => String::new(),
            Some(id) => self.model.get(id).map(|a| match a.windows.as_slice() {
                [] => a.name.clone(),
                [one] => winlist::title(*one),
                many => format!("{} ({} ventanas)", a.name, many.len()),
            }).unwrap_or_default(),
        };
        // De un icono a otro no se vuelve a esperar
        let wait = if unsafe { IsWindowVisible(tooltip) }.as_bool() { TIP_AGAIN_MS } else { TIP_MS };
        set_tooltip(tooltip, hwnd, &text);
        if text.is_empty() {
            self.cancel(T_TIP);
        } else {
            self.later(T_TIP, wait);
        }
        self.card_follows(hwnd, hit)
    }

    /// El texto de ayuda de lo que está bajo el ratón, junto a la isla y por el lado con sitio:
    /// nunca encima de ella ni fuera de la pantalla.
    fn show_tip(&self) {
        if self.card.is_open() || self.start.is_open() {
            return;
        }
        let Some((bar, id)) = self.bars.iter().find_map(|b| Some((b, b.hover.filter(|_| b.visible && !b.tucked())?))) else { return };
        let Some(item) = bar.items.iter().find(|i| i.id == id) else { return };
        let zone = bar.zone();
        let center = zone.left as f32 - bar.shade + item.to_x + item.to_w / 2.0;
        let mut text = [0u16];
        let info = tool_info(bar.hwnd, &mut text);
        let put = |x: i32, y: i32| unsafe {
            SendMessageW(bar.tooltip, TTM_TRACKPOSITION, None, Some(LPARAM((y as u16 as isize) << 16 | x as u16 as isize)));
        };
        // Hasta que no sale no se sabe cuánto mide: se le hace salir donde no se vea
        put(-30_000, -30_000);
        let mut r = RECT::default();
        unsafe {
            SendMessageW(bar.tooltip, TTM_TRACKACTIVATE, Some(WPARAM(1)), Some(LPARAM(&info as *const _ as isize)));
            let _ = GetWindowRect(bar.tooltip, &mut r);
        }
        let size = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
        let (x, y, _) = card::locate(size, center, &zone, bar.flipped, &bar.area, bar.scale);
        put(x as i32, y as i32);
    }

    fn click(&mut self, id: u32, button: Button) {
        match (id, button) {
            (START, Button::Left) => tap(&[VK_LWIN]),
            (QUICK, Button::Left) if !self.config.quick => tap(&[VK_LWIN, VK_A]),
            (NET, Button::Left) => shell_open(&HSTRING::from("ms-settings:network-status")),
            (START | QUICK | CLOCK | PERF | TRAY | NET | MEDIA | POWER | SOUND, _) => {}
            (_, Button::Middle) => self.launch(id),
            _ => {
                self.model.rescan();
                let Some(app) = self.model.get(id) else { return };
                let active = unsafe { GetAncestor(self.active, GA_ROOTOWNER) };
                // Al llamar las islas sobre un juego consta como activo, pero delante estamos nosotros
                // Una minimizada puede constar como activa (el aviso de administrador en espera):
                // pulsar la trae, no la vuelve a minimizar
                let is_active = self.summoned.is_none()
                    && app.windows.iter().any(|h| (*h == self.active || *h == active) && !unsafe { IsIconic(*h) }.as_bool());
                match press(&app.windows, is_active) {
                    Press::Launch => self.launch(id),
                    Press::Minimize(one) => unsafe {
                        let _ = ShowWindowAsync(one, SW_MINIMIZE);
                    },
                    Press::Show(one) => self.bring(one),
                }
            }
        }
    }

    /// Trae una ventana al frente. Si es la que ocupa la pantalla entera, sobran las islas.
    fn bring(&mut self, hwnd: HWND) {
        activate(hwnd);
        if self.bars.iter().any(|b| b.fullscreen == Some(hwnd)) {
            self.dismiss();
        }
    }

    /// Abre la aplicación, o una ventana nueva si ya está abierta.
    fn launch(&self, id: u32) {
        let Some(app) = self.model.get(id) else { return };
        let target = if let Some(link) = &app.pinned {
            HSTRING::from(link.as_path())
        } else {
            HSTRING::from(winlist::target_of(&app.key).as_path())
        };
        if app.key.is_settings() {
            open_settings();
        } else if app.key.is_files() {
            open_files(&[], "explorer.exe".into());
        } else if self.config.files && app.key.is_explorer() {
            open_files(&[], target);
        } else {
            shell_open(&target);
        }
    }

    /// Lo intenta ahora y, si aún no está libre, otra vez más tarde.
    fn retry_win_e(&mut self) {
        self.explorer_tries = 0;
        if self.apply_win_e() {
            self.later(T_WINE, WINE_WAITS[0]);
        }
    }

    /// Devuelve si queremos Win+E y no lo tenemos.
    fn apply_win_e(&mut self) -> bool {
        let on = self.config.files && self.config.win_e;
        wine::apply(on);
        // Sin arrancar con Windows, al volver a iniciar sesión no habría quien lo atendiera
        let on_key = on && self.config.win_e26 && startup::enabled();
        if on_key {
            wine::claim();
        } else {
            wine::release();
        }
        if cfg!(feature = "prueba") {
            return false;
        }
        // Si la atendía el vigilante de antes, que la suelte
        wine::dismiss_keeper();
        if !on_key && wine::explorer_back() {
            wine::forget();
        }
        let wanted = on_key || wine::noted();
        let hwnd = Some(CONTROLLER.get());
        if wanted && !self.explorer_key {
            // Falla mientras sea del Explorador o de otro programa: se vuelve a intentar
            let key = unsafe { RegisterHotKey(hwnd, EXPLORER_KEY, MOD_WIN | MOD_NOREPEAT, u32::from(b'E')) };
            self.explorer_key = key.is_ok();
        } else if !wanted && self.explorer_key {
            unsafe {
                let _ = UnregisterHotKey(hwnd, EXPLORER_KEY);
            }
            self.explorer_key = false;
        }
        wanted && !self.explorer_key
    }

    fn mark_status(&mut self) {
        for bar in self.bars.iter_mut().filter(|b| !b.tucked()) {
            let from = bar.items.iter().filter(|i| i.id == QUICK || i.id == CLOCK).map(|i| i.x).fold(f32::MAX, f32::min);
            if from < f32::MAX {
                bar.mark(from, bar.shade + bar.w);
            }
        }
    }

    /// Actualiza los textos y programa el siguiente cambio de minuto.
    fn update_clock(&mut self) -> bool {
        let now = unsafe { GetLocalTime() };
        let wait = 60_000 - (now.wSecond as u32 * 1000 + now.wMilliseconds as u32).min(59_999) + 20;
        self.later(T_CLOCK, wait);
        let mut buf = [0u16; 80];
        let n = unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, None, PCWSTR::null(), Some(&mut buf)) };
        let time = HSTRING::from_wide(&buf[..(n - 1).max(0) as usize]);
        let today = calendar::Date::now();
        if today != self.calendar.today {
            self.calendar.today = today;
            self.card.dirty |= self.card.shows(Kind::Calendar);
        }
        let date = HSTRING::from(today.short());
        let changed = time != self.time || date != self.date;
        (self.time, self.date) = (time, date);
        changed
    }

    // ----------------------------------------------------------------- menús

    /// Clic derecho en un icono que solo atiende a la barra original.
    fn adopted_menu(&mut self, card: HWND, icon: &tray::Adopted) {
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let name = icon.name.replace('&', "&&");
            match icon.target {
                Some(_) => {
                    let _ = AppendMenuW(menu, MF_STRING, 1, &HSTRING::from(format!("Abrir {name}")));
                }
                None => {
                    let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 3, &HSTRING::from(name));
                }
            }
            let _ = AppendMenuW(menu, MF_STRING, 2, w!("Ver su menú en la barra original (15 segundos)"));
            let mut r = RECT::default();
            let _ = GetWindowRect(card, &mut r);
            show_menu(menu, r.bottom, false)
        };
        match chosen {
            1 => icon.target.iter().for_each(shell_open),
            2 => self.set_peek(true),
            _ => {}
        }
    }

    /// Pasa a esas opciones y rehace solo lo que toca cada una.
    fn adopt(&mut self, new: Config) -> Result<()> {
        if new == self.config {
            return Ok(());
        }
        new.save();
        let old = std::mem::replace(&mut self.config, new);
        let new = &self.config;
        let services = (old.tray, old.network, old.speed, old.player) != (new.tray, new.network, new.speed, new.player);
        let power = old.power != new.power;
        let sound = old.sound != new.sound;
        let rebuild = (&old.screen, old.floating, old.islands, old.small) != (&new.screen, new.floating, new.islands, new.small);
        let sync = services || power || sound || old.monitor != new.monitor || old.docked != new.docked;
        let hide = old.autohide != new.autohide;
        let area = hide || old.docked != new.docked;
        let start = old.start != new.start;
        let key = start || old.games != new.games;
        let files = old.files != new.files;
        let win_e = files || (old.win_e, old.win_e26) != (new.win_e, new.win_e26);
        let quick = old.quick != new.quick;

        let restyle = old.look != new.look;
        if old.theme != new.theme {
            self.reload_settings();
        }
        if restyle {
            self.restyle();
        }
        if start || power {
            self.close_start(false);
        }
        if services {
            self.apply_services();
        }
        if sound {
            self.sound = self.config.sound;
            self.hear();
        }
        if rebuild {
            self.rebuild()?;
        } else if sync {
            self.sync();
            self.bars.iter_mut().for_each(Bar::mark_all);
        }
        if sound && self.card.shows(Kind::Tray) {
            self.open_card(self.card.bar, Kind::Tray)?;
        }
        if hide {
            self.watch_front();
        }
        if area {
            self.fix_area();
            self.update_cover();
        }
        if key {
            self.update_key();
        }
        if files {
            self.model.own_files = self.config.files;
            self.later(T_RESCAN, 0);
        }
        if win_e {
            self.retry_win_e();
        }
        if quick {
            self.mark_item(QUICK);
            self.ask_notices();
        }
        Ok(())
    }

    fn context_menu(&mut self, hwnd: HWND, hit: Option<u32>) -> Result<()> {
        const NEW: usize = 1;
        const CLOSE: usize = 2;
        const TASKMGR: usize = 3;
        const PEEK: usize = 4;
        const QUIT: usize = 5;
        const PIN: usize = 6;
        const ADD: usize = 7;
        const RESET: usize = 8;
        const SETTINGS: usize = 9;
        const WINDOW: usize = 100;

        let app = hit.and_then(|id| self.model.get(id));
        let pinned = app.is_some_and(|a| a.pinned.is_some());
        // Un programa de Java o de Python no se vuelve a abrir solo con su intérprete
        let can_pin = app.is_some_and(|a| {
            (!a.key.is_runtime() || a.key.is_files()) && !(a.key.aumid.is_empty() && a.key.exe.is_empty())
        });
        let windows: Vec<HWND> = app.map(|a| a.windows.clone()).unwrap_or_default();
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return Ok(()) };
            let add = |menu: HMENU, id: usize, text: &str, checked: bool| {
                let flags = if checked { MF_STRING | MF_CHECKED } else { MF_STRING };
                let _ = AppendMenuW(menu, flags, id, &HSTRING::from(text));
            };
            let line = |menu: HMENU| {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            };
            if app.is_some() {
                for (i, w) in windows.iter().take(30).enumerate() {
                    let mut text: String = winlist::title(*w).replace('&', "&&");
                    if text.chars().count() > 60 {
                        text = text.chars().take(59).chain(Some('…')).collect();
                    }
                    add(menu, WINDOW + i, &text, false);
                }
                if !windows.is_empty() {
                    line(menu);
                }
                add(menu, NEW, if windows.is_empty() { "Abrir" } else { "Abrir otra ventana" }, false);
                match windows.len() {
                    0 => {}
                    1 => add(menu, CLOSE, "Cerrar", false),
                    _ => add(menu, CLOSE, "Cerrar todas las ventanas", false),
                }
                if pinned || can_pin {
                    line(menu);
                    add(menu, PIN, if pinned { "Quitar de la barra de tareas" } else { "Anclar a la barra de tareas" }, false);
                }
            } else {
                add(menu, ADD, "Añadir aplicación o acceso directo…", false);
                line(menu);
                add(menu, SETTINGS, "Configuración de BetterTask…", false);
                if self.config.floating {
                    let moved = self.bars.iter().find(|b| b.hwnd == hwnd).is_some_and(|b| self.places.iter().any(|p| *p.monitor == *b.key));
                    let flags = if moved { MF_STRING } else { MF_STRING | MF_GRAYED };
                    let _ = AppendMenuW(menu, flags, RESET, w!("Restablecer posición"));
                }
                line(menu);
                add(menu, TASKMGR, "Administrador de tareas", false);
                add(menu, PEEK, "Ver la barra original 15 segundos", false);
                line(menu);
                add(menu, QUIT, "Salir y recuperar la barra original", false);
            }

            let (zone, down) = self.bars.iter().find(|b| b.hwnd == hwnd).map(|b| (b.zone(), b.flipped)).unwrap_or_default();
            show_menu(menu, if down { zone.bottom + 4 } else { zone.top - 4 }, down)
        };
        if let Some(bar) = self.bar(hwnd) {
            bar.inside = false;
        }
        self.hover(hwnd, None)?;
        // El menú sale fuera de la isla: al elegir en él, el ratón ya no está en ella. Si se ha
        // quitado o cerrado algo, se queda un momento por si se quiere seguir
        if matches!(chosen, PIN | CLOSE) {
            if let Some(bar) = self.bar(hwnd).filter(|b| b.revealed.is_some()) {
                bar.linger = Some(Instant::now() + LINGER);
            }
        }
        self.later(T_HIDE, HIDE_AGAIN_MS);

        match chosen {
            NEW => {
                if let Some(id) = hit {
                    self.launch(id);
                }
            }
            CLOSE => {
                for w in windows {
                    unsafe {
                        let _ = PostMessageW(Some(w), WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0));
                    }
                }
            }
            PIN => {
                let app = hit.and_then(|id| self.model.get(id)).map(|a| (a.key.clone(), a.name.clone()));
                match app {
                    Some((key, _)) if pinned => self.unpin(&key),
                    Some((key, name)) => {
                        let link = Link { path: winlist::target_of(&key), name, key, args: String::new() };
                        // De la ventana solo se sabe el archivo: el nombre bueno lo dice el programa
                        self.ask_links(move || {
                            let exe = link.path.to_string_lossy().into_owned();
                            let named = winlist::describe(vec![exe]).and_then(|l| l.into_iter().next());
                            LinkNews::Dropped(Some(vec![Link { name: named.map_or(link.name, |n| n.name), ..link }]))
                        });
                    }
                    None => {}
                }
            }
            ADD => self.choose_app(),
            SETTINGS => open_settings(),
            RESET => self.reset_places(hwnd),
            TASKMGR => shell_open(&HSTRING::from("taskmgr.exe")),
            PEEK => self.set_peek(true),
            QUIT => self.quit = true,
            n if n >= WINDOW => {
                if let Some(w) = windows.get(n - WINDOW) {
                    activate(*w);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

// ------------------------------------------------------------------- auxiliares

/// Espera al siguiente fotograma del compositor, con un tope de unos 180 por
/// segundo: por encima no se nota y a 360 Hz se gastaría el doble.
fn wait_frame(started: Instant) {
    // Entre uno y dos fotogramas a 360 Hz: cerca de un límite, unos durarían dos y otros tres
    const MIN: Duration = Duration::from_micros(4_200);
    loop {
        if unsafe { DwmFlush() }.is_err() {
            std::thread::sleep(Duration::from_millis(8));
        }
        if started.elapsed() >= MIN {
            return;
        }
    }
}

/// Monitores en los que se pone barra: los que diga la opción, o uno solo en la versión de
/// prueba si no se le pide lo contrario.
fn chosen(every: &[Screen], wanted: &str) -> Vec<usize> {
    if cfg!(feature = "prueba") {
        let asked = std::env::var("BETTERTASK_MONITOR").ok();
        if asked.as_deref() != Some("todos") {
            let asked = asked.and_then(|n| n.parse().ok());
            let one = asked.unwrap_or(usize::MAX).min(every.len().saturating_sub(1));
            return (0..every.len()).filter(|i| *i == one).collect();
        }
    }
    screens::choose(&every.iter().map(|s| (s.key.as_str(), s.primary)).collect::<Vec<_>>(), wanted)
}

/// Ventana con transparencia, sin foco y por encima de las demás. Nace oculta.
fn layer(title: PCWSTR, area: &RECT) -> Result<HWND> {
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            BAR_CLASS, title, WS_POPUP, area.left, area.top, 1, 1, None, None, None, None,
        )?;
        let on = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_EXCLUDED_FROM_PEEK, &on as *const _ as *const _, 4);
        Ok(hwnd)
    }
}

fn show_on_top(hwnd: HWND) {
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
    }
}

/// Deja pasar el ratón a lo que haya debajo.
fn click_through(hwnd: HWND, on: bool) {
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let bit = WS_EX_TRANSPARENT.0 as isize;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, if on { style | bit } else { style & !bit });
    }
}

/// Si el punto está en la zona o a menos de `margin` píxeles.
fn near(r: &RECT, at: POINT, margin: f32) -> bool {
    let m = margin as i32;
    at.x >= r.left - m && at.x < r.right + m && at.y >= r.top - m && at.y < r.bottom + m
}

fn mouse() -> POINT {
    if cfg!(feature = "prueba") {
        return FAKE_MOUSE.get();
    }
    let mut at = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut at);
    }
    at
}

/// Solo en la versión de prueba: cuánto tarda el hilo en cada fotograma, sin contar la espera.
#[derive(Default)]
struct Trace {
    cause: String,
    begin: Option<Instant>,
    woke: Option<Instant>,
    work: Vec<f32>,
    first: f32,
    ends: Vec<f32>,
}

impl Trace {
    fn wake(&mut self, moving: bool) {
        self.woke = (moving && cfg!(feature = "prueba")).then(Instant::now);
    }

    fn event(&mut self, ev: Ev) {
        if cfg!(feature = "prueba") {
            self.woke.get_or_insert_with(Instant::now);
            if self.begin.is_none() {
                self.begin = Some(Instant::now());
                self.cause.clear();
            }
            if !matches!(ev, Ev::Move(..) | Ev::Leave(..)) || self.cause.is_empty() {
                let name = format!("{ev:?}");
                self.cause = name.split('(').next().unwrap_or_default().to_string();
            }
        }
    }

    fn frame(&mut self, moving: bool) {
        if cfg!(not(feature = "prueba")) {
            return;
        }
        let begin = *self.begin.get_or_insert_with(Instant::now);
        let since = |t: Instant| t.elapsed().as_secs_f32() * 1000.0;
        // En los fotogramas sin sucesos cuenta desde que acabó la espera
        self.work.push(self.woke.map_or(0.0, since));
        self.ends.push(since(begin));
        if self.work.len() == 1 {
            self.first = since(begin);
        }
        if moving {
            return;
        }
        if let Some(path) = crate::comun::util::beside_exe("medidas.txt").filter(|_| self.first > 2.0 || self.work.len() > 1) {
            let mut gaps: Vec<f32> = self.ends.windows(2).map(|w| w[1] - w[0]).collect();
            gaps.sort_by(f32::total_cmp);
            let peak = self.work.iter().copied().fold(0.0, f32::max);
            let gap = |p: f32| gaps.get((gaps.len().saturating_sub(1) as f32 * p) as usize).copied().unwrap_or(0.0);
            let line = format!(
                "{} primero {:.1} total {:.1} fotogramas {} mediana {:.2} p95 {:.2} peor {:.2} trabajo {:.2}\n",
                self.cause, self.first, since(begin), self.work.len(), gap(0.5), gap(0.95), gap(1.0), peak,
            );
            use std::io::Write;
            if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                let _ = file.write_all(line.as_bytes());
            }
        }
        (self.begin, self.work, self.ends) = (None, Vec::new(), Vec::new());
    }
}

/// Solo en la versión de prueba: apunta cómo de fluido ha ido el arrastre.
fn log_frames(frames: &[f32]) {
    let Some(path) = crate::comun::util::beside_exe("fluidez.txt").filter(|_| frames.len() > 2) else { return };
    let mut sorted = frames[1..].to_vec();
    sorted.sort_by(f32::total_cmp);
    let at = |p: f32| sorted[((sorted.len() - 1) as f32 * p) as usize];
    let late = sorted.iter().filter(|f| **f > at(0.5) * 1.5).count();
    let mean = sorted.iter().sum::<f32>() / sorted.len() as f32;
    let _ = std::fs::write(path, format!(
        "fotogramas {} media {mean:.2} ms mediana {:.2} p99 {:.2} peor {:.2} tardíos {late}\n",
        sorted.len(), at(0.5), at(0.99), at(1.0),
    ));
}

/// Sigue recibiendo el ratón aunque salga de la ventana, hasta que se suelte.
fn capture(hwnd: HWND) {
    // Con un ratón simulado no hay botón pulsado que seguir
    if cfg!(not(feature = "prueba")) {
        unsafe {
            SetCapture(hwnd);
        }
    }
}

/// Si se ven las islas de una pantalla.
fn shows(fullscreen: bool, summoned: bool, peeking: bool) -> bool {
    !peeking && (!fullscreen || summoned)
}

/// Lo que hace el clic en una aplicación.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Press {
    Launch,
    Minimize(HWND),
    Show(HWND),
}

/// `windows` va de delante a atrás.
fn press(windows: &[HWND], active: bool) -> Press {
    match (windows, active) {
        ([], _) => Press::Launch,
        ([one], true) => Press::Minimize(*one),
        // La última en orden Z: pulsando varias veces se recorren todas
        ([.., oldest], true) => Press::Show(*oldest),
        ([recent, ..], false) => Press::Show(*recent),
    }
}

/// Clase de la ventana que deja Windows en la barra cuando un aviso de administrador espera.
const UAC_WAITING: &str = "$$$Secure UAP Dummy Window Class For Interim Dialog";

fn activate(hwnd: HWND) {
    if cfg!(feature = "prueba") {
        note(&format!("activar {}", winlist::title(hwnd)));
        // El escritorio de pruebas no deja cambiar la ventana en uso: se imita lo que haría Windows
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            front::raise(hwnd);
            let _ = PostMessageW(Some(CONTROLLER.get()), SHELL_MSG.get(), WPARAM(HSHELL_WINDOWACTIVATED as usize), LPARAM(hwnd.0 as isize));
        }
        return;
    }
    unsafe {
        // El aviso de administrador en espera es de un proceso del sistema: Windows no deja
        // restaurarlo desde fuera, y en primer plano pero minimizado no se abre. Así sí
        if IsIconic(hwnd).as_bool() && (crate::comun::util::class_name(hwnd) == UAC_WAITING || !ShowWindowAsync(hwnd, SW_RESTORE).as_bool()) {
            // Lo mismo que lo abrió en el PC de la persona: primero en primer plano, y luego
            // cambiar a ella, que sí la restaura
            front::nudge();
            let _ = SetForegroundWindow(hwnd);
            SwitchToThisWindow(hwnd, true);
            return;
        }
        if front::bring(hwnd) {
            SetTimer(Some(CONTROLLER.get()), T_FRONT, front::WAIT_MS, None);
        }
    }
}

/// Con el menú de Windows abierto, un programa nuevo saldría detrás de él: se cierra antes.
fn make_way() {
    if front::windows_menu() {
        front::take(CONTROLLER.get());
    }
}

/// Pulsa una combinación de teclas y la suelta en orden inverso.
fn tap(keys: &[VIRTUAL_KEY]) {
    if cfg!(feature = "prueba") {
        return note(&format!("teclas {:?}", keys.iter().map(|k| k.0).collect::<Vec<_>>()));
    }
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                dwExtraInfo: winkey::OURS,
                ..Default::default()
            },
        },
    };
    let inputs: Vec<INPUT> =
        keys.iter().map(|k| key(*k, false)).chain(keys.iter().rev().map(|k| key(*k, true))).collect();
    unsafe {
        SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

/// Enseña un menú centrado en el ratón, por encima de `edge` o por debajo, y lo destruye.
unsafe fn show_menu(menu: HMENU, edge: i32, below: bool) -> usize {
    if cfg!(feature = "prueba") {
        return pick(menu, TPM_LEFTALIGN, POINT::default(), CONTROLLER.get());
    }
    let previous = front::current();
    let mut at = POINT::default();
    let _ = GetCursorPos(&mut at);
    let controller = CONTROLLER.get();
    // Sin esto el menú no se cierra al pulsar fuera
    let menu_open = front::windows_menu();
    front::take(controller);
    let flags = TPM_CENTERALIGN | if below { TPM_TOPALIGN } else { TPM_BOTTOMALIGN };
    let chosen = pick(menu, flags, POINT { x: at.x, y: edge }, controller);
    let _ = DestroyMenu(menu);
    // El menú de Windows ya se ha cerrado: no se vuelve a él
    if front::current() == controller && !menu_open {
        let _ = SetForegroundWindow(previous);
    }
    chosen
}

/// Deja elegir en un menú. La versión de prueba no lo enseña: apunta sus opciones y lee la
/// respuesta de un archivo.
unsafe fn pick(menu: HMENU, flags: TRACK_POPUP_MENU_FLAGS, at: POINT, owner: HWND) -> usize {
    if cfg!(feature = "prueba") {
        let texts = (0..GetMenuItemCount(Some(menu))).map(|i| {
            let mut buf = [0u16; 100];
            let n = GetMenuStringW(menu, i as u32, Some(&mut buf), MF_BYPOSITION).max(0) as usize;
            let text = String::from_utf16_lossy(&buf[..n]);
            let inner = GetSubMenu(menu, i);
            if inner.is_invalid() {
                return format!("{} {text}", GetMenuItemID(menu, i));
            }
            let inner = (0..GetMenuItemCount(Some(inner))).map(|j| {
                let mut buf = [0u16; 100];
                let n = GetMenuStringW(inner, j as u32, Some(&mut buf), MF_BYPOSITION).max(0) as usize;
                let on = GetMenuState(inner, j as u32, MF_BYPOSITION) & MF_CHECKED.0 != 0;
                format!("{}{} {}", if on { "*" } else { "" }, GetMenuItemID(inner, j), String::from_utf16_lossy(&buf[..n]))
            });
            format!("{text} [{}]", inner.collect::<Vec<_>>().join(", "))
        });
        note(&format!("menú: {}", texts.collect::<Vec<_>>().join(" / ")));
        let asked = crate::comun::util::beside_exe("elige.txt").and_then(|p| std::fs::read_to_string(p).ok());
        return asked.and_then(|t| t.trim().parse().ok()).unwrap_or(0);
    }
    let flags = flags | TPM_RETURNCMD | TPM_NONOTIFY;
    TrackPopupMenuEx(menu, flags.0, at.x, at.y, owner, None).0 as usize
}

/// Solo en la versión de prueba: apunta lo que habría hecho en vez de hacerlo.
pub(crate) fn note(line: &str) {
    if cfg!(feature = "prueba") {
        if let Some(path) = crate::comun::util::beside_exe("accion.txt") {
            let old = std::fs::read_to_string(&path).unwrap_or_default();
            let _ = std::fs::write(path, format!("{old}{line}\n"));
        }
    }
}

/// Texto para una dirección: solo letras y números sencillos quedan como están.
fn percent(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Abre nuestro explorador en otro proceso, con `args` detrás de `--archivos`. Si no arranca,
/// `instead` con Windows.
fn open_files(args: &[&str], instead: HSTRING) {
    if cfg!(feature = "prueba") {
        return note(&format!("archivos {}", if args.is_empty() { "inicio".into() } else { args.join(" ") }));
    }
    make_way();
    let child = std::env::current_exe().and_then(|exe| Command::new(exe).arg("--archivos").args(args).spawn());
    let mut child = match child {
        Ok(child) => child,
        Err(e) => {
            log(&format!("no se ha podido abrir el explorador propio, se abre el de Windows: {e}"));
            return shell_open(&instead);
        }
    };
    unsafe {
        let _ = AllowSetForegroundWindow(child.id());
    }
    // Si no puede abrirse, termina enseguida y con error; pasado ese rato ya no se le espera
    std::thread::spawn(move || {
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(100));
            if let Ok(Some(end)) = child.try_wait() {
                if !end.success() {
                    log(&format!("el explorador propio ha fallado al abrirse, se abre el de Windows: {end}"));
                    unsafe {
                        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                    }
                    shell_open(&instead);
                }
                return;
            }
        }
    });
}

/// La ventana de configuración, en otro proceso. Si ya está abierta, él mismo la trae delante.
fn open_settings() {
    make_way();
    match std::env::current_exe().and_then(|exe| Command::new(exe).arg(ajustes::OPEN).spawn()) {
        Ok(child) => unsafe {
            let _ = AllowSetForegroundWindow(child.id());
        },
        Err(e) => log(&format!("no se ha podido abrir la configuración: {e}")),
    }
}

fn shell_open(target: &HSTRING) {
    shell_run(w!("open"), target, &HSTRING::new());
}

/// Un programa suelto se abre en su carpeta: algunos buscan ahí sus archivos. Un acceso directo
/// ya lleva la suya.
fn own_folder(target: &str) -> HSTRING {
    let path = std::path::Path::new(target);
    let program = path.extension().is_some_and(|e| ["exe", "bat", "cmd"].iter().any(|k| e.eq_ignore_ascii_case(k)));
    path.parent().filter(|_| program && path.is_absolute()).map(HSTRING::from).unwrap_or_default()
}

/// Lo abre en la pantalla donde está el ratón, si la aplicación no recuerda otro sitio.
fn shell_run(verb: PCWSTR, target: &HSTRING, args: &HSTRING) {
    let monitor = unsafe { MonitorFromPoint(mouse(), MONITOR_DEFAULTTONEAREST) };
    let folder = own_folder(&target.to_string());
    if cfg!(feature = "prueba") {
        let screen = monitors().iter().position(|m| m.monitor == monitor).map_or(0, |i| i + 1);
        let within = if folder.is_empty() { String::new() } else { format!(", en {folder}") };
        return note(&format!("{} {target} {args} (pantalla {screen}{within})", unsafe { verb.to_string() }.unwrap_or_default()));
    }
    make_way();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_HMONITOR | SEE_MASK_NOASYNC,
        lpVerb: verb,
        lpFile: PCWSTR(target.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        lpDirectory: if folder.is_empty() { PCWSTR::null() } else { PCWSTR(folder.as_ptr()) },
        nShow: SW_SHOWNORMAL.0,
        Anonymous: SHELLEXECUTEINFOW_0 { hMonitor: HANDLE(monitor.0) },
        ..Default::default()
    };
    unsafe {
        let _ = ShellExecuteExW(&mut info);
    }
}

fn animations_enabled() -> bool {
    if cfg!(feature = "prueba") && std::env::var_os("BETTERTASK_QUIETO").is_some() {
        return false;
    }
    let mut on = BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    on.as_bool()
}

fn battery_text() -> HSTRING {
    let mut status = SYSTEM_POWER_STATUS::default();
    let ok = unsafe { GetSystemPowerStatus(&mut status) }.is_ok();
    // 128: el equipo no tiene batería; 255: desconocido
    if !ok || status.BatteryFlag & 128 != 0 || status.BatteryLifePercent > 100 {
        return HSTRING::new();
    }
    HSTRING::from(format!("{} %", status.BatteryLifePercent))
}

/// Activa los controles modernos con el manifiesto que trae shell32, para que
/// los globos de ayuda no salgan con el aspecto de Windows 95. También los pide el instalador.
pub unsafe fn use_modern_controls() {
    let source = wide(r"C:\Windows\System32\shell32.dll");
    let context = CreateActCtxW(&ACTCTXW {
        cbSize: size_of::<ACTCTXW>() as u32,
        dwFlags: ACTCTX_FLAG_RESOURCE_NAME_VALID,
        lpSource: PCWSTR(source.as_ptr()),
        lpResourceName: PCWSTR(124 as *const u16),
        ..Default::default()
    });
    if let Ok(context) = context {
        let mut cookie = 0;
        let _ = ActivateActCtx(Some(context), &mut cookie);
    }
}

/// Menús claros u oscuros. Windows no lo ofrece de forma pública: son las
/// funciones 135 y 136 de uxtheme, y si faltan el menú sale claro sin más.
pub fn style_menus(light: bool) {
    thread_local! {
        // Se carga una vez y se queda: esto se llama a menudo
        static UXTHEME: Option<HMODULE> = unsafe { LoadLibraryW(w!("uxtheme.dll")) }.ok();
    }
    unsafe {
        let Some(uxtheme) = UXTHEME.with(|m| *m) else { return };
        if let Some(set_mode) = GetProcAddress(uxtheme, PCSTR(135 as *const u8)) {
            let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
            set_mode(if light { 3 } else { 2 });
        }
        if let Some(flush) = GetProcAddress(uxtheme, PCSTR(136 as *const u8)) {
            let flush: extern "system" fn() = std::mem::transmute(flush);
            flush();
        }
    }
}

fn tool_info(owner: HWND, text: &mut [u16]) -> TTTOOLINFOW {
    TTTOOLINFOW {
        cbSize: size_of::<TTTOOLINFOW>() as u32,
        uFlags: TTF_TRACK | TTF_ABSOLUTE | TTF_TRANSPARENT,
        hwnd: owner,
        uId: 1,
        lpszText: PWSTR(text.as_mut_ptr()),
        ..Default::default()
    }
}

/// El texto de ayuda lo coloca la barra: solo, Windows lo pone junto al ratón, sobre la isla.
fn create_tooltip(owner: HWND, light: bool, width: i32) -> HWND {
    unsafe {
        let tooltip = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE, TOOLTIPS_CLASSW, None,
            WS_POPUP | WINDOW_STYLE(TTS_NOPREFIX | TTS_ALWAYSTIP),
            0, 0, 0, 0, Some(owner), None, None, None,
        )
        .unwrap_or_default();
        let mut text = [0u16];
        let info = tool_info(owner, &mut text);
        SendMessageW(tooltip, TTM_ADDTOOLW, None, Some(LPARAM(&info as *const _ as isize)));
        SendMessageW(tooltip, TTM_SETMAXTIPWIDTH, None, Some(LPARAM(width as isize)));
        style_tooltip(tooltip, light);
        tooltip
    }
}

fn style_tooltip(tooltip: HWND, light: bool) {
    let theme = if light { w!("Explorer") } else { w!("DarkMode_Explorer") };
    unsafe {
        let _ = SetWindowTheme(tooltip, theme, None);
    }
}

fn hide_tip(tooltip: HWND, owner: HWND) {
    let mut text = [0u16];
    let info = tool_info(owner, &mut text);
    unsafe {
        SendMessageW(tooltip, TTM_TRACKACTIVATE, Some(WPARAM(0)), Some(LPARAM(&info as *const _ as isize)));
    }
}

/// Cambia el texto, que se queda sin enseñar hasta `show_tip`.
fn set_tooltip(tooltip: HWND, owner: HWND, text: &str) {
    hide_tip(tooltip, owner);
    let mut text = wide(text);
    let info = tool_info(owner, &mut text);
    unsafe {
        SendMessageW(tooltip, TTM_UPDATETIPTEXTW, None, Some(LPARAM(&info as *const _ as isize)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn islands_over_a_game_only_when_called() {
        assert!(shows(false, false, false) && shows(true, true, false));
        assert!(!shows(true, false, false));
        // Viendo la barra original, nunca
        assert!(!shows(false, false, true) && !shows(true, true, true));
    }

    #[test]
    fn a_click_opens_brings_or_minimizes() {
        let w = |n: isize| HWND(n as *mut _);
        assert_eq!(press(&[], true), Press::Launch);
        assert_eq!(press(&[w(1)], true), Press::Minimize(w(1)));
        // El juego que está detrás de nuestro menú se trae, no se minimiza
        assert_eq!(press(&[w(1)], false), Press::Show(w(1)));
        assert_eq!(press(&[w(1), w(2), w(3)], false), Press::Show(w(1)));
        assert_eq!(press(&[w(1), w(2), w(3)], true), Press::Show(w(3)));
    }
}
