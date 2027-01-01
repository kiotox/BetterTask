//! El panel propio de ajustes rápidos y notificaciones: qué enseña, dónde y qué hace cada cosa.
//!
//! Aquí no se toca Windows. Los valores llegan por `Control` mientras el panel está abierto,
//! y lo que hay que hacer fuera de él sale como un `Act` que cumple la barra.

use std::collections::HashMap;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::barra::anim::{approach, Tween};
use crate::paneles::control::{Audio, Cmd, Control, Light, News};
use crate::barra::gfx::{Fonts, Gfx};
use crate::barra::sound;
use crate::paneles::notices::{self, Notice};
use crate::comun::paint::{Bitmap, Brush, Color, Rect};
use crate::comun::settings::Palette;

/// Medidas en puntos.
pub const WIDTH: f32 = 356.0;
const EDGE: f32 = 14.0;
const INNER: f32 = WIDTH - EDGE * 2.0;
/// Principio de lo que se desplaza y alto del pie.
const TOP: f32 = 54.0;
const FOOT: f32 = 48.0;
const GAP: f32 = 8.0;
const TILE: (f32, f32) = ((INNER - GAP) / 2.0, 50.0);
/// Hueco de la barra de un deslizador dentro de su zona.
const INSET: f32 = 8.0;
/// Página de Configuración del micrófono que se está usando.
pub const MICROPHONE: &str = "ms-settings:sound-defaultinputproperties";
const LINE: f32 = 15.0;
const SLIDE: f32 = 0.200;
/// Lado de los iconos de los programas.
pub const ICON: f32 = 16.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Settings,
    Notices,
}

/// Qué enseña el panel: todo, o solo lo del icono de sonido o el de micrófono.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Only {
    All,
    /// Volumen, altavoces y el volumen de cada programa.
    Sound,
    /// Silencio y micrófono que se usa.
    Mic,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tile {
    Cast,
    Night,
    Captions,
    Power,
    Quiet,
    Mic,
    Net,
    Nearby,
    Access,
    Theme,
}

/// Repartos de pantallas, como los de Win+P: su número para Windows, nombre, nombre corto e icono.
const SCREENS: [(u32, &str, &str, &str); 4] = [
    (1, "Solo la pantalla principal", "Solo la principal", "\u{E7F4}"),
    (2, "Duplicar", "Duplicar", "\u{EBC6}"),
    (4, "Extender", "Extender", "\u{E7F4}"),
    (8, "Solo la segunda pantalla", "Solo la segunda", "\u{E7F4}"),
];

const TILES: [(Tile, &str, &str); 10] = [
    (Tile::Cast, "proyeccion", "Proyección"),
    (Tile::Night, "nocturna", "Luz nocturna"),
    (Tile::Captions, "subtitulos", "Subtítulos"),
    (Tile::Power, "energia", "Energía"),
    (Tile::Quiet, "molestar", "No molestar"),
    (Tile::Mic, "microfono", "Micrófono"),
    (Tile::Net, "red", "Red"),
    (Tile::Nearby, "proximidad", "Proximidad"),
    (Tile::Access, "accesibilidad", "Accesibilidad"),
    (Tile::Theme, "tema", "Tema"),
];

/// Cada cosa del panel que se puede señalar, y los textos que solo se leen.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Id {
    Tab(Tab),
    Mute,
    Volume,
    Outputs,
    Output(usize),
    /// Silenciar el micrófono, en el panel del micrófono.
    MicMute,
    Input(usize),
    Mixer,
    AppMute(usize),
    App(usize),
    Light(usize),
    Tile(Tile),
    /// Configuración del micrófono, al final de su botón.
    MicPage,
    /// Un reparto de pantallas de `SCREENS`.
    Screens(usize),
    /// Configuración de pantalla, debajo de los repartos.
    Cast,
    Edit,
    Settings,
    Group(usize),
    GroupClose(usize),
    Notice(u32),
    NoticeClose(u32),
    CloseAll,
    /// Lo demás del sonido o del micrófono, en Configuración de Windows.
    More,
    Quiet,
    Native,
    Allow,
    Text(&'static str),
    /// Título del panel cuando no tiene pestañas.
    Heading(&'static str),
}

/// Lo que solo se lee: no se señala ni se recorre con el teclado.
fn read_only(id: Id) -> bool {
    matches!(id, Id::Text(_) | Id::Heading(_))
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Zone {
    id: Id,
    area: [f32; 4],
    /// Se desplaza con el resto; las pestañas y el pie, no.
    body: bool,
}

/// Lo que tiene que hacer la barra.
#[derive(Clone, PartialEq, Debug)]
pub enum Act {
    /// Página de Configuración.
    Page(&'static str),
    /// Atajo de Windows, para lo que solo se abre así.
    Keys(&'static [VIRTUAL_KEY]),
    /// Abrir una aplicación por su identidad.
    App(String),
    /// El orden de los botones ha cambiado.
    Save,
}

enum Drag {
    Slider(Id),
    /// Botón, dónde se agarró y si ya se ha movido.
    Tile(Tile, [f32; 2], bool),
}

/// Texto de una notificación, ya partido en renglones.
type Lines = Vec<String>;

pub struct Quick {
    pub tab: Tab,
    pub only: Only,
    mark: Tween,
    control: Option<Control>,
    audio: Audio,
    lights: Vec<Light>,
    projecting: bool,
    captions: bool,
    /// Reparto de las pantallas, como en `Cmd::Project`, y si se está eligiendo.
    screens: u32,
    choosing: bool,
    power: &'static str,
    pub light_theme: bool,
    pub net: &'static str,
    /// Las que hay; `None` mientras se leen y `Some(None)` si Windows no deja.
    notices: Option<Option<Vec<(Notice, Lines)>>>,
    folded: Vec<String>,
    icons: HashMap<String, Option<Bitmap>>,
    outputs: bool,
    pub mixer: bool,
    editing: bool,
    order: Vec<(Tile, bool)>,
    /// Dónde se pinta cada botón mientras se recolocan.
    at: Vec<(Tile, [f32; 2])>,
    pub hover: Option<Id>,
    drag: Option<Drag>,
    /// Página a la que ir porque Windows no ha dejado elegir aparato aquí.
    refused: Option<&'static str>,
    scroll: f32,
    /// Alto máximo que deja la pantalla.
    limit: f32,
}

impl Quick {
    pub fn new(order: &str) -> Self {
        Self {
            tab: Tab::Settings,
            only: Only::All,
            mark: Tween::at(0.0),
            control: None,
            audio: Audio::default(),
            lights: Vec::new(),
            projecting: false,
            captions: false,
            screens: 0,
            choosing: false,
            power: "",
            light_theme: false,
            net: "",
            notices: None,
            folded: Vec::new(),
            icons: HashMap::new(),
            outputs: false,
            mixer: false,
            editing: false,
            order: parse(order),
            at: Vec::new(),
            hover: None,
            drag: None,
            refused: None,
            scroll: 0.0,
            limit: 1_000.0,
        }
    }

    /// Lo último que se supo del sonido y las pantallas vale hasta que contesten otra vez.
    pub fn open(&mut self, hwnd: HWND, msg: u32, tab: Tab, only: Only) {
        self.reset(tab, only);
        if self.control.is_none() {
            self.control = Some(Control::start(hwnd, msg));
        }
    }

    /// Con `Only::Sound` los altavoces y los programas salen ya desplegados.
    fn reset(&mut self, tab: Tab, only: Only) {
        (self.tab, self.only) = (if only == Only::All { tab } else { Tab::Settings }, only);
        self.mark = Tween::at(self.goal());
        let sound = only == Only::Sound;
        (self.editing, self.outputs, self.mixer, self.scroll, self.drag, self.hover) = (false, sound, sound, 0.0, None, None);
        self.choosing = false;
        self.at.clear();
    }

    pub fn is_open(&self) -> bool {
        self.control.is_some()
    }

    /// No deja nada de las notificaciones, ni hilos, ni iconos.
    pub fn end(&mut self) {
        self.control = None;
        self.notices = None;
        self.icons = HashMap::new();
        self.folded = Vec::new();
        self.at = Vec::new();
        (self.drag, self.hover) = (None, None);
    }

    pub fn set_limit(&mut self, limit: f32) {
        self.limit = limit;
    }

    /// Cuántas notificaciones hay, si ya se sabe.
    pub fn count(&self) -> Option<usize> {
        self.notices.as_ref().map(|n| n.as_ref().map_or(0, Vec::len))
    }

    pub fn order_text(&self) -> String {
        let name = |t: Tile| TILES.iter().find(|x| x.0 == t).map_or("", |x| x.1);
        self.order.iter().map(|(t, on)| format!("{}{}", if *on { "" } else { "-" }, name(*t))).collect::<Vec<_>>().join(",")
    }

    fn send(&self, cmd: Cmd) {
        if let Some(c) = &self.control {
            c.send(cmd);
        }
    }

    // ------------------------------------------------------------- novedades

    /// Recoge lo que haya llegado. Devuelve si hay algo nuevo que enseñar.
    pub fn take_news(&mut self, gfx: &Gfx, f: &Fonts, s: f32) -> bool {
        let mut changed = false;
        while let Some(news) = self.control.as_ref().and_then(Control::take) {
            changed = true;
            match news {
                News::Audio(audio) => self.set_audio(audio),
                News::Level(level) => {
                    // Mientras se arrastra manda la mano
                    if !matches!(self.drag, Some(Drag::Slider(Id::Volume))) {
                        self.audio.volume = level;
                    }
                }
                News::Lights(lights) => self.lights = lights,
                News::Extras { projecting, captions, screens } => (self.projecting, self.captions, self.screens) = (projecting, captions, screens),
                News::Power(name) => self.power = name,
                News::Icons(list) => {
                    for (key, image) in list {
                        self.icons.insert(key, image.and_then(|(pixels, w, h)| gfx.upload(pixels, w, h)));
                    }
                }
                News::Notices(list) => {
                    let width = |t: &str| gfx.width(&t.into(), &f.title) / s;
                    self.notices = Some(list.map(|l| {
                        l.into_iter()
                            .map(|n| {
                                let lines = wrap(&n.body, INNER - 24.0, 2, &width);
                                (n, lines)
                            })
                            .collect()
                    }));
                }
                News::Mic(muted) => self.set_mic(muted),
                News::Refused { mic } => self.refused = Some(if mic { MICROPHONE } else { "ms-settings:sound" }),
            }
            self.want_icons(s);
        }
        // Lo señalado puede haber desaparecido
        let zones = self.zones();
        if self.hover.is_some_and(|h| !zones.iter().any(|z| z.id == h)) {
            self.hover = None;
        }
        self.keep_in_range();
        changed
    }

    /// Cómo ha quedado el micrófono, sin tocar nada del sonido.
    fn set_mic(&mut self, muted: Option<bool>) {
        self.audio.mic = muted;
    }

    /// Si Windows no ha querido cambiar de salida, una sola vez.
    pub fn take_refusal(&mut self) -> Option<&'static str> {
        self.refused.take()
    }

    /// Si pulsar el botón `id` es volver a pulsar el que abrió lo que se ve, desde `from`. Los
    /// paneles de sonido y micrófono que salen de la flecha se anclan en el de ajustes rápidos,
    /// pero no son los suyos: ese botón pasa a ellos.
    pub fn opened_by(&self, from: u32, id: u32) -> bool {
        from == id && (id == crate::barra::anim::SOUND || self.only == Only::All)
    }

    fn set_audio(&mut self, audio: Audio) {
        let kept = match self.drag {
            Some(Drag::Slider(Id::Volume)) => self.audio.volume,
            Some(Drag::Slider(Id::App(_))) => return,
            _ => None,
        };
        self.audio = audio;
        self.audio.volume = kept.or(self.audio.volume);
    }

    /// Pide los que falten: cada uno una sola vez mientras el panel esté abierto.
    fn want_icons(&mut self, s: f32) {
        let mut keys: Vec<String> = Vec::new();
        if self.mixer {
            keys.extend(self.audio.apps.iter().map(|a| a.key.clone()));
        }
        if self.tab == Tab::Notices {
            keys.extend(self.listed().iter().map(|n| n.0.aumid.clone()));
        }
        keys.sort();
        keys.dedup();
        keys.retain(|k| !k.is_empty() && !self.icons.contains_key(k));
        if let Some(control) = self.control.as_ref().filter(|_| !keys.is_empty()) {
            self.icons.extend(keys.iter().map(|k| (k.clone(), None)));
            control.read_icons(keys, (ICON * s).round() as i32);
        }
    }

    fn listed(&self) -> &[(Notice, Lines)] {
        self.notices.as_ref().and_then(|n| n.as_deref()).unwrap_or_default()
    }

    /// Por aplicación: su nombre, su identidad y las suyas.
    fn groups(&self) -> Vec<Vec<usize>> {
        let list: Vec<Notice> = self.listed().iter().map(|n| Notice { id: n.0.id, aumid: n.0.aumid.clone(), app: n.0.app.clone(), ..Default::default() }).collect();
        let place = |id: u32| list.iter().position(|n| n.id == id).unwrap_or(0);
        notices::groups(&list).iter().map(|g| g.iter().map(|n| place(n.id)).collect()).collect()
    }

    // ----------------------------------------------------------- disposición

    fn goal(&self) -> f32 {
        if self.tab == Tab::Settings { 0.0 } else { 1.0 }
    }

    fn tiles(&self) -> Vec<Tile> {
        self.order.iter().filter(|(t, on)| (self.editing || *on) && self.exists(*t)).map(|x| x.0).collect()
    }

    /// Sin micrófono no hay botón de micrófono.
    fn exists(&self, tile: Tile) -> bool {
        tile != Tile::Mic || self.audio.mic.is_some()
    }

    /// Todo lo que hay en la pestaña, y el alto de lo que se desplaza.
    fn layout(&self) -> (Vec<Zone>, f32) {
        let mut out = Vec::new();
        let half = INNER / 2.0;
        match self.only {
            Only::All => {
                for (i, tab) in [Tab::Settings, Tab::Notices].into_iter().enumerate() {
                    out.push(Zone { id: Id::Tab(tab), area: [EDGE + half * i as f32, 12.0, half, 30.0], body: false });
                }
            }
            Only::Sound => out.push(Zone { id: Id::Heading("Sonido"), area: [EDGE, 12.0, INNER, 30.0], body: false }),
            Only::Mic => out.push(Zone { id: Id::Heading("Micrófono"), area: [EDGE, 12.0, INNER, 30.0], body: false }),
        }
        let mut y = 0.0;
        if self.tab == Tab::Settings {
            self.settings(&mut out, &mut y);
        } else {
            self.notifications(&mut out, &mut y);
        }
        let body = self.view(y);
        let foot = TOP + body + (FOOT - 30.0) / 2.0;
        let mut row = |ids: &[Id]| {
            let w = (INNER - 6.0 * (ids.len() - 1) as f32) / ids.len() as f32;
            for (i, id) in ids.iter().enumerate() {
                out.push(Zone { id: *id, area: [EDGE + (w + 6.0) * i as f32, foot, w, 30.0], body: false });
            }
        };
        match self.tab {
            _ if self.only != Only::All => row(&[Id::More]),
            Tab::Settings => row(&[Id::Edit, Id::Settings]),
            Tab::Notices if self.listed().is_empty() => row(&[Id::Quiet, Id::Native]),
            Tab::Notices => row(&[Id::CloseAll, Id::Quiet, Id::Native]),
        }
        (out, y)
    }

    fn settings(&self, out: &mut Vec<Zone>, y: &mut f32) {
        let mut add = |id: Id, area: [f32; 4]| out.push(Zone { id, area, body: true });
        if self.editing {
            add(Id::Text("Arrastra para ordenar; pulsa para esconder o enseñar"), [EDGE, *y, INNER, 24.0]);
            *y += 28.0;
        } else {
            if self.only == Only::Mic {
                return self.microphones(out, y);
            }
            if self.audio.volume.is_some() {
                add(Id::Mute, [EDGE, *y, 34.0, 34.0]);
                add(Id::Volume, [EDGE + 38.0, *y, INNER - 38.0 - 40.0, 34.0]);
                *y += 38.0;
            }
            if !self.audio.outputs.is_empty() {
                add(Id::Outputs, [EDGE, *y, INNER, 30.0]);
                *y += 32.0;
                for i in (0..self.audio.outputs.len()).filter(|_| self.outputs) {
                    add(Id::Output(i), [EDGE + 10.0, *y, INNER - 10.0, 30.0]);
                    *y += 30.0;
                }
            }
            if !self.audio.apps.is_empty() {
                add(Id::Mixer, [EDGE, *y, INNER, 30.0]);
                *y += 32.0;
                for i in (0..self.audio.apps.len()).filter(|_| self.mixer) {
                    add(Id::AppMute(i), [EDGE + 10.0, *y, 140.0, 32.0]);
                    add(Id::App(i), [EDGE + 154.0, *y, INNER - 154.0 - 40.0, 32.0]);
                    *y += 32.0;
                }
            }
            if self.only == Only::Sound {
                if *y == 0.0 {
                    add(Id::Text("No hay por dónde sonar"), [EDGE, 0.0, INNER, 24.0]);
                    *y = 28.0;
                }
                return;
            }
            for i in 0..self.lights.len() {
                add(Id::Light(i), [EDGE + 38.0, *y + 14.0, INNER - 38.0 - 40.0, 26.0]);
                *y += 42.0;
            }
            if *y > 0.0 {
                *y += 6.0;
            }
        }
        let tiles = self.tiles();
        for (i, tile) in tiles.iter().enumerate() {
            let [x, dy] = spot(i);
            add(Id::Tile(*tile), [x, *y + dy, TILE.0, TILE.1]);
            if *tile == Tile::Mic && !self.editing {
                // Va encima de su botón, que solo lo silencia
                add(Id::MicPage, [x + TILE.0 - 32.0, *y + dy, 32.0, TILE.1]);
            }
        }
        *y += tiles.len().div_ceil(2) as f32 * (TILE.1 + GAP);
        if self.choosing && !self.editing && tiles.contains(&Tile::Cast) {
            add(Id::Text("Pantallas"), [EDGE, *y, INNER, 24.0]);
            *y += 26.0;
            for (i, _) in SCREENS.iter().enumerate() {
                add(Id::Screens(i), [EDGE + 10.0, *y, INNER - 10.0, 30.0]);
                *y += 30.0;
            }
            add(Id::Cast, [EDGE + 10.0, *y, INNER - 10.0, 30.0]);
            *y += 36.0;
        }
    }

    /// El panel del icono de micrófono: silenciarlo y elegir cuál se usa.
    fn microphones(&self, out: &mut Vec<Zone>, y: &mut f32) {
        let mut add = |id: Id, area: [f32; 4]| out.push(Zone { id, area, body: true });
        if self.audio.mic.is_some() {
            add(Id::MicMute, [EDGE, *y, INNER, 34.0]);
            *y += 38.0;
        }
        if self.audio.inputs.is_empty() {
            add(Id::Text("No hay ningún micrófono conectado"), [EDGE, *y, INNER, 24.0]);
            *y += 28.0;
        }
        for i in 0..self.audio.inputs.len() {
            add(Id::Input(i), [EDGE, *y, INNER, 30.0]);
            *y += 30.0;
        }
        *y += 6.0;
    }

    fn notifications(&self, out: &mut Vec<Zone>, y: &mut f32) {
        let mut add = |id: Id, area: [f32; 4]| out.push(Zone { id, area, body: true });
        let alone = match &self.notices {
            None => Some("Leyendo las notificaciones…"),
            Some(None) => Some("Windows no deja que BetterTask las lea"),
            Some(Some(list)) if list.is_empty() => Some("No hay notificaciones"),
            _ => None,
        };
        if let Some(text) = alone {
            add(Id::Text(text), [EDGE, 34.0, INNER, 24.0]);
            *y = 100.0;
            if matches!(self.notices, Some(None)) {
                add(Id::Allow, [WIDTH / 2.0 - 100.0, 66.0, 200.0, 30.0]);
                *y = 120.0;
            }
            return;
        }
        for (g, group) in self.groups().iter().enumerate() {
            add(Id::Group(g), [EDGE, *y, INNER - 32.0, 30.0]);
            add(Id::GroupClose(g), [EDGE + INNER - 30.0, *y, 30.0, 30.0]);
            *y += 32.0;
            if self.folded.contains(&self.listed()[group[0]].0.aumid) {
                continue;
            }
            for i in group {
                let (notice, lines) = &self.listed()[*i];
                let h = 32.0 + LINE * lines.len() as f32 + if lines.is_empty() { 0.0 } else { 4.0 };
                add(Id::Notice(notice.id), [EDGE, *y, INNER, h]);
                add(Id::NoticeClose(notice.id), [EDGE + INNER - 28.0, *y + 4.0, 24.0, 24.0]);
                *y += h + 6.0;
            }
            *y += 4.0;
        }
    }

    fn zones(&self) -> Vec<Zone> {
        self.layout().0
    }

    /// Alto a la vista de lo que se desplaza.
    fn view(&self, content: f32) -> f32 {
        content.min(self.limit - TOP - FOOT).max(80.0)
    }

    pub fn size(&self) -> (f32, f32) {
        (WIDTH, TOP + self.view(self.layout().1) + FOOT)
    }

    fn room(&self) -> f32 {
        let content = self.layout().1;
        (content - self.view(content)).max(0.0)
    }

    fn keep_in_range(&mut self) {
        self.scroll = self.scroll.clamp(0.0, self.room());
    }

    // ----------------------------------------------------------------- ratón

    pub fn hit(&self, x: f32, y: f32) -> Option<Id> {
        let (zones, content) = self.layout();
        let inside = y >= TOP && y < TOP + self.view(content);
        let over = |z: &&Zone| {
            let [l, t, w, h] = z.area;
            let y = if z.body { y - TOP + self.scroll } else { y };
            (!z.body || inside) && x >= l && x < l + w && y >= t && y < t + h && !read_only(z.id)
        };
        // El aspa va encima de su notificación
        zones.iter().rev().find(over).map(|z| z.id)
    }

    fn area(&self, id: Id) -> Option<[f32; 4]> {
        self.zones().iter().find(|z| z.id == id).map(|z| z.area)
    }

    /// Devuelve si hay que repintar.
    pub fn point(&mut self, x: f32, y: f32) -> bool {
        let to = self.hit(x, y);
        std::mem::replace(&mut self.hover, to) != to
    }

    /// Devuelve si hay que seguir al ratón hasta que suelte.
    pub fn press(&mut self, x: f32, y: f32) -> bool {
        self.hover = self.hit(x, y);
        self.drag = match self.hover {
            Some(id @ (Id::Volume | Id::App(_) | Id::Light(_))) => Some(Drag::Slider(id)),
            Some(Id::Tile(tile)) if self.editing => Some(Drag::Tile(tile, [x, y], false)),
            _ => None,
        };
        self.follow(x, y);
        self.drag.is_some()
    }

    /// El ratón se mueve con el botón apretado. Devuelve si algo ha cambiado.
    pub fn follow(&mut self, x: f32, y: f32) -> bool {
        match self.drag {
            Some(Drag::Slider(id)) => {
                let Some([l, _, w, _]) = self.area(id) else { return false };
                self.set(id, ((x - l - INSET) / (w - INSET * 2.0)).clamp(0.0, 1.0));
                true
            }
            Some(Drag::Tile(tile, from, moved)) => {
                if !moved && (x - from[0]).hypot(y - from[1]) < 5.0 {
                    return false;
                }
                self.drag = Some(Drag::Tile(tile, from, true));
                let top = self.tiles_top();
                let to = [x - TILE.0 / 2.0, y - TOP + self.scroll - top - TILE.1 / 2.0];
                let count = self.tiles().len();
                let column = if x > WIDTH / 2.0 { 1 } else { 0 };
                let row = ((y - TOP + self.scroll - top) / (TILE.1 + GAP)).floor().max(0.0) as usize;
                self.move_tile(tile, (row * 2 + column).min(count.saturating_sub(1)));
                self.settle_places();
                if let Some(at) = self.at.iter_mut().find(|a| a.0 == tile) {
                    at.1 = to;
                }
                true
            }
            None => false,
        }
    }

    /// Suelta el botón del ratón. `None` si no había nada agarrado.
    pub fn release(&mut self, x: f32, y: f32) -> Option<Act> {
        match self.drag.take() {
            Some(Drag::Slider(_)) => None,
            Some(Drag::Tile(tile, _, moved)) => {
                if !moved {
                    self.toggle_tile(tile);
                }
                Some(Act::Save)
            }
            None => self.hit(x, y).filter(|id| self.hover == Some(*id)).and_then(|id| self.activate(id)),
        }
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Otra ventana se ha quedado con el ratón.
    pub fn let_go(&mut self) {
        self.drag = None;
    }

    /// Sobre un deslizador lo mueve; en lo demás, desplaza. `up` hacia arriba.
    pub fn wheel(&mut self, x: f32, y: f32, up: bool) {
        let over = match self.hit(x, y) {
            Some(Id::Mute) => Some(Id::Volume),
            Some(Id::AppMute(i)) => Some(Id::App(i)),
            id => id,
        };
        if !over.is_some_and(|id| self.nudge(id, if up { 0.02 } else { -0.02 })) {
            self.scroll += if up { -48.0 } else { 48.0 };
            self.keep_in_range();
            self.hover = self.hit(x, y);
        }
    }

    // --------------------------------------------------------------- valores

    fn value(&self, id: Id) -> Option<(f32, bool)> {
        match id {
            Id::Volume => self.audio.volume,
            Id::App(i) => self.audio.apps.get(i).map(|a| (a.level, a.muted)),
            Id::Light(i) => self.lights.get(i).map(|l| (l.level, false)),
            _ => None,
        }
    }

    fn nudge(&mut self, id: Id, by: f32) -> bool {
        let Some((now, _)) = self.value(id) else { return false };
        // A pasos justos: sin arrastrar los decimales de Windows
        self.set(id, ((now + by) * 100.0).round().clamp(0.0, 100.0) / 100.0);
        true
    }

    /// Mover un volumen quita su silencio.
    fn set(&mut self, id: Id, v: f32) {
        let before = self.value(id);
        if before == Some((v, false)) {
            return;
        }
        let muted = before.is_some_and(|b| b.1);
        match id {
            Id::Volume => {
                self.audio.volume = Some((v, false));
                self.send(Cmd::Volume(v));
                if muted {
                    self.send(Cmd::Mute(false));
                }
            }
            Id::App(i) => {
                let Some(app) = self.audio.apps.get_mut(i) else { return };
                (app.level, app.muted) = (v, false);
                let key = app.key.clone();
                self.send(Cmd::App(key.clone(), v));
                if muted {
                    self.send(Cmd::AppMute(key, false));
                }
            }
            Id::Light(i) => {
                let Some(light) = self.lights.get_mut(i) else { return };
                light.level = v;
                if let Some(c) = &self.control {
                    c.brightness(i, v);
                }
            }
            _ => {}
        }
    }

    pub fn show(&mut self, tab: Tab) {
        if self.tab != tab {
            (self.tab, self.scroll, self.editing) = (tab, 0.0, false);
            self.at.clear();
            self.mark.go(self.goal(), SLIDE);
        }
    }

    /// Lo que pasa al pulsar.
    pub fn activate(&mut self, id: Id) -> Option<Act> {
        match id {
            Id::Tab(tab) => self.show(tab),
            Id::Mute => {
                let (v, muted) = self.audio.volume?;
                self.audio.volume = Some((v, !muted));
                self.send(Cmd::Mute(!muted));
            }
            Id::AppMute(i) => {
                let app = self.audio.apps.get_mut(i)?;
                app.muted = !app.muted;
                let cmd = Cmd::AppMute(app.key.clone(), app.muted);
                self.send(cmd);
            }
            Id::Outputs => self.outputs = !self.outputs,
            Id::Mixer => self.mixer = !self.mixer,
            Id::Output(i) => {
                let output = self.audio.outputs.get(i)?;
                if !output.current {
                    self.send(Cmd::Output(output.id.clone()));
                }
                self.outputs = self.only == Only::Sound;
            }
            Id::Input(i) => {
                let input = self.audio.inputs.get(i)?;
                if !input.current {
                    self.send(Cmd::Input(input.id.clone()));
                }
            }
            Id::More => return Some(Act::Page(if self.only == Only::Mic { MICROPHONE } else { "ms-settings:sound" })),
            Id::Tile(tile) if self.editing => {
                self.toggle_tile(tile);
                return Some(Act::Save);
            }
            Id::Tile(Tile::Mic) | Id::MicMute => {
                let muted = !self.audio.mic?;
                self.audio.mic = Some(muted);
                self.send(Cmd::Mic(muted));
            }
            Id::Tile(Tile::Cast) => {
                // El panel de Windows se quedaría encima del nuestro: se elige aquí
                self.choosing = !self.choosing;
            }
            Id::Screens(i) => {
                let how = SCREENS.get(i)?.0;
                if how != self.screens {
                    self.screens = how;
                    self.send(Cmd::Project(how));
                }
                self.choosing = false;
            }
            Id::MicPage => return Some(Act::Page(MICROPHONE)),
            Id::Cast => return Some(Act::Page("ms-settings:display")),
            Id::Tile(tile) => return Some(outside(tile)),
            Id::Edit => {
                (self.editing, self.scroll) = (!self.editing, 0.0);
                self.at.clear();
            }
            Id::Settings => return Some(Act::Page("ms-settings:")),
            Id::Quiet => return Some(outside(Tile::Quiet)),
            Id::Native => return Some(Act::Keys(&[VK_LWIN, VK_N])),
            Id::Allow => return Some(Act::Page("ms-settings:privacy-notifications")),
            Id::Group(g) => {
                let key = self.listed()[*self.groups().get(g)?.first()?].0.aumid.clone();
                match self.folded.iter().position(|f| *f == key) {
                    Some(i) => drop(self.folded.remove(i)),
                    None => self.folded.push(key),
                }
            }
            Id::GroupClose(g) => {
                let ids = self.groups().get(g)?.iter().map(|i| self.listed()[*i].0.id).collect();
                self.dismiss(ids);
            }
            Id::NoticeClose(id) => self.dismiss(vec![id]),
            Id::CloseAll => self.dismiss(self.listed().iter().map(|n| n.0.id).collect()),
            Id::Notice(id) => {
                let aumid = self.listed().iter().find(|n| n.0.id == id)?.0.aumid.clone();
                return (!aumid.is_empty()).then_some(Act::App(aumid));
            }
            Id::Volume | Id::App(_) | Id::Light(_) | Id::Text(_) | Id::Heading(_) => {}
        }
        self.keep_in_range();
        None
    }

    /// Desaparecen ya; si Windows no quisiera cerrar alguna, vuelve con la lista siguiente.
    fn dismiss(&mut self, ids: Vec<u32>) {
        if let Some(Some(list)) = &mut self.notices {
            list.retain(|n| !ids.contains(&n.0.id));
        }
        if let Some(control) = &self.control {
            control.close_notices(ids);
        }
        self.hover = None;
        self.keep_in_range();
    }

    /// Al cambiar de pestaña o desplegar el mezclador hacen falta otros iconos.
    pub fn after(&mut self, s: f32) {
        self.want_icons(s);
    }

    // --------------------------------------------------------------- botones

    fn toggle_tile(&mut self, tile: Tile) {
        if let Some(t) = self.order.iter_mut().find(|t| t.0 == tile) {
            t.1 = !t.1;
        }
    }

    /// Lo lleva al puesto `to` de los que se ven.
    fn move_tile(&mut self, tile: Tile, to: usize) {
        let seen = self.tiles();
        let Some(from) = seen.iter().position(|t| *t == tile) else { return };
        if from == to || to >= seen.len() {
            return;
        }
        let target = seen[to];
        let place = |order: &[(Tile, bool)], t| order.iter().position(|x| x.0 == t).unwrap_or(0);
        let moved = self.order.remove(place(&self.order, tile));
        let at = place(&self.order, target) + (to > from) as usize;
        self.order.insert(at, moved);
    }

    fn tiles_top(&self) -> f32 {
        self.tiles().first().and_then(|t| self.area(Id::Tile(*t))).map_or(0.0, |a| a[1])
    }

    /// Cada botón parte de donde estaba, o de su sitio si es nuevo.
    fn settle_places(&mut self) {
        let before = std::mem::take(&mut self.at);
        let at = |i: usize, t: Tile| before.iter().find(|b| b.0 == t).map_or_else(|| spot(i), |b| b.1);
        self.at = self.tiles().iter().enumerate().map(|(i, t)| (*t, at(i, *t))).collect();
    }

    /// Avanza lo que se mueve. Devuelve si ha cambiado algo.
    pub fn step(&mut self, dt: f32, animate: bool) -> bool {
        let mut moved = false;
        if !self.mark.done() {
            if animate { self.mark.step(dt); } else { self.mark.snap(); }
            moved = true;
        }
        let held = match self.drag {
            Some(Drag::Tile(tile, _, true)) => Some(tile),
            _ => None,
        };
        for (i, (tile, at)) in self.at.iter_mut().enumerate() {
            if held == Some(*tile) {
                continue;
            }
            let goal = spot(i);
            for k in 0..2 {
                if animate {
                    moved |= approach(&mut at[k], goal[k], dt, 0.060, 0.3);
                } else {
                    moved |= std::mem::replace(&mut at[k], goal[k]) != goal[k];
                }
            }
        }
        moved
    }

    // --------------------------------------------------------------- teclado

    /// Tabulador y flechas recorren; izquierda y derecha mueven el deslizador señalado.
    pub fn key(&mut self, vk: VIRTUAL_KEY, shift: bool) -> Option<Act> {
        let side = match vk {
            VK_LEFT => -1.0,
            VK_RIGHT => 1.0,
            _ => 0.0,
        };
        let hover = self.hover;
        if side != 0.0 {
            match hover {
                Some(id) if self.nudge(id, side * if shift { 0.10 } else { 0.02 }) => return None,
                Some(Id::Tab(_)) => {
                    let tab = if side < 0.0 { Tab::Settings } else { Tab::Notices };
                    self.show(tab);
                    self.hover = Some(Id::Tab(tab));
                    return None;
                }
                Some(Id::Tile(tile)) if self.editing && shift => {
                    self.settle_places();
                    let from = self.tiles().iter().position(|t| *t == tile)? as i32;
                    self.move_tile(tile, (from + side as i32).max(0) as usize);
                    let order = self.tiles();
                    self.at.sort_by_key(|a| order.iter().position(|t| *t == a.0));
                    return Some(Act::Save);
                }
                _ => {}
            }
        }
        match vk {
            VK_RETURN | VK_SPACE => {
                let id = self.hover?;
                let act = self.activate(id);
                // Al desplegar o cambiar de pestaña no se pierde el sitio
                if self.zones().iter().any(|z| z.id == id) {
                    self.hover = Some(id);
                }
                return act;
            }
            VK_DELETE => match self.hover? {
                Id::Notice(id) | Id::NoticeClose(id) => {
                    let next = self.after_closing(id);
                    let act = self.activate(Id::NoticeClose(id));
                    self.hover = next.filter(|n| self.zones().iter().any(|z| z.id == *n));
                    return act;
                }
                Id::Group(g) | Id::GroupClose(g) => return self.activate(Id::GroupClose(g)),
                _ => {}
            },
            VK_TAB => self.walk(if shift { -1 } else { 1 }, false),
            VK_UP => self.walk(-1, true),
            VK_DOWN => self.walk(1, true),
            VK_LEFT => self.walk(-1, false),
            VK_RIGHT => self.walk(1, false),
            VK_HOME | VK_END => {
                self.hover = None;
                self.walk(if vk == VK_HOME { 1 } else { -1 }, false);
            }
            _ => {}
        }
        None
    }

    fn after_closing(&self, id: u32) -> Option<Id> {
        let ids: Vec<u32> = self.groups().iter().flatten().map(|i| self.listed()[*i].0.id).collect();
        let at = ids.iter().position(|i| *i == id)?;
        ids.get(at + 1).or_else(|| at.checked_sub(1).and_then(|i| ids.get(i))).map(|i| Id::Notice(*i))
    }

    /// Pasa a la zona siguiente; con `rows`, a la de otra fila que quede más a mano.
    fn walk(&mut self, by: i32, rows: bool) {
        let (zones, content) = self.layout();
        let zones: Vec<Zone> = zones.into_iter().filter(|z| !read_only(z.id)).collect();
        let now = self.hover.and_then(|h| zones.iter().position(|z| z.id == h));
        let y = |z: &Zone| if z.body { TOP + z.area[1] } else if z.area[1] < TOP { z.area[1] } else { TOP + content + 9.0 };
        let to = match now {
            None if by > 0 => zones.first(),
            None => zones.last(),
            Some(i) if rows => {
                let from = zones[i];
                let middle = from.area[0] + from.area[2] / 2.0;
                let ahead = |z: &&Zone| if by > 0 { y(z) >= y(&from) + from.area[3].min(20.0) } else { y(z) + z.area[3].min(20.0) <= y(&from) };
                let far = |z: &Zone| (((y(z) - y(&from)).abs() / 8.0) as i64, ((z.area[0] + z.area[2] / 2.0 - middle).abs()) as i64);
                zones.iter().filter(ahead).min_by_key(|z| far(z)).or(Some(&zones[i]))
            }
            Some(i) => zones.get((i as i32 + by).rem_euclid(zones.len() as i32) as usize),
        };
        let Some(to) = to.copied() else { return };
        self.hover = Some(to.id);
        if to.body {
            let view = self.view(self.layout().1);
            let (top, bottom) = (to.area[1], to.area[1] + to.area[3].min(view));
            self.scroll = self.scroll.min(top).max(bottom - view);
            self.keep_in_range();
        }
    }

    // --------------------------------------------------------------- dibujo

    fn tile_look(&self, tile: Tile) -> (&'static str, &'static str, bool) {
        match tile {
            Tile::Cast => {
                let now = SCREENS.iter().find(|s| s.0 == self.screens).map_or("Elegir", |s| s.2);
                ("\u{EBC6}", if self.projecting { "Proyectando" } else { now }, self.projecting || self.choosing)
            }
            Tile::Night => ("\u{E708}", "Configurar", false),
            Tile::Captions => ("\u{E7F0}", if self.captions { "Activados" } else { "Desactivados" }, self.captions),
            Tile::Power => ("\u{E945}", self.power, false),
            Tile::Quiet => ("\u{E7ED}", "Configurar", false),
            Tile::Mic => match self.audio.mic {
                Some(true) => ("\u{F781}", "En silencio", true),
                _ => ("\u{E720}", "Activo", false),
            },
            Tile::Net => ("\u{E839}", self.net, false),
            Tile::Nearby => ("\u{E72D}", "Configurar", false),
            Tile::Access => ("\u{E776}", "Configurar", false),
            Tile::Theme => ("\u{E790}", if self.light_theme { "Claro" } else { "Oscuro" }, false),
        }
    }

    pub fn draw(&self, gfx: &Gfx, s: f32, p: &Palette, f: &Fonts) {
        let brush = Brush::new(p.text);
        let r = |[x, y, w, h]: [f32; 4]| {
            let (left, top) = ((x * s).round(), (y * s).round());
            Rect { left, top, right: left + (w * s).round(), bottom: top + (h * s).round() }
        };
        let (zones, content) = self.layout();
        let view = self.view(content);
        let pen = Pen { gfx, brush: &brush, s, p, f, r: &r };

        // Selector: la marca se desliza de una pestaña a la otra
        if self.only == Only::All {
            let half = INNER / 2.0;
            pen.pill([EDGE, 12.0, INNER, 30.0], 9.0, dim(p.hover, 0.7));
            let mark = [EDGE + 2.0 + half * self.mark.value(), 14.0, half - 4.0, 26.0];
            pen.pill(mark, 7.0, p.back);
            pen.pill(mark, 7.0, p.hover);
        }

        let place = |z: &Zone| if z.body { [z.area[0], z.area[1] + TOP - self.scroll, z.area[2], z.area[3]] } else { z.area };
        for z in zones.iter().filter(|z| !z.body) {
            self.draw_zone(&pen, z.id, place(z));
        }
        gfx.within(&r([0.0, TOP - 2.0, WIDTH, view + 4.0]), || {
            let held = match self.drag {
                Some(Drag::Tile(tile, _, true)) => Some(Id::Tile(tile)),
                _ => None,
            };
            let seen = |z: &&Zone| {
                let a = place(z);
                z.body && a[1] + a[3] > TOP - 2.0 && a[1] < TOP + view + 2.0
            };
            let top = self.tiles_top();
            let lifted = zones.iter().filter(|z| held == Some(z.id));
            for z in zones.iter().filter(seen).filter(|z| held != Some(z.id)).chain(lifted) {
                let mut a = place(z);
                if let Id::Tile(tile) = z.id {
                    if let Some((_, at)) = self.at.iter().find(|t| t.0 == tile) {
                        (a[0], a[1]) = (at[0], at[1] + top + TOP - self.scroll);
                    }
                }
                self.draw_zone(&pen, z.id, a);
            }
        });
        let room = content - view;
        if room > 0.5 {
            let long = (view * view / content).max(24.0);
            let at = TOP + (view - long) * (self.scroll / room).clamp(0.0, 1.0);
            pen.pill([WIDTH - 7.0, at, 3.0, long], 1.5, dim(p.muted, 0.6));
        }
    }

    fn draw_zone(&self, pen: &Pen, id: Id, a: [f32; 4]) {
        let (p, f) = (pen.p, pen.f);
        let [x, y, w, h] = a;
        let hot = self.hover == Some(id);
        let button = |radius: f32| {
            if hot {
                pen.pill(a, radius, p.hover);
            }
        };
        let percent = |v: f32| pen.text(&format!("{:.0}", v * 100.0), &f.value, [x + w + 2.0, y, 38.0, h], p.muted);
        // Una fila con flecha que despliega lo de debajo
        let fold = |glyph: &str, name: &str, open: bool| {
            button(7.0);
            pen.text(glyph, &f.small_glyph, [x, y, 34.0, h], p.muted);
            pen.text(name, &f.title, [x + 38.0, y, w - 72.0, h], p.text);
            pen.text(if open { "\u{E70E}" } else { "\u{E70D}" }, &f.small_glyph, [x + w - 34.0, y, 34.0, h], p.muted);
        };
        let foot = |name: &str| {
            pen.pill(a, 7.0, if hot { dim(p.hover, 1.6) } else { p.hover });
            pen.text(name, &f.value, a, p.text);
        };
        match id {
            Id::Tab(tab) => {
                let name = match (tab, self.count()) {
                    (Tab::Settings, _) => "Ajustes rápidos".to_string(),
                    (_, Some(n)) if n > 0 => format!("Notificaciones ({n})"),
                    _ => "Notificaciones".into(),
                };
                pen.text(&name, &f.value, a, if hot || self.tab == tab { p.text } else { p.muted });
                if hot {
                    pen.pill([x + w / 2.0 - 10.0, y + h - 5.0, 20.0, 2.0], 1.0, p.accent);
                }
            }
            Id::Mute => {
                button(7.0);
                pen.text(sound::glyph(Some(self.audio.volume.unwrap_or_default())), &f.glyph, a, p.text);
            }
            Id::Volume | Id::App(_) | Id::Light(_) => {
                let (v, muted) = self.value(id).unwrap_or_default();
                if let (Id::Light(i), true) = (id, true) {
                    pen.text("\u{E706}", &f.glyph, [EDGE, y - 2.0, 34.0, h], p.text);
                    let name = self.lights.get(i).map_or("", |l| l.name.as_str());
                    pen.text(&format!("Brillo · {name}"), &f.artist, [x + INSET, y - 13.0, w + 30.0, 14.0], p.muted);
                }
                let held = matches!(self.drag, Some(Drag::Slider(d)) if d == id);
                pen.slider(a, v, muted, hot || held);
                percent(v);
            }
            Id::Outputs => {
                let now = self.audio.outputs.iter().find(|o| o.current).map_or("Elegir por dónde suena", |o| o.name.as_str());
                fold("\u{E7F5}", now, self.outputs);
            }
            Id::Screens(i) => {
                button(7.0);
                let Some((how, name, _, glyph)) = SCREENS.get(i) else { return };
                let now = *how == self.screens;
                let color = if now { p.accent } else { p.text };
                pen.text(glyph, &f.small_glyph, [x, y, 28.0, h], color);
                pen.text(name, &f.title, [x + 28.0, y, w - 56.0, h], color);
                if now {
                    pen.text("\u{E73E}", &f.small_glyph, [x + w - 28.0, y, 28.0, h], p.accent);
                }
            }
            Id::Cast => {
                button(7.0);
                pen.text("\u{E713}", &f.small_glyph, [x, y, 28.0, h], p.muted);
                pen.text("Más opciones de pantalla", &f.title, [x + 28.0, y, w - 36.0, h], p.muted);
            }
            Id::Output(i) => {
                button(7.0);
                let Some(output) = self.audio.outputs.get(i) else { return };
                if output.current {
                    pen.text("\u{E73E}", &f.small_glyph, [x, y, 28.0, h], p.accent);
                }
                pen.text(&output.name, &f.title, [x + 28.0, y, w - 36.0, h], if output.current { p.accent } else { p.text });
            }
            Id::Mixer => fold("\u{E9E9}", "Volumen de cada programa", self.mixer),
            Id::MicMute => {
                button(7.0);
                let (glyph, _, muted) = self.tile_look(Tile::Mic);
                let color = if muted { p.muted } else { p.text };
                pen.text(glyph, &f.glyph, [x, y, 34.0, h], color);
                let say = if muted { "Micrófono en silencio" } else { "Micrófono activo" };
                pen.text(say, &f.title, [x + 38.0, y, w - 130.0, h], color);
                let hint = if muted { "Activar" } else { "Silenciar" };
                pen.text(hint, &f.value, [x + w - 92.0, y, 84.0, h], p.muted);
            }
            Id::Input(i) => {
                button(7.0);
                let Some(input) = self.audio.inputs.get(i) else { return };
                if input.current {
                    pen.text("\u{E73E}", &f.small_glyph, [x, y, 28.0, h], p.accent);
                }
                pen.text(&input.name, &f.title, [x + 28.0, y, w - 36.0, h], if input.current { p.accent } else { p.text });
            }
            Id::AppMute(i) => {
                button(7.0);
                let Some(app) = self.audio.apps.get(i) else { return };
                if !pen.icon(self.icons.get(&app.key), x + 6.0, y + (h - ICON) / 2.0) {
                    pen.text(if app.key.is_empty() { "\u{E7F5}" } else { "\u{E8D6}" }, &f.small_glyph, [x, y, 28.0, h], p.muted);
                }
                let end = if app.muted { 24.0 } else { 4.0 };
                pen.text(&app.name, &f.title, [x + 28.0, y, w - 28.0 - end, h], if app.muted { p.muted } else { p.text });
                if app.muted {
                    pen.text("\u{E74F}", &f.small_glyph, [x + w - 24.0, y, 22.0, h], p.muted);
                }
            }
            Id::Tile(tile) => self.draw_tile(pen, tile, a, hot),
            Id::MicPage => {
                button(9.0);
                let on = self.tile_look(Tile::Mic).2;
                pen.text("\u{E713}", &f.small_glyph, a, if on { p.on_accent } else if hot { p.text } else { p.muted });
            }
            Id::Edit => foot(if self.editing { "Hecho" } else { "Editar botones" }),
            Id::Settings => foot("Configuración"),
            Id::CloseAll => foot("Cerrar todas"),
            Id::Quiet => foot("No molestar"),
            Id::Native => foot("Las de Windows"),
            Id::Allow => foot("Permitirlo en Configuración"),
            Id::Text(text) => pen.text(text, &f.value, a, p.muted),
            Id::Heading(text) => pen.text(text, &f.value, a, p.text),
            Id::More => foot("Más opciones en Configuración"),
            Id::Group(g) => {
                button(7.0);
                let groups = self.groups();
                let Some(group) = groups.get(g) else { return };
                let first = &self.listed()[group[0]].0;
                let folded = self.folded.contains(&first.aumid);
                if !pen.icon(self.icons.get(&first.aumid), x + 6.0, y + (h - ICON) / 2.0) {
                    pen.text("\u{EA8F}", &f.small_glyph, [x, y, 28.0, h], p.muted);
                }
                pen.text(&first.app, &f.heading, [x + 30.0, y, w - 90.0, h], p.text);
                if group.len() > 1 || folded {
                    pen.text(&group.len().to_string(), &f.value, [x + w - 58.0, y, 26.0, h], p.muted);
                }
                pen.text(if folded { "\u{E70D}" } else { "\u{E70E}" }, &f.small_glyph, [x + w - 32.0, y, 30.0, h], p.muted);
            }
            Id::GroupClose(_) | Id::NoticeClose(_) => {
                button(6.0);
                pen.text("\u{E711}", &f.tiny_glyph, a, if hot { p.text } else { p.muted });
            }
            Id::Notice(id) => {
                let Some((notice, lines)) = self.listed().iter().find(|n| n.0.id == id) else { return };
                pen.pill(a, 8.0, dim(p.hover, if hot { 1.3 } else { 0.6 }));
                let title = if notice.title.is_empty() { "Sin texto" } else { &notice.title };
                pen.text(title, &f.heading, [x + 12.0, y + 6.0, w - 100.0, 20.0], p.text);
                pen.text(&notices::ago(notice.at, notices::now()), &f.text, [x + w - 86.0, y + 6.0, 54.0, 20.0], p.muted);
                for (i, line) in lines.iter().enumerate() {
                    pen.text(line, &f.title, [x + 12.0, y + 27.0 + LINE * i as f32, w - 20.0, LINE], p.muted);
                }
            }
        }
    }

    fn draw_tile(&self, pen: &Pen, tile: Tile, a: [f32; 4], hot: bool) {
        let (p, f) = (pen.p, pen.f);
        let [x, y, w, h] = a;
        let (glyph, state, lit) = self.tile_look(tile);
        let shown = self.order.iter().any(|t| *t == (tile, true));
        let on = lit && !self.editing;
        if matches!(self.drag, Some(Drag::Tile(t, _, true)) if t == tile) {
            // Va por encima de las demás
            pen.pill(a, 9.0, p.back);
        }
        let back = match (on, hot) {
            (true, false) => p.accent,
            (true, true) => dim(p.accent, 0.88),
            (false, true) => dim(p.hover, 1.7),
            _ => dim(p.hover, if shown { 1.0 } else { 0.4 }),
        };
        pen.pill(a, 9.0, back);
        let ink = |c: Color| if on { p.on_accent } else if shown { c } else { dim(c, 0.45) };
        pen.text(glyph, &f.glyph, [x + 4.0, y, 34.0, h], ink(p.text));
        let name = TILES.iter().find(|t| t.0 == tile).map_or("", |t| t.2);
        let state = if self.editing { if shown { "Se ve" } else { "Escondido" } } else { state };
        // Se abre en otra parte: Windows no deja cambiarlo desde aquí
        let away = !self.editing && tile != Tile::Mic;
        let end = if away || self.editing { 20.0 } else { 32.0 };
        pen.text(name, &f.heading, [x + 42.0, y + 8.0, w - 42.0 - end, 18.0], ink(p.text));
        pen.text(state, &f.artist, [x + 42.0, y + 25.0, w - 42.0 - end, 15.0], if on { dim(p.on_accent, 0.85) } else { ink(p.muted) });
        if self.editing {
            pen.text(if shown { "\u{E7B3}" } else { "\u{ED1A}" }, &f.small_glyph, [x + w - 24.0, y, 20.0, h], ink(p.muted));
        } else if away {
            pen.text("\u{E76C}", &f.tiny_glyph, [x + w - 20.0, y, 16.0, h], ink(p.muted));
        }
    }
}

/// Lo que se necesita para pintar cualquier zona.
struct Pen<'a> {
    gfx: &'a Gfx,
    brush: &'a Brush,
    s: f32,
    p: &'a Palette,
    f: &'a Fonts,
    r: &'a dyn Fn([f32; 4]) -> Rect,
}

impl Pen<'_> {
    fn pill(&self, a: [f32; 4], radius: f32, c: Color) {
        self.brush.set(c);
        self.gfx.round(&(self.r)(a), radius * self.s, self.brush);
    }

    fn text(&self, t: &str, font: &IDWriteTextFormat, a: [f32; 4], c: Color) {
        if !t.is_empty() {
            self.brush.set(c);
            self.gfx.text(&t.into(), font, &(self.r)(a), self.brush);
        }
    }

    /// Devuelve si lo había.
    fn icon(&self, icon: Option<&Option<Bitmap>>, x: f32, y: f32) -> bool {
        let Some(Some(icon)) = icon else { return false };
        let (left, top) = ((x * self.s).round(), (y * self.s).round());
        let (w, h) = icon.size();
        self.gfx.icon(icon, Rect { left, top, right: left + w, bottom: top + h }, 1.0);
        true
    }

    fn slider(&self, [x, y, w, h]: [f32; 4], v: f32, muted: bool, live: bool) {
        let (from, long, mid) = (x + INSET, w - INSET * 2.0, y + h / 2.0);
        let color = if muted { self.p.muted } else { self.p.accent };
        self.pill([from, mid - 2.0, long, 4.0], 2.0, dim(self.p.hover, 1.8));
        let at = long * v.clamp(0.0, 1.0);
        if at > 0.5 {
            self.pill([from, mid - 2.0, at.max(4.0), 4.0], 2.0, color);
        }
        // Redondo de verdad: sin ajustar a píxeles enteros
        let (cx, cy, radius) = ((from + at) * self.s, mid * self.s, if live { 7.5 } else { 6.0 } * self.s);
        self.brush.set(color);
        self.gfx.round(&Rect { left: cx - radius, top: cy - radius, right: cx + radius, bottom: cy + radius }, radius, self.brush);
    }
}

fn dim(c: Color, a: f32) -> Color {
    Color { a: (c.a * a).min(1.0), ..c }
}

/// Sitio de un botón dentro de la cuadrícula: el primero, arriba a la izquierda.
fn spot(i: usize) -> [f32; 2] {
    [EDGE + (TILE.0 + GAP) * (i % 2) as f32, (TILE.1 + GAP) * (i / 2) as f32]
}

/// A dónde lleva cada botón que Windows no deja cambiar desde otro programa.
fn outside(tile: Tile) -> Act {
    match tile {
        Tile::Cast => Act::Page("ms-settings:display"),
        Tile::Captions => Act::Keys(&[VK_LWIN, VK_LCONTROL, VK_L]),
        Tile::Night => Act::Page("ms-settings:nightlight"),
        Tile::Power => Act::Page("ms-settings:powersleep"),
        Tile::Quiet => Act::Page("ms-settings:notifications"),
        Tile::Net => Act::Page("ms-settings:network"),
        Tile::Nearby => Act::Page("ms-settings:crossdevice"),
        Tile::Access => Act::Page("ms-settings:easeofaccess"),
        Tile::Theme => Act::Page("ms-settings:colors"),
        Tile::Mic => Act::Page(MICROPHONE),
    }
}

/// Los guardados en su orden; los que no estén en la lista, detrás y a la vista.
fn parse(text: &str) -> Vec<(Tile, bool)> {
    let mut out: Vec<(Tile, bool)> = Vec::new();
    for word in text.split(',').map(str::trim) {
        let (name, on) = word.strip_prefix('-').map_or((word, true), |n| (n, false));
        if let Some(t) = TILES.iter().find(|t| t.1 == name).filter(|t| !out.iter().any(|o| o.0 == t.0)) {
            out.push((t.0, on));
        }
    }
    for t in TILES {
        if !out.iter().any(|o| o.0 == t.0) {
            out.push((t.0, true));
        }
    }
    out
}

/// Parte un texto en `most` renglones como mucho. El último se queda con todo lo que sobre:
/// al pintarlo termina en puntos suspensivos.
fn wrap(text: &str, room: f32, most: usize, width: &dyn Fn(&str) -> f32) -> Lines {
    let mut lines: Lines = Vec::new();
    let mut line = String::new();
    let mut words = text.split_whitespace().peekable();
    while let Some(word) = words.next() {
        let longer = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
        if line.is_empty() || width(&longer) <= room {
            line = longer;
            continue;
        }
        lines.push(std::mem::replace(&mut line, word.to_string()));
        if lines.len() + 1 >= most {
            for rest in words.by_ref() {
                line.push(' ');
                line.push_str(rest);
            }
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paneles::control::{Output, Voice};

    #[test]
    fn screens_are_chosen_here_and_not_in_windows_panel() {
        let mut q = full();
        q.screens = 4;
        assert_eq!(q.activate(Id::Tile(Tile::Cast)), None);
        let ids: Vec<Id> = q.zones().iter().map(|z| z.id).collect();
        assert!((0..4).all(|i| ids.contains(&Id::Screens(i))) && ids.contains(&Id::Cast));
        assert_eq!(q.activate(Id::Screens(1)), None);
        assert_eq!(q.screens, 2);
        assert!(!q.zones().iter().any(|z| matches!(z.id, Id::Screens(_))));
        assert_eq!(q.tile_look(Tile::Cast).1, "Duplicar");
        // Ningún botón abre ya un panel de Windows con un atajo
        for (tile, _, _) in TILES {
            assert!(!matches!(outside(tile), Act::Keys(k) if k.contains(&VK_K)));
        }
    }

    fn full() -> Quick {
        let mut q = Quick::new("");
        q.audio = Audio {
            volume: Some((0.5, true)),
            outputs: ["a", "b"].map(|n| Output { id: n.into(), name: n.into(), current: n == "a" }).into(),
            inputs: ["m", "n"].map(|n| Output { id: n.into(), name: n.into(), current: n == "m" }).into(),
            apps: vec![Voice { key: "x".into(), name: "X".into(), level: 0.5, muted: false }; 2],
            mic: Some(false),
        };
        q.lights = vec![Light { name: "M".into(), level: 0.5 }; 2];
        let n = |id: u32, app: &str| (Notice { id, aumid: app.into(), app: app.into(), title: "t".into(), at: 100 - id as i64, ..Default::default() }, vec!["r".to_string()]);
        q.notices = Some(Some(vec![n(1, "uno"), n(2, "dos"), n(3, "uno")]));
        q
    }

    #[test]
    fn nothing_overlaps_and_nothing_sticks_out() {
        let mut q = full();
        let all = [(Tab::Settings, false, false), (Tab::Settings, true, false), (Tab::Settings, false, true), (Tab::Notices, false, false)];
        let cases = all.map(|c| (Only::All, c)).into_iter().chain([Only::Sound, Only::Mic].map(|o| (o, (Tab::Settings, true, false))));
        for (only, (tab, open, editing)) in cases {
            (q.only, q.tab, q.outputs, q.mixer, q.editing) = (only, tab, open, open, editing);
            let (zones, content) = q.layout();
            let inside = |a: [f32; 4], b: [f32; 4]| a[0] < b[0] + b[2] - 0.01 && b[0] < a[0] + a[2] - 0.01 && a[1] < b[1] + b[3] - 0.01 && b[1] < a[1] + a[3] - 0.01;
            for (i, z) in zones.iter().enumerate() {
                let [x, y, w, h] = z.area;
                assert!(x >= EDGE - 0.01 && x + w <= WIDTH - EDGE + 0.01, "{:?}", z.id);
                assert!(!z.body || y + h <= content + 0.01, "{:?}", z.id);
                for o in &zones[i + 1..] {
                    // El aspa de una notificación y los ajustes del micrófono van encima a propósito
                    let cross = matches!((z.id, o.id), (Id::Notice(a), Id::NoticeClose(b)) if a == b)
                        || (z.id, o.id) == (Id::Tile(Tile::Mic), Id::MicPage);
                    assert!(z.body != o.body || cross || !inside(z.area, o.area), "{:?} {:?}", z.id, o.id);
                }
            }
        }
    }

    #[test]
    fn the_microphone_answer_leaves_the_sound_alone() {
        let mut q = full();
        let before = q.audio.clone();
        q.set_mic(Some(true));
        assert_eq!(q.audio, Audio { mic: Some(true), ..before });
    }

    #[test]
    fn only_the_button_that_opened_the_panel_closes_it() {
        use crate::barra::anim::{QUICK, SOUND};
        let mut q = full();
        q.reset(Tab::Settings, Only::All);
        assert!(q.opened_by(QUICK, QUICK) && !q.opened_by(QUICK, SOUND));
        // Desde la flecha se anclan en ajustes rápidos, que entonces cambia a lo suyo
        for only in [Only::Sound, Only::Mic] {
            q.reset(Tab::Settings, only);
            assert!(!q.opened_by(QUICK, QUICK), "{only:?}");
        }
        // El de la isla sí abre y cierra el suyo
        q.reset(Tab::Settings, Only::Sound);
        assert!(q.opened_by(SOUND, SOUND) && !q.opened_by(SOUND, QUICK));
    }

    #[test]
    fn the_sound_and_microphone_icons_show_only_theirs() {
        let mut q = full();
        let ids = |q: &Quick| q.zones().iter().map(|z| z.id).collect::<Vec<Id>>();
        q.reset(Tab::Notices, Only::Sound);
        let sound = ids(&q);
        assert_eq!(q.tab, Tab::Settings);
        for id in [Id::Volume, Id::Output(1), Id::App(1), Id::More, Id::Heading("Sonido")] {
            assert!(sound.contains(&id), "{id:?}");
        }
        assert!(!sound.iter().any(|i| matches!(i, Id::Tab(_) | Id::Tile(_) | Id::Light(_) | Id::Edit | Id::Input(_) | Id::MicMute)), "{sound:?}");
        // Al elegir altavoz la lista sigue abierta
        assert_eq!(q.activate(Id::Output(1)), None);
        assert!(ids(&q).contains(&Id::Output(1)));
        assert_eq!(q.activate(Id::More), Some(Act::Page("ms-settings:sound")));

        q.reset(Tab::Settings, Only::Mic);
        let mic = ids(&q);
        assert_eq!(mic.iter().filter(|i| matches!(i, Id::Input(_))).count(), 2);
        assert!(mic.contains(&Id::MicMute) && mic.contains(&Id::Heading("Micrófono")));
        assert!(!mic.iter().any(|i| matches!(i, Id::Tab(_) | Id::Tile(_) | Id::Volume | Id::Output(_) | Id::App(_))), "{mic:?}");
        assert_eq!((q.activate(Id::MicMute), q.audio.mic), (None, Some(true)));
        assert_eq!(q.activate(Id::Input(1)), None);
        assert_eq!(q.activate(Id::More), Some(Act::Page(MICROPHONE)));
        // Sin micrófonos lo dice, y el teclado no se para en lo que solo se lee
        (q.audio.inputs, q.audio.mic) = (Vec::new(), None);
        assert!(ids(&q).contains(&Id::Text("No hay ningún micrófono conectado")));
        q.key(VK_TAB, false);
        assert_eq!(q.hover, Some(Id::More));

        // Y al volver al botón de ajustes rápidos está todo
        q.reset(Tab::Settings, Only::All);
        let all = ids(&q);
        assert!(all.contains(&Id::Tab(Tab::Notices)) && all.iter().any(|i| matches!(i, Id::Tile(_))) && !all.contains(&Id::More));
    }

    #[test]
    fn the_microphone_can_be_silenced_and_set_up() {
        let mut q = full();
        let [x, y, w, h] = q.area(Id::Tile(Tile::Mic)).unwrap();
        // Por si la pantalla no da para tanto
        q.scroll = q.room();
        let y = y + TOP - q.scroll + h / 2.0;
        assert_eq!((q.hit(x + 20.0, y), q.hit(x + w - 10.0, y)), (Some(Id::Tile(Tile::Mic)), Some(Id::MicPage)));
        assert_eq!(q.activate(Id::MicPage), Some(Act::Page(MICROPHONE)));
        assert_eq!((q.activate(Id::Tile(Tile::Mic)), q.audio.mic), (None, Some(true)));
        q.editing = true;
        assert_eq!(q.area(Id::MicPage), None);
    }

    #[test]
    fn it_scrolls_when_the_screen_is_short() {
        let mut q = full();
        (q.outputs, q.mixer) = (true, true);
        q.set_limit(400.0);
        assert_eq!(q.size().1, 400.0);
        let last = *q.tiles().last().unwrap();
        assert!(q.hit(300.0, 390.0) == Some(Id::Settings));
        q.scroll = 9_999.0;
        q.keep_in_range();
        let a = q.area(Id::Tile(last)).unwrap();
        assert_eq!(q.hit(a[0] + 5.0, a[1] + 5.0 + TOP - q.scroll), Some(Id::Tile(last)));
        // Lo que ha quedado bajo las pestañas no se puede pulsar
        assert!(matches!(q.hit(EDGE + 5.0, 20.0), Some(Id::Tab(_))));
        q.set_limit(2_000.0);
        q.keep_in_range();
        assert_eq!(q.scroll, 0.0);
    }

    #[test]
    fn the_keyboard_reaches_everything_and_comes_back() {
        for tab in [Tab::Settings, Tab::Notices] {
            let mut q = full();
            q.tab = tab;
            let every: Vec<Id> = q.zones().iter().map(|z| z.id).filter(|i| !matches!(i, Id::Text(_))).collect();
            let mut seen = Vec::new();
            for _ in 0..every.len() {
                q.key(VK_TAB, false);
                seen.push(q.hover.unwrap());
            }
            assert_eq!(seen, every);
            q.key(VK_TAB, false);
            assert_eq!(q.hover, Some(every[0]));
            // Hacia abajo se llega al pie, y hacia arriba a las pestañas
            for _ in 0..40 {
                q.key(VK_DOWN, false);
            }
            assert!(matches!(q.hover, Some(Id::Edit | Id::Settings | Id::CloseAll | Id::Quiet | Id::Native)), "{:?}", q.hover);
            for _ in 0..40 {
                q.key(VK_UP, false);
            }
            assert!(matches!(q.hover, Some(Id::Tab(_))), "{:?}", q.hover);
        }
    }

    #[test]
    fn sliders_move_and_lose_their_silence() {
        let mut q = full();
        q.hover = Some(Id::Volume);
        q.key(VK_RIGHT, false);
        assert_eq!(q.audio.volume, Some((0.52, false)));
        q.key(VK_LEFT, true);
        assert_eq!(q.audio.volume, Some((0.42, false)));
        let [x, y, w, h] = q.area(Id::Volume).unwrap();
        assert!(q.press(x + w - 1.0, y + TOP + h / 2.0));
        assert_eq!(q.audio.volume, Some((1.0, false)));
        q.follow(-50.0, 0.0);
        assert_eq!(q.audio.volume, Some((0.0, false)));
        assert_eq!(q.release(0.0, 0.0), None);
        assert!(!q.dragging());
        q.activate(Id::Mute);
        assert_eq!(q.audio.volume, Some((0.0, true)));
    }

    #[test]
    fn tiles_keep_the_order_they_were_given() {
        let mut q = Quick::new("tema, -red,tema,loquesea,energia");
        assert_eq!(&q.order[..3], [(Tile::Theme, true), (Tile::Net, false), (Tile::Power, true)]);
        assert_eq!(q.order.len(), TILES.len());
        assert_eq!(Quick::new(&q.order_text()).order, q.order);
        // Sin micrófono ni los escondidos; al editar salen también estos
        assert!(!q.tiles().contains(&Tile::Net) && !q.tiles().contains(&Tile::Mic));
        q.editing = true;
        assert!(q.tiles().contains(&Tile::Net) && !q.tiles().contains(&Tile::Mic));
        q.move_tile(Tile::Theme, 2);
        assert_eq!(&q.tiles()[..3], [Tile::Net, Tile::Power, Tile::Theme]);
        q.move_tile(Tile::Theme, 0);
        assert_eq!(&q.tiles()[..3], [Tile::Theme, Tile::Net, Tile::Power]);
        q.activate(Id::Tile(Tile::Net));
        assert!(q.order.contains(&(Tile::Net, true)));
        q.hover = Some(Id::Tile(Tile::Net));
        assert_eq!(q.key(VK_RIGHT, true), Some(Act::Save));
        assert_eq!(&q.tiles()[..3], [Tile::Theme, Tile::Power, Tile::Net]);
        let last = q.tiles().len() - 1;
        q.move_tile(Tile::Theme, last);
        assert_eq!(*q.tiles().last().unwrap(), Tile::Theme);
    }

    #[test]
    fn notices_fold_and_close() {
        let mut q = full();
        q.tab = Tab::Notices;
        assert_eq!((q.count(), q.groups()), (Some(3), vec![vec![0, 2], vec![1]]));
        q.activate(Id::Group(0));
        assert!(q.area(Id::Notice(1)).is_none() && q.area(Id::Notice(2)).is_some());
        q.activate(Id::Group(0));
        q.hover = Some(Id::Notice(1));
        q.key(VK_DELETE, false);
        assert_eq!((q.count(), q.hover), (Some(2), Some(Id::Notice(3))));
        assert_eq!(q.activate(Id::Notice(2)), Some(Act::App("dos".into())));
        q.activate(Id::GroupClose(1));
        q.activate(Id::CloseAll);
        assert_eq!(q.count(), Some(0));
        assert!(q.area(Id::CloseAll).is_none());
        // Al cerrar el panel no queda nada
        q.end();
        assert_eq!(q.count(), None);
        // Sin permiso se dice y se ofrece darlo; no se inventa ninguna
        q.notices = Some(None);
        assert!(q.area(Id::Allow).is_some() && q.count() == Some(0));
    }

    #[test]
    fn long_texts_end_in_the_last_line() {
        let width = |t: &str| t.chars().count() as f32;
        assert_eq!(wrap("uno dos tres cuatro cinco", 8.0, 2, &width), ["uno dos", "tres cuatro cinco"]);
        assert_eq!(wrap("uno", 8.0, 2, &width), ["uno"]);
        assert!(wrap("  ", 8.0, 2, &width).is_empty());
        assert_eq!(wrap("larguísimapalabra corta", 8.0, 2, &width), ["larguísimapalabra", "corta"]);
    }
}
