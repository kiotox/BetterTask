//! El menú de inicio: buscador, ancladas, recientes, todas las aplicaciones y encendido.
//!
//! Aquí está su ventana, su reparto y cómo responde al ratón y al teclado. Lo que hay que
//! hacer fuera (abrir algo, apagar) lo devuelve como `Act` y lo hace el bucle principal.
//! Al cerrarse suelta la lista, los iconos y el dibujo.

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::barra::anim::{approach, Tween};
use crate::paneles::card::locate;
use crate::inicio::catalog::{self, fold, rank, MAX_PINS, MAX_RECENTS};
use crate::barra::gfx::{Gfx, Surface};
use crate::comun::paint::{Bitmap, Brush, Color, Rect};
use crate::inicio::power::{self, Power};
use crate::comun::settings::Palette;

pub const START_CLASS: PCWSTR = w!("BetterTaskStart");

// Medidas en puntos
const SIZE: (f32, f32) = (656.0, 576.0);
const LEAST: f32 = 380.0;
const EDGE: f32 = 16.0;
const SEARCH: f32 = 40.0;
const FOOT: f32 = 60.0;
/// Donde empiezan los apartados.
const BODY: f32 = 68.0;
/// Cabecera de un apartado, aire que deja abajo, y lo que ocupa retraído.
const HEAD: f32 = 32.0;
const TAIL: f32 = 4.0;
const BAR: f32 = HEAD + TAIL;
const GAP: f32 = 8.0;
const ROW: f32 = 36.0;
/// Ancho de la lista con algo al lado.
const LIST: f32 = 236.0;
const TILE: (f32, f32) = (92.0, 88.0);
const FILE: f32 = 44.0;
const BUTTON: f32 = 40.0;
/// Ancho de cada opción de encendido, en el orden de `power::ALL`.
const CHOICES: [f32; power::ALL.len()] = [72.0, 78.0, 104.0, 74.0, 68.0];
/// Lado de los iconos, en ancladas y en listas.
pub const ICONS: (f32, f32) = (32.0, 24.0);

const SLIDE: f32 = 0.200;
const FADE: f32 = 0.120;
/// Rapidez con la que los apartados cambian de tamaño: el 95 % en unos 200 ms.
const FOLD: f32 = 0.065;

/// Los tres apartados, en este orden.
const ALL: usize = 0;
const PINS: usize = 1;
const FILES: usize = 2;
const TITLES: [&str; 3] = ["Todas", "Anclado", "Recientes"];


/// Lo que se puede señalar.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What {
    /// De la lista o de los resultados: su puesto en el catálogo.
    App(usize),
    /// Buscar lo escrito en los archivos, con el explorador que esté puesto.
    Find,
    Pin(usize),
    Recent(usize),
    /// Cabecera de un apartado: lo extiende o lo retrae.
    Section(usize),
    User,
    Settings,
    Power,
    Do(Power),
}

impl What {
    /// Zonas por las que pasa el tabulador.
    fn group(self) -> u8 {
        match self {
            Self::Pin(_) => 0,
            Self::Recent(_) => 1,
            Self::App(_) | Self::Find => 2,
            Self::Section(_) => HEADERS,
            _ => FOOTER,
        }
    }

    /// Apartado al que pertenece.
    fn section(self) -> Option<usize> {
        match self {
            Self::App(_) => Some(ALL),
            Self::Pin(_) => Some(PINS),
            Self::Recent(_) => Some(FILES),
            _ => None,
        }
    }
}

const HEADERS: u8 = 3;
const FOOTER: u8 = 4;

/// Uno de los tres apartados del menú. Las zonas, en puntos: x, y, ancho y alto.
#[derive(Clone, Copy, Default)]
struct Panel {
    open: bool,
    /// Donde va, y donde se está pintando.
    to: [f32; 4],
    at: [f32; 4],
    /// Con qué ancho se reparte lo de dentro. Al retraerse conserva el que tenía.
    wide: f32,
    scroll: f32,
    scroll_to: f32,
    /// Giro de la flecha: 0, retraído; 1, extendido.
    turn: f32,
}

impl Panel {
    fn columns(&self, section: usize) -> usize {
        match section {
            ALL => if self.wide > LIST * 2.0 { 2 } else { 1 },
            PINS => ((self.wide / TILE.0) as usize).max(1),
            _ => 1,
        }
    }

    /// Sitio de un elemento dentro del apartado, sin contar el desplazamiento.
    fn cell(&self, section: usize, n: usize) -> [f32; 4] {
        let columns = self.columns(section);
        let (c, r) = ((n % columns) as f32, (n / columns) as f32);
        match section {
            ALL => {
                let wide = (self.wide - 4.0) / columns as f32;
                [c * wide + 24.0, HEAD + r * ROW, wide - 30.0, ROW]
            }
            PINS => {
                let side = (self.wide - columns as f32 * TILE.0) / 2.0;
                [side + c * TILE.0, HEAD + r * TILE.1, TILE.0, TILE.1]
            }
            _ => [6.0, HEAD + r * FILE, self.wide - 12.0, FILE],
        }
    }

    fn content(&self, section: usize, count: usize) -> f32 {
        count.div_ceil(self.columns(section)) as f32 * [ROW, TILE.1, FILE][section]
    }

    /// Alto a la vista, sin la cabecera.
    fn room(&self) -> f32 {
        (self.to[3] - BAR).max(0.0)
    }

    fn most(&self, section: usize, count: usize) -> f32 {
        if self.open { (self.content(section, count) - self.room()).max(0.0) } else { 0.0 }
    }
}

/// Reparte el sitio entre los apartados: los extendidos aprovechan el que dejan los retraídos.
/// `pins` y `files` es lo que ocuparían enteros esos dos.
fn share(open: [bool; 3], area: [f32; 4], pins: f32, files: f32) -> [[f32; 4]; 3] {
    let [x, y, w, h] = area;
    let stack = |x: f32, y: f32, w: f32, h: f32| {
        let high = match (open[PINS], open[FILES]) {
            // Los recientes se quedan con lo que sobra, pero nunca con menos de dos filas
            (true, true) => pins.min(h - GAP - files.min(BAR + FILE * 2.0)).max(BAR),
            (true, false) => h - GAP - BAR,
            _ => BAR,
        };
        let rest = if open[FILES] { h - GAP - high } else { BAR };
        ([x, y, w, high], [x, y + high + GAP, w, rest])
    };
    if !open[ALL] {
        let (p, f) = stack(x, y + BAR + GAP, w, h - BAR - GAP);
        return [[x, y, w, BAR], p, f];
    }
    if !open[PINS] && !open[FILES] {
        // Las dos cabeceras arriba, una junto a otra, y la lista a todo el ancho
        let half = (w - GAP) / 2.0;
        let list = [x, y + BAR + GAP, w, h - BAR - GAP];
        return [list, [x, y, half, BAR], [x + half + GAP, y, half, BAR]];
    }
    let (p, f) = stack(x + LIST + GAP, y, w - LIST - GAP, h);
    [[x, y, LIST, h], p, f]
}

/// Lo que hay en el pie, de izquierda a derecha: `y` es donde empieza y `w`, el ancho del menú.
fn footer(w: f32, y: f32, power: bool, powering: bool) -> Vec<(What, [f32; 4])> {
    let mut right = w - EDGE;
    let mut take = |wide: f32| {
        right -= wide;
        [right, y, wide, BUTTON]
    };
    let mut list = Vec::new();
    if power {
        list.push((What::Power, take(BUTTON)));
    }
    if power && powering {
        take(4.0);
        list.extend(power::ALL.into_iter().zip(CHOICES).rev().map(|(p, wide)| (What::Do(p), take(wide))));
    } else {
        list.push((What::Settings, take(BUTTON)));
    }
    // El nombre cede sitio a las opciones de encendido
    let left = EDGE - 4.0;
    list.push((What::User, [left, y, (right - 4.0 - left).min(200.0), BUTTON]));
    list.reverse();
    list
}

/// Lo que tiene que hacer el bucle principal.
#[derive(Clone, PartialEq, Debug)]
pub enum Act {
    App(usize),
    File(String),
    Find(String),
    User,
    Settings,
    Power(Power),
    Menu(What),
    /// Han cambiado los apartados extendidos: hay que recordarlos.
    Fold([bool; 3]),
    Close,
}

struct Spot {
    what: What,
    area: [f32; 4],
}

struct App {
    name: HSTRING,
    folded: String,
    id: String,
    target: String,
    icons: Option<(Bitmap, Bitmap)>,
}

struct File {
    name: HSTRING,
    when: HSTRING,
    path: String,
    icon: Option<Bitmap>,
}

struct Pin {
    id: String,
    /// Dónde se está pintando dentro de su apartado, camino de su sitio.
    at: Option<[f32; 2]>,
}

struct Fonts {
    search: IDWriteTextFormat,
    head: IDWriteTextFormat,
    name: IDWriteTextFormat,
    tile: IDWriteTextFormat,
    small: IDWriteTextFormat,
    side: IDWriteTextFormat,
    center: IDWriteTextFormat,
    glyph: IDWriteTextFormat,
}

struct Drag {
    id: String,
    /// Punto de la casilla por el que se ha cogido.
    grab: (f32, f32),
    before: Vec<String>,
}

pub struct Start {
    pub hwnd: HWND,
    /// Isla junto a la que se abre.
    pub bar: HWND,
    /// Tiene que recibir el teclado en cuanto se vea.
    pub take_focus: bool,
    scale: f32,
    size: (f32, f32),
    surface: Option<Surface>,
    fonts: Option<Fonts>,
    apps: Vec<App>,
    files: Vec<File>,
    pins: Vec<Pin>,
    user: HSTRING,
    query: String,
    /// Puestos del catálogo que encajan con lo escrito.
    found: Vec<usize>,
    spots: Vec<Spot>,
    sel: Option<What>,
    panels: [Panel; 3],
    /// Desplazamiento de los resultados de la búsqueda.
    scroll: f32,
    scroll_to: f32,
    /// El botón de encendido va aquí, y no en una isla.
    power: bool,
    /// Con las opciones de encendido a la vista, y la que espera la segunda pulsación.
    powering: bool,
    armed: Option<Power>,
    pressed: Option<(What, POINT)>,
    drag: Option<Drag>,
    mouse: Option<POINT>,
    loading: bool,
    dirty: bool,
    stale: bool,
    shown: bool,
    open: bool,
    from: (f32, f32),
    to: (f32, f32),
    slide: Tween,
    alpha: Tween,
}

impl Start {
    pub fn new() -> Result<Self> {
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
                START_CLASS, w!("Inicio"), WS_POPUP, 0, 0, 0, 0, None, None, None, None,
            )?
        };
        unsafe {
            let round = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as *const _, 4);
        }
        Ok(Self {
            hwnd,
            bar: HWND::default(),
            take_focus: false,
            scale: 1.0,
            size: SIZE,
            surface: None,
            fonts: None,
            apps: Vec::new(),
            files: Vec::new(),
            pins: Vec::new(),
            user: HSTRING::new(),
            query: String::new(),
            found: Vec::new(),
            spots: Vec::new(),
            sel: None,
            panels: Default::default(),
            scroll: 0.0,
            scroll_to: 0.0,
            power: true,
            powering: false,
            armed: None,
            pressed: None,
            drag: None,
            mouse: None,
            loading: false,
            dirty: false,
            stale: false,
            shown: false,
            open: false,
            from: (0.0, 0.0),
            to: (0.0, 0.0),
            slide: Tween::at(1.0),
            alpha: Tween::at(0.0),
        })
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Tamaño de los iconos a esa escala, en píxeles.
    pub fn icon_sizes(scale: f32) -> (i32, i32) {
        ((ICONS.0 * scale).round() as i32, (ICONS.1 * scale).round() as i32)
    }

    /// Lo abre junto a `near`, la isla, centrado en `center`, con esos apartados extendidos y
    /// con el botón de encendido o sin él.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        &mut self, gfx: &Gfx, bar: HWND, scale: f32, center: f32, near: &RECT, below: bool, monitor: &RECT,
        sections: [bool; 3], power: bool,
    ) -> Result<()> {
        self.drop_now(gfx);
        self.power = power;
        self.scale = scale;
        self.bar = bar;
        gfx.keep_text(400);
        self.fonts = Some(fonts(gfx, scale)?);
        self.user = power::user_name().into();
        self.pins = catalog::pins().into_iter().map(|id| Pin { id, at: None }).collect();
        self.loading = !self.load(gfx);

        // Con la isla en medio de la pantalla puede no caber entero: se acorta
        let room = (near.top - monitor.top).max(monitor.bottom - near.bottom) as f32 - 18.0 * scale;
        let width = (SIZE.0 * scale).min((monitor.right - monitor.left) as f32 - 16.0 * scale);
        self.size = (width.round(), (SIZE.1 * scale).min(room).max(LEAST * scale).round());
        self.surface = Some(Surface::new(self.size.0 as i32, self.size.1 as i32)?);
        let (x, y, down) = locate(self.size, center, near, below, monitor, scale);
        self.to = (x, y);
        self.from = (x, y + if down { -12.0 } else { 12.0 } * scale);
        self.slide = Tween::at(0.0);
        self.slide.go(1.0, SLIDE);
        self.alpha = Tween::at(0.0);
        self.alpha.go(1.0, FADE);
        self.open = true;
        self.panels = sections.map(|open| Panel { open, ..Default::default() });
        self.lay();
        self.settle();
        Ok(())
    }

    /// Lee el catálogo guardado. Devuelve si lo había.
    fn load(&mut self, gfx: &Gfx) -> bool {
        let sizes = Self::icon_sizes(self.scale);
        let Some(list) = catalog::load(sizes) else { return false };
        self.apps = list
            .into_iter()
            .map(|e| App {
                folded: fold(&e.name),
                name: e.name.into(),
                id: e.id,
                target: e.target,
                icons: e.icons.and_then(|(a, b)| Some((gfx.upload(a, sizes.0, sizes.0)?, gfx.upload(b, sizes.1, sizes.1)?))),
            })
            .collect();
        true
    }

    /// Llega lo que ha averiguado el ayudante.
    pub fn news(&mut self, gfx: &Gfx, changed: bool, files: Vec<catalog::Recent>) {
        if !self.open {
            return;
        }
        if changed || self.loading {
            let chosen = |s: &Self| match s.sel {
                Some(What::App(i)) => s.apps.get(i).map(|a| a.id.clone()),
                _ => None,
            };
            let id = chosen(self);
            if self.load(gfx) {
                self.search();
                if let Some(id) = id {
                    self.sel = self.apps.iter().position(|a| a.id == id).map(What::App);
                }
            }
            self.loading = false;
        }
        let side = Self::icon_sizes(self.scale).1;
        self.files = files
            .into_iter()
            .map(|f| File {
                name: f.name.into(),
                when: f.when.into(),
                path: f.path,
                icon: f.icon.and_then(|i| gfx.upload(i, side, side)),
            })
            .collect();
        self.lay();
    }

    pub fn close(&mut self) {
        if self.open {
            self.open = false;
            self.take_focus = false;
            (self.pressed, self.drag) = (None, None);
            self.alpha.go(0.0, FADE);
        }
    }

    /// Oculta la ventana y suelta todo.
    pub fn drop_now(&mut self, gfx: &Gfx) {
        if self.shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        if self.fonts.take().is_some() {
            gfx.keep_text(0);
        }
        self.surface = None;
        self.apps = Vec::new();
        self.files = Vec::new();
        self.pins = Vec::new();
        self.found = Vec::new();
        self.spots = Vec::new();
        self.query = String::new();
        (self.sel, self.pressed, self.drag, self.mouse, self.armed) = (None, None, None, None, None);
        (self.scroll, self.scroll_to) = (0.0, 0.0);
        (self.powering, self.loading, self.shown, self.open, self.dirty, self.stale, self.take_focus) =
            (false, false, false, false, false, false, false);
        self.alpha = Tween::at(0.0);
    }

    pub fn app(&self, i: usize) -> Option<(&HSTRING, &str, &str)> {
        self.apps.get(i).map(|a| (&a.name, a.id.as_str(), a.target.as_str()))
    }

    fn index(&self, id: &str) -> Option<usize> {
        self.apps.iter().position(|a| a.id == id)
    }

    /// La aplicación que hay detrás de una anclada o de una fila.
    pub fn app_of(&self, what: What) -> Option<usize> {
        match what {
            What::App(i) => Some(i),
            What::Pin(i) => self.index(&self.pins.get(i)?.id),
            _ => None,
        }
    }

    pub fn pinned(&self, app: usize) -> bool {
        self.apps.get(app).is_some_and(|a| self.pins.iter().any(|p| p.id == a.id))
    }

    pub fn can_pin(&self) -> bool {
        self.pins.len() < MAX_PINS
    }

    pub fn toggle_pin(&mut self, app: usize) {
        let Some(id) = self.apps.get(app).map(|a| a.id.clone()) else { return };
        match self.pins.iter().position(|p| p.id == id) {
            Some(i) => drop(self.pins.remove(i)),
            None if self.can_pin() => self.pins.push(Pin { id, at: None }),
            None => return,
        }
        self.sel = None;
        self.save_pins();
        self.lay();
    }

    fn save_pins(&self) {
        catalog::save_pins(&self.pins.iter().map(|p| p.id.clone()).collect::<Vec<_>>());
    }

    // --------------------------------------------------------------- reparto

    fn points(&self) -> (f32, f32) {
        (self.size.0 / self.scale, self.size.1 / self.scale)
    }

    /// Zona de los apartados o de los resultados, en puntos: arriba y abajo.
    fn window(&self) -> (f32, f32) {
        (BODY, self.points().1 - FOOT - 8.0)
    }

    fn most_scroll(&self) -> f32 {
        let (top, bottom) = self.window();
        ((self.found.len() + 1) as f32 * ROW - (bottom - top)).max(0.0)
    }

    /// Lo que hay en un apartado, en el orden en que se enseña.
    fn items(&self, section: usize) -> Vec<What> {
        match section {
            ALL => (0..self.apps.len()).map(What::App).collect(),
            PINS => (0..self.pins.len()).filter(|i| self.index(&self.pins[*i].id).is_some()).map(What::Pin).collect(),
            _ => (0..self.files.len().min(MAX_RECENTS)).map(What::Recent).collect(),
        }
    }

    /// Reparte los apartados según los que estén extendidos.
    fn share_out(&mut self) {
        let (w, _) = self.points();
        let (top, bottom) = self.window();
        let open = self.panels.map(|p| p.open);
        let counts = [ALL, PINS, FILES].map(|s| self.items(s).len());
        // Lo que ocuparían las ancladas depende del ancho, y ese solo depende de la lista
        let wide = w - EDGE * 2.0 - if open[ALL] { LIST + GAP } else { 0.0 };
        let need = |s: usize| BAR + Panel { wide, ..Default::default() }.content(s, counts[s].max(1));
        let rects = share(open, [EDGE, top, w - EDGE * 2.0, bottom - top], need(PINS), need(FILES));
        for (s, (panel, to)) in self.panels.iter_mut().zip(rects).enumerate() {
            panel.to = to;
            if panel.open || panel.wide == 0.0 {
                panel.wide = to[2];
            }
            let most = panel.most(s, counts[s]);
            (panel.scroll, panel.scroll_to) = (panel.scroll.clamp(0.0, most), panel.scroll_to.clamp(0.0, most));
        }
    }

    /// Los apartados saltan a su sitio, sin animación.
    fn settle(&mut self) {
        for p in &mut self.panels {
            (p.at, p.turn) = (p.to, if p.open { 1.0 } else { 0.0 });
        }
    }

    fn toggle(&mut self, section: usize) -> Act {
        self.panels[section].open = !self.panels[section].open;
        self.lay();
        self.sel = Some(What::Section(section));
        Act::Fold(self.panels.map(|p| p.open))
    }

    /// Coloca todo lo que se puede señalar, en puntos.
    fn lay(&mut self) {
        let (w, h) = self.points();
        self.scroll_to = self.scroll_to.clamp(0.0, self.most_scroll());
        self.scroll = self.scroll.clamp(0.0, self.most_scroll());
        self.share_out();
        let (top, _) = self.window();
        let mut spots = Vec::new();
        let y = |i: usize| top + i as f32 * ROW - self.scroll;
        if self.query.is_empty() {
            for (s, p) in self.panels.iter().enumerate() {
                spots.push(Spot { what: What::Section(s), area: [p.to[0], p.to[1], p.to[2], if p.open { HEAD } else { BAR }] });
                for (n, what) in self.items(s).into_iter().enumerate().filter(|_| p.open) {
                    let [x, y, w, h] = p.cell(s, n);
                    spots.push(Spot { what, area: [p.to[0] + x, p.to[1] + y - p.scroll, w, h] });
                }
            }
        } else {
            let rows = self.found.iter().map(|i| What::App(*i)).chain([What::Find]);
            spots.extend(rows.enumerate().map(|(n, what)| Spot { what, area: [EDGE, y(n), w - EDGE * 2.0, ROW] }));
        }
        let foot = h - FOOT + (FOOT - BUTTON) / 2.0;
        spots.extend(footer(w, foot, self.power, self.powering).into_iter().map(|(what, area)| Spot { what, area }));
        self.spots = spots;
        // Lo señalado puede haber dejado de existir
        if self.sel.is_some_and(|s| self.area(s).is_none()) {
            self.sel = None;
        }
        self.dirty = true;
    }

    fn area(&self, what: What) -> Option<[f32; 4]> {
        self.spots.iter().find(|s| s.what == what).map(|s| s.area)
    }

    /// Hueco, arriba y abajo, por el que se desplaza algo; nada si está siempre a la vista.
    fn view(&self, what: What) -> Option<(f32, f32)> {
        if !self.query.is_empty() {
            return (what.group() == 2).then(|| self.window());
        }
        let p = &self.panels[what.section()?];
        Some((p.to[1] + HEAD, p.to[1] + HEAD + p.room()))
    }

    /// Lo que se desplaza puede haber quedado fuera de la vista.
    fn visible(&self, spot: &Spot) -> bool {
        let middle = spot.area[1] + spot.area[3] / 2.0;
        self.view(spot.what).is_none_or(|(top, bottom)| middle > top && middle < bottom)
    }

    /// Dónde abrir el menú de una aplicación: en el ratón o, si no está encima, en ella.
    pub fn menu_point(&self, what: What, mouse: POINT) -> POINT {
        let local = POINT { x: mouse.x - self.to.0 as i32, y: mouse.y - self.to.1 as i32 };
        if self.hit(local) == Some(what) {
            return mouse;
        }
        let [x, y, w, h] = self.area(what).unwrap_or_default();
        POINT { x: (self.to.0 + (x + w / 2.0) * self.scale) as i32, y: (self.to.1 + (y + h / 2.0) * self.scale) as i32 }
    }

    fn hit(&self, at: POINT) -> Option<What> {
        let (x, y) = (at.x as f32 / self.scale, at.y as f32 / self.scale);
        self.spots
            .iter()
            .filter(|s| self.view(s.what).is_none_or(|(top, bottom)| y >= top && y < bottom))
            .find(|s| x >= s.area[0] && x < s.area[0] + s.area[2] && y >= s.area[1] && y < s.area[1] + s.area[3])
            .map(|s| s.what)
    }

    // --------------------------------------------------------------- escribir

    fn search(&mut self) {
        let query = fold(self.query.trim());
        let mut found: Vec<(u32, usize)> =
            self.apps.iter().enumerate().filter_map(|(i, a)| Some((rank(&a.folded, &query)?, i))).collect();
        // Mismo parecido: por orden alfabético, que es como vienen
        found.sort();
        self.found = found.into_iter().map(|f| f.1).collect();
        (self.scroll, self.scroll_to) = (0.0, 0.0);
        self.sel = match self.query.trim() {
            "" => None,
            _ => Some(self.found.first().map_or(What::Find, |i| What::App(*i))),
        };
    }

    fn typed(&mut self) {
        // Con solo espacios no hay nada que buscar
        if self.query.trim().is_empty() {
            self.query.clear();
        }
        (self.powering, self.armed) = (false, None);
        self.search();
        self.lay();
    }

    pub fn char(&mut self, c: char) -> Option<Act> {
        if !self.open || c.is_control() || self.query.chars().count() >= 60 {
            return None;
        }
        // El espacio pulsa la cabecera señalada, como en cualquier botón
        if let (' ', "", Some(What::Section(s))) = (c, self.query.as_str(), self.sel) {
            return Some(self.toggle(s));
        }
        self.query.push(c);
        self.typed();
        None
    }

    /// Una tecla que no escribe.
    pub fn key(&mut self, key: VIRTUAL_KEY, ctrl: bool, shift: bool) -> Option<Act> {
        if !self.open {
            return None;
        }
        match key {
            VK_RETURN => return self.sel.and_then(|s| self.act(s)),
            VK_BACK if ctrl => {
                let left = self.query.trim_end().rfind(' ').map_or(0, |i| i + 1);
                self.query.truncate(left);
                self.typed();
            }
            VK_BACK => {
                if self.query.pop().is_some() {
                    self.typed();
                }
            }
            VK_TAB => self.tab(shift),
            VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT => self.arrow(key),
            VK_HOME | VK_END | VK_PRIOR | VK_NEXT => self.jump(key),
            VK_APPS => return self.sel.filter(|s| self.app_of(*s).is_some()).map(Act::Menu),
            VK_F10 if shift => return self.sel.filter(|s| self.app_of(*s).is_some()).map(Act::Menu),
            _ => {}
        }
        None
    }

    fn select(&mut self, what: What) {
        if self.sel == Some(what) {
            return;
        }
        self.sel = Some(what);
        if !matches!(what, What::Do(p) if self.armed == Some(p)) {
            self.armed = None;
        }
        // Lo señalado con el teclado, siempre a la vista
        if let (Some((top, bottom)), Some([_, y, _, h])) = (self.view(what), self.area(what)) {
            let (now, most) = (self.scroll, self.most_scroll());
            let fit = |now: f32, to: f32, most: f32| {
                let y = y + now - top;
                to.max(y + h - (bottom - top)).min(y).clamp(0.0, most)
            };
            match what.section().filter(|_| self.query.is_empty()) {
                Some(s) => {
                    let count = self.items(s).len();
                    let p = &mut self.panels[s];
                    p.scroll_to = fit(p.scroll, p.scroll_to, p.most(s, count));
                }
                None => self.scroll_to = fit(now, self.scroll_to, most),
            }
        }
        self.dirty = true;
    }

    fn tab(&mut self, back: bool) {
        let mut groups: Vec<u8> = self.spots.iter().map(|s| s.what.group()).collect();
        groups.sort();
        groups.dedup();
        let now = self.sel.and_then(|s| groups.iter().position(|g| *g == s.group()));
        let n = groups.len();
        let next = match (now, back) {
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
            (None, false) => 0,
            (None, true) => n - 1,
        };
        let first = self.spots.iter().filter(|s| s.what.group() == groups[next]).find(|s| self.visible(s)).map(|s| s.what);
        if let Some(what) = first {
            self.select(what);
        }
    }

    /// Va a lo más cercano en esa dirección; arriba y abajo, primero sin salir de la zona.
    fn arrow(&mut self, key: VIRTUAL_KEY) {
        let Some((now, [x, y, w, h])) = self.sel.and_then(|s| Some((s, self.area(s)?))) else {
            let first = self.spots.iter().min_by_key(|s| s.what.group()).map(|s| s.what);
            return first.into_iter().for_each(|f| self.select(f));
        };
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        let upright = key == VK_UP || key == VK_DOWN;
        let sign = if key == VK_UP || key == VK_LEFT { -1.0 } else { 1.0 };
        let near = |mate: bool| {
            let far = |s: &&Spot| {
                let (dx, dy) = (s.area[0] + s.area[2] / 2.0 - cx, s.area[1] + s.area[3] / 2.0 - cy);
                let (along, across) = if upright { (dy * sign, dx.abs()) } else { (dx * sign, dy.abs()) };
                (along > 1.0).then_some(along + across * 2.0)
            };
            self.spots
                .iter()
                .filter(|s| s.what != now && if mate { s.what.group() == now.group() } else { self.visible(s) })
                .filter_map(|s| Some((far(&s)?, s.what)))
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|f| f.1)
        };
        // De una cabecera se entra en su apartado, no se salta a la siguiente
        if let Some(what) = near(true).filter(|_| now.group() != HEADERS).or_else(|| near(false)) {
            self.select(what);
        }
    }

    fn jump(&mut self, key: VIRTUAL_KEY) {
        let rows: Vec<What> = self.spots.iter().map(|s| s.what).filter(|w| w.group() == 2).collect();
        if rows.is_empty() {
            return;
        }
        let now = rows.iter().position(|r| Some(*r) == self.sel);
        let last = rows.len() - 1;
        let to = match key {
            VK_HOME => 0,
            VK_END => last,
            VK_PRIOR => now.unwrap_or(0).saturating_sub(8),
            _ => now.map_or(0, |i| i + 8).min(last),
        };
        self.select(rows[to]);
    }

    /// Lo que pasa al pulsar algo.
    fn act(&mut self, what: What) -> Option<Act> {
        match what {
            What::App(_) | What::Pin(_) => self.app_of(what).map(Act::App),
            What::Find => Some(Act::Find(self.query.trim().to_string())),
            What::Recent(i) => self.files.get(i).map(|f| Act::File(f.path.clone())),
            What::Section(s) => Some(self.toggle(s)),
            What::User => Some(Act::User),
            What::Settings => Some(Act::Settings),
            What::Power => {
                (self.powering, self.armed) = (!self.powering, None);
                self.lay();
                None
            }
            What::Do(p) if p.asks() && self.armed != Some(p) => {
                self.armed = Some(p);
                self.dirty = true;
                None
            }
            What::Do(p) => Some(Act::Power(p)),
        }
    }

    // ------------------------------------------------------------------ ratón

    pub fn pointer(&mut self, at: POINT) {
        // Al abrirse o desplazarse la lista llegan avisos sin que el ratón se mueva
        if !self.open || self.mouse.replace(at).is_none_or(|m| m == at) {
            return;
        }
        if self.drag.is_some() {
            return self.drag_to(at);
        }
        if let Some((What::Pin(i), from)) = self.pressed {
            let far = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
            if (at.x - from.x).abs() > far.0 || (at.y - from.y).abs() > far.1 {
                if let (Some(pin), Some(a)) = (self.pins.get(i), self.area(What::Pin(i))) {
                    let grab = (from.x as f32 / self.scale - a[0], from.y as f32 / self.scale - a[1]);
                    let before = self.pins.iter().map(|p| p.id.clone()).collect();
                    self.drag = Some(Drag { id: pin.id.clone(), grab, before });
                    return self.drag_to(at);
                }
            }
        }
        match self.hit(at) {
            Some(what) => {
                if self.sel != Some(what) {
                    if self.armed.is_some_and(|p| what != What::Do(p)) {
                        self.armed = None;
                    }
                    self.sel = Some(what);
                    self.dirty = true;
                }
            }
            None => self.unpoint(),
        }
    }

    /// El ratón no está sobre nada. Con algo escrito se conserva lo que abriría Intro.
    pub fn unpoint(&mut self) {
        if self.query.is_empty() && self.sel.is_some() {
            (self.sel, self.armed) = (None, None);
            self.dirty = true;
        }
    }

    pub fn down(&mut self, at: POINT) {
        self.pressed = self.hit(at).map(|w| (w, at));
    }

    /// Devuelve también si había que soltar el ratón.
    pub fn up(&mut self, at: POINT) -> Option<Act> {
        let pressed = self.pressed.take();
        if self.drag.take().is_some() {
            self.save_pins();
            self.lay();
            return None;
        }
        let hit = self.hit(at)?;
        if pressed.is_some_and(|p| p.0 == hit) { self.act(hit) } else { None }
    }

    pub fn right_up(&mut self, at: POINT) -> Option<Act> {
        let hit = self.hit(at)?;
        self.app_of(hit)?;
        self.sel = Some(hit);
        self.dirty = true;
        Some(Act::Menu(hit))
    }

    /// Otro programa se ha quedado con el ratón, o se ha pulsado Esc: el orden vuelve a ser el de antes.
    /// Devuelve si se estaba arrastrando algo.
    pub fn cancel_drag(&mut self) -> bool {
        self.pressed = None;
        let Some(drag) = self.drag.take() else { return false };
        self.pins.sort_by_key(|p| drag.before.iter().position(|b| *b == p.id));
        self.lay();
        true
    }

    fn drag_to(&mut self, at: POINT) {
        let Some(drag) = &self.drag else { return };
        let (x, y) = (at.x as f32 / self.scale - drag.grab.0, at.y as f32 / self.scale - drag.grab.1);
        let id = drag.id.clone();
        let shown: Vec<usize> = self.spots.iter().filter_map(|s| if let What::Pin(i) = s.what { Some(i) } else { None }).collect();
        let Some(from) = self.pins.iter().position(|p| p.id == id) else { return };
        let (w, h) = self.points();
        let panel = &self.panels[PINS];
        // Dentro del apartado, como se guarda
        let (x, y) = (x.clamp(0.0, w - TILE.0) - panel.to[0], y.clamp(0.0, h - TILE.1) - panel.to[1] + panel.scroll);
        let ([left, top, ..], columns) = (panel.cell(PINS, 0), panel.columns(PINS));
        let column = ((x - left) / TILE.0).round().clamp(0.0, columns as f32 - 1.0) as usize;
        let row = ((y - top) / TILE.1).round().max(0.0) as usize;
        let Some(to) = shown.get(row * columns + column).or(shown.last()).copied() else { return };
        let mut pin = self.pins.remove(from);
        pin.at = Some([x, y]);
        self.pins.insert(to, pin);
        self.lay();
        self.sel = Some(What::Pin(to));
    }

    pub fn wheel(&mut self, delta: i32) {
        let by = delta as f32 / 120.0 * ROW * 3.0;
        self.dirty = true;
        if !self.query.is_empty() {
            self.scroll_to = (self.scroll_to - by).clamp(0.0, self.most_scroll());
            return;
        }
        // El apartado que hay debajo del ratón; si en él cabe todo, la lista
        let at = self.mouse.map(|m| (m.x as f32 / self.scale, m.y as f32 / self.scale));
        let inside = |p: &Panel| at.is_some_and(|(x, y)| x >= p.to[0] && x < p.to[0] + p.to[2] && y >= p.to[1] && y < p.to[1] + p.to[3]);
        let most = [ALL, PINS, FILES].map(|s| self.panels[s].most(s, self.items(s).len()));
        let s = (0..3).find(|s| inside(&self.panels[*s]) && most[*s] > 0.0).unwrap_or(ALL);
        self.panels[s].scroll_to = (self.panels[s].scroll_to - by).clamp(0.0, most[s]);
    }

    // ----------------------------------------------------------------- dibujo

    /// Avanza la animación. Devuelve si queda movimiento.
    pub fn step(&mut self, gfx: &Gfx, dt: f32, animate: bool) -> bool {
        if self.surface.is_none() {
            return false;
        }
        let mut moving = false;
        if self.scroll != self.scroll_to {
            if !animate {
                self.scroll = self.scroll_to;
            } else {
                moving |= approach(&mut self.scroll, self.scroll_to, dt, 0.055, 0.3);
            }
            self.lay();
        }
        let mut scrolled = false;
        for p in &mut self.panels {
            let turn = if p.open { 1.0 } else { 0.0 };
            if !animate {
                self.dirty |= p.at != p.to || p.turn != turn;
                scrolled |= p.scroll != p.scroll_to;
                (p.at, p.turn, p.scroll) = (p.to, turn, p.scroll_to);
                continue;
            }
            let mut folding = approach(&mut p.turn, turn, dt, FOLD, 0.01);
            for i in 0..4 {
                folding |= approach(&mut p.at[i], p.to[i], dt, FOLD, 0.3);
            }
            let sliding = approach(&mut p.scroll, p.scroll_to, dt, 0.055, 0.3);
            scrolled |= sliding;
            self.dirty |= folding;
            moving |= folding || sliding;
        }
        if scrolled {
            self.lay();
        }
        let dragged = self.drag.as_ref().map(|d| d.id.clone());
        let panel = self.panels[PINS];
        for (n, what) in self.items(PINS).into_iter().enumerate() {
            let What::Pin(i) = what else { continue };
            let pin = &mut self.pins[i];
            if dragged.as_ref() == Some(&pin.id) {
                continue;
            }
            let [x, y, ..] = panel.cell(PINS, n);
            match &mut pin.at {
                Some(at) if animate && *at != [x, y] => {
                    moving |= approach(&mut at[0], x, dt, 0.060, 0.3) | approach(&mut at[1], y, dt, 0.060, 0.3);
                    self.dirty = true;
                }
                at => *at = Some([x, y]),
            }
        }
        if self.slide.done() && self.alpha.done() && self.shown {
            return moving;
        }
        if animate {
            self.slide.step(dt);
            self.alpha.step(dt);
        } else {
            self.slide.snap();
            self.alpha.snap();
        }
        if self.alpha.done() && self.alpha.to() == 0.0 {
            self.drop_now(gfx);
            return false;
        }
        let t = self.slide.value();
        let at = |a: f32, b: f32| (a + (b - a) * t).round() as i32;
        unsafe {
            let alpha = (self.alpha.value() * 255.0).round() as u8;
            let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA);
            let show = if self.shown { SET_WINDOW_POS_FLAGS(0) } else { SWP_SHOWWINDOW };
            let (x, y) = (at(self.from.0, self.to.0), at(self.from.1, self.to.1));
            let (w, h) = (self.size.0 as i32, self.size.1 as i32);
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | show);
        }
        self.stale |= !std::mem::replace(&mut self.shown, true);
        moving || !(self.slide.done() && self.alpha.done())
    }

    pub fn repaint(&mut self) {
        self.stale = true;
    }

    /// Ha cambiado el tema.
    pub fn recolor(&mut self) {
        self.dirty = true;
    }

    pub fn paint(&mut self, gfx: &Gfx, p: &Palette) {
        let (Some(surface), Some(fonts)) = (&self.surface, &self.fonts) else { return };
        if std::mem::take(&mut self.dirty) {
            gfx.on(surface, p, self.scale, || self.draw(gfx, p, fonts));
            crate::paneles::card::style_border(self.hwnd, p);
            self.stale = true;
        }
        if self.stale && self.shown {
            surface.copy_to(self.hwnd);
            self.stale = false;
            if std::mem::take(&mut self.take_focus) {
                unsafe {
                    let _ = SetForegroundWindow(self.hwnd);
                }
            }
        }
    }

    fn draw(&self, gfx: &Gfx, p: &Palette, f: &Fonts) {
        let s = self.scale;
        let (w, h) = self.points();
        let brush = Brush::new(p.text);
        let r = |x: f32, y: f32, w: f32, h: f32| Rect { left: x * s, top: y * s, right: (x + w) * s, bottom: (y + h) * s };
        let pill = |x: f32, y: f32, w: f32, h: f32, radius: f32, c: Color| {
            brush.set(c);
            gfx.round(&r(x, y, w, h), radius * s, &brush);
        };
        let text = |t: &HSTRING, font: &IDWriteTextFormat, area: Rect, c: Color| {
            brush.set(c);
            gfx.text(t, font, &area, &brush);
        };
        // Los iconos, sobre píxeles enteros para que salgan nítidos
        let icon = |i: Option<&Bitmap>, x: f32, y: f32, side: f32| match i {
            Some(i) => {
                let (l, t, size) = ((x * s).round(), (y * s).round(), i.size());
                gfx.icon(i, Rect { left: l, top: t, right: l + size.0, bottom: t + size.1 }, 1.0);
            }
            None => pill(x + 2.0, y + 2.0, side - 4.0, side - 4.0, 6.0, p.hover),
        };
        let lit = |what: What| self.sel == Some(what);

        // Buscador
        pill(EDGE, EDGE, w - EDGE * 2.0, SEARCH, 12.0, p.line);
        pill(EDGE + 1.0, EDGE + 1.0, w - EDGE * 2.0 - 2.0, SEARCH - 2.0, 11.0, p.back);
        pill(EDGE + 1.0, EDGE + 1.0, w - EDGE * 2.0 - 2.0, SEARCH - 2.0, 11.0, Color { a: p.hover.a * 0.6, ..p.hover });
        text(&"\u{E721}".into(), &f.glyph, r(EDGE + 4.0, EDGE, 36.0, SEARCH), p.muted);
        let line = r(EDGE + 42.0, EDGE, w - EDGE * 2.0 - 58.0, SEARCH);
        if self.query.is_empty() {
            text(&"Escribe para buscar".into(), &f.search, Rect { left: line.left + 5.0 * s, ..line }, p.muted);
        } else {
            text(&HSTRING::from(self.query.as_str()), &f.search, line, p.text);
        }
        // Cursor fijo: uno que parpadee obligaría a despertar todo el tiempo
        let wide = gfx.width(&HSTRING::from(self.query.as_str()), &f.search).min(line.right - line.left);
        brush.set(p.accent);
        let x = (line.left + wide + 1.0 * s).round();
        gfx.round(&Rect { left: x, top: (EDGE + 11.0) * s, right: x + (1.5 * s).round(), bottom: (EDGE + SEARCH - 11.0) * s }, 0.0, &brush);

        // Una aplicación de la lista o de los resultados
        let row = |what: What, app: &App, [x, y, wide, tall]: [f32; 4]| {
            if lit(what) {
                pill(x, y + 1.0, wide, tall - 2.0, 8.0, p.hover);
            }
            icon(app.icons.as_ref().map(|i| &i.1), x + 8.0, y + (tall - ICONS.1) / 2.0, ICONS.1);
            text(&app.name, &f.name, r(x + 42.0, y, wide - 46.0, tall), p.text);
        };
        // Por dónde va lo que no cabe
        let bar = |x: f32, top: f32, tall: f32, scroll: f32, most: f32| {
            if most > 0.0 && tall > 24.0 {
                let part = (tall * tall / (tall + most)).max(24.0);
                pill(x, top + (tall - part) * scroll / most, 3.0, part, 1.5, Color { a: p.hover.a * 2.0, ..p.hover });
            }
        };

        if !self.query.is_empty() {
            let (top, bottom) = self.window();
            gfx.within(&r(0.0, top, w, bottom - top), || {
                for spot in self.spots.iter().filter(|s| s.what.group() == 2 && self.visible(s)) {
                    let [x, y, wide, tall] = spot.area;
                    if let What::App(i) = spot.what {
                        row(spot.what, &self.apps[i], spot.area);
                        continue;
                    }
                    if lit(spot.what) {
                        pill(x, y + 1.0, wide, tall - 2.0, 8.0, p.hover);
                    }
                    text(&"\u{E721}".into(), &f.glyph, r(x + 8.0, y, ICONS.1, tall), p.muted);
                    let label = format!("Buscar «{}» en los archivos", self.query.trim());
                    text(&label.into(), &f.name, r(x + 42.0, y, wide - 50.0, tall), p.text);
                }
            });
            bar(w - EDGE + 6.0, top, bottom - top, self.scroll, self.most_scroll());
        }

        // Los apartados, cada uno en su tarjeta. Lo de dentro se mueve con ella y no se sale
        let dragged = |what: What| matches!((what, &self.drag), (What::Pin(i), Some(d)) if self.pins[i].id == d.id);
        let tile = |i: usize, x: f32, y: f32| {
            let Some(app) = self.index(&self.pins[i].id).map(|a| &self.apps[a]) else { return };
            if lit(What::Pin(i)) {
                pill(x + 2.0, y, TILE.0 - 4.0, TILE.1 - 4.0, 10.0, p.hover);
            }
            icon(app.icons.as_ref().map(|i| &i.0), x + (TILE.0 - ICONS.0) / 2.0, y + 10.0, ICONS.0);
            text(&app.name, &f.tile, r(x + 6.0, y + 48.0, TILE.0 - 12.0, 32.0), p.text);
        };
        for (s, panel) in self.panels.iter().enumerate().filter(|_| self.query.is_empty()) {
            // Píxeles enteros: así los textos ya formados valen en todos los fotogramas
            let [px, py, pw, ph] = panel.at.map(|v| (v * self.scale).round() / self.scale);
            pill(px, py, pw, ph, 12.0, Color { a: p.hover.a * 0.45, ..p.hover });
            if lit(What::Section(s)) {
                pill(px + 2.0, py + 2.0, pw - 4.0, BAR - 4.0, 10.0, p.hover);
            }
            text(&TITLES[s].into(), &f.head, r(px + 14.0, py, 120.0, BAR), if lit(What::Section(s)) { p.text } else { p.muted });
            // Hacia arriba lo recoge, hacia abajo lo extiende: gira al cambiar
            let (cx, cy, up) = ((px + pw - 20.0) * self.scale, (py + BAR / 2.0) * self.scale, (panel.turn * 4.0 - 2.0) * self.scale);
            brush.set(if lit(What::Section(s)) { p.text } else { p.muted });
            let half = 4.5 * self.scale;
            gfx.line(&[(cx - half, cy + up), (cx, cy - up), (cx + half, cy + up)], 1.5 * self.scale, &brush);
            let (top, tall) = (py + HEAD, ph - BAR);
            if tall < 1.0 {
                continue;
            }
            let items = self.items(s);
            let scroll = (panel.scroll * self.scale).round() / self.scale;
            gfx.within(&r(px, top, pw, tall), || {
                let empty = match s {
                    _ if self.loading && s != FILES => "Leyendo tus aplicaciones…",
                    PINS => "Clic derecho en una aplicación para anclarla en Inicio",
                    FILES => "Aquí saldrán tus últimos archivos",
                    _ => "",
                };
                if items.is_empty() {
                    text(&empty.into(), &f.name, r(px + 14.0, top, pw - 28.0, ROW), p.muted);
                }
                let mut letter = ' ';
                for (n, what) in items.iter().enumerate() {
                    let [x, y, wide, high] = panel.cell(s, n);
                    let area = [px + x, py + y - scroll, wide, high];
                    let seen = area[1] + high > top && area[1] < top + tall;
                    match *what {
                        What::App(i) => {
                            let app = &self.apps[i];
                            let first = app.folded.chars().next().map_or(' ', |c| if c.is_alphabetic() { c } else { '#' });
                            let new = std::mem::replace(&mut letter, first) != first;
                            if new && seen {
                                let c: String = first.to_uppercase().collect();
                                text(&c.into(), &f.center, r(area[0] - 17.0, area[1], 14.0, high), p.muted);
                            }
                            if seen {
                                row(*what, app, area);
                            }
                        }
                        What::Pin(i) if !dragged(*what) => {
                            let [x, y] = self.pins[i].at.unwrap_or([x, y]);
                            tile(i, px + x, py + y - scroll);
                        }
                        What::Recent(i) if seen => {
                            let file = &self.files[i];
                            let [x, y, wide, high] = area;
                            if lit(*what) {
                                pill(x, y + 1.0, wide, high - 2.0, 8.0, p.hover);
                            }
                            icon(file.icon.as_ref(), x + 10.0, y + (high - ICONS.1) / 2.0, ICONS.1);
                            text(&file.name, &f.name, r(x + 46.0, y + 4.0, wide - 56.0, 20.0), p.text);
                            text(&file.when, &f.small, r(x + 46.0, y + 22.0, wide - 56.0, 16.0), p.muted);
                        }
                        _ => {}
                    }
                }
            });
            bar(px + pw - 6.0, top, tall, panel.scroll, panel.most(s, items.len()));
        }
        if self.query.is_empty() && self.panels.iter().all(|p| !p.open) {
            // Aparece cuando los apartados han terminado de recogerse
            let turn = self.panels.iter().map(|p| p.turn).fold(0.0, f32::max);
            let y = BODY + (BAR + GAP) * 3.0;
            let c = Color { a: p.muted.a * (1.0 - turn), ..p.muted };
            text(&"Escribe para buscar o extiende un apartado".into(), &f.center, r(EDGE, y, w - EDGE * 2.0, h - FOOT - y), c);
        }
        // El que se arrastra, por encima de todo
        for what in self.items(PINS).into_iter().filter(|w| dragged(*w)) {
            if let (What::Pin(i), panel) = (what, &self.panels[PINS]) {
                let [x, y] = self.pins[i].at.unwrap_or_default();
                tile(i, panel.at[0] + x, panel.at[1] + y - panel.scroll);
            }
        }

        // Pie
        pill(EDGE, h - FOOT, w - EDGE * 2.0, 1.0 / s, 0.0, p.line);
        if let Some([x, y, most, tall]) = self.area(What::User) {
            let wide = (gfx.width(&self.user, &f.name) / s + 54.0).min(most);
            if lit(What::User) {
                pill(x, y, wide, tall, 8.0, p.hover);
            }
            pill(x + 6.0, y + 6.0, 28.0, 28.0, 14.0, Color { a: 0.22, ..p.accent });
            let initial: String = self.user.to_string().chars().next().into_iter().flat_map(char::to_uppercase).collect();
            text(&initial.into(), &f.center, r(x + 6.0, y + 6.0, 28.0, 28.0), p.accent);
            text(&self.user, &f.name, r(x + 42.0, y, wide - 48.0, tall), p.text);
        }
        let mut hint: Option<&str> = None;
        let mut left = w;
        for spot in self.spots.iter().filter(|s| s.what.group() == FOOTER) {
            let [x, y, wide, tall] = spot.area;
            let glyph = |g: &str| text(&g.into(), &f.glyph, r(x, y, wide, tall), p.text);
            if spot.what != What::User {
                left = left.min(x);
                if lit(spot.what) || (spot.what == What::Power && self.powering) {
                    pill(x + 1.0, y, wide - 2.0, tall, 8.0, p.hover);
                }
            }
            match spot.what {
                What::Power => {
                    glyph("\u{E7E8}");
                    if lit(spot.what) && !self.powering {
                        hint = Some("Encendido");
                    }
                }
                What::Settings => {
                    glyph("\u{E713}");
                    if lit(spot.what) {
                        hint = Some("Configuración");
                    }
                }
                What::Do(power) => {
                    let sure = self.armed == Some(power);
                    let label = if sure { format!("¿{}?", power.name()) } else { power.name().into() };
                    text(&label.into(), &f.center, r(x, y, wide, tall), if sure { p.accent } else { p.text });
                }
                _ => {}
            }
        }
        if let Some(hint) = hint {
            text(&hint.into(), &f.side, r(left - 128.0, h - FOOT, 120.0, FOOT), p.muted);
        }
    }
}

impl Drop for Start {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn fonts(gfx: &Gfx, s: f32) -> Result<Fonts> {
    let (text, small, glyph) = (w!("Segoe UI Variable Text"), w!("Segoe UI Variable Small"), w!("Segoe Fluent Icons"));
    let (normal, strong) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
    let (left, center, right) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_TRAILING);
    let tile = gfx.trimmed(gfx.format(text, 11.5 * s, normal, center)?)?;
    unsafe {
        // Los nombres largos de las ancladas ocupan dos líneas
        tile.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
        tile.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
    }
    Ok(Fonts {
        search: gfx.trimmed(gfx.format(text, 14.0 * s, normal, left)?)?,
        head: gfx.format(text, 12.0 * s, strong, left)?,
        name: gfx.trimmed(gfx.format(text, 12.5 * s, normal, left)?)?,
        tile,
        small: gfx.trimmed(gfx.format(small, 10.5 * s, normal, left)?)?,
        side: gfx.format(text, 12.0 * s, normal, right)?,
        center: gfx.format(text, 12.0 * s, normal, center)?,
        glyph: gfx.format(glyph, 16.0 * s, normal, center)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: [f32; 4] = [16.0, 68.0, 624.0, 440.0];

    #[test]
    fn sections_share_the_room() {
        for n in 0..8 {
            let open = [n & 1 != 0, n & 2 != 0, n & 4 != 0];
            for (pins, files) in [(124.0, 280.0), (900.0, 280.0), (124.0, 80.0), (900.0, 80.0)] {
                let rects = share(open, AREA, pins, files);
                for (i, [x, y, w, h]) in rects.into_iter().enumerate() {
                    assert!(x >= 16.0 && y >= 68.0 && x + w <= 640.0 && y + h <= 508.0, "{open:?} {rects:?}");
                    // Retraído solo queda la cabecera; extendido, siempre algo más
                    assert!(if open[i] { h >= BAR + ROW } else { h == BAR }, "{open:?} {rects:?}");
                    for [a, b, c, d] in rects.into_iter().skip(i + 1) {
                        assert!(a >= x + w || x >= a + c || b >= y + h || y >= b + d, "{open:?} {rects:?}");
                    }
                }
                // Con algo extendido, se llega hasta abajo
                let low = rects.iter().map(|r| r[1] + r[3]).fold(0.0, f32::max);
                assert!(!open.contains(&true) || low == 508.0, "{open:?} {rects:?}");
            }
        }
    }

    #[test]
    fn the_footer_fits_and_loses_the_power_button_when_it_moves() {
        for (power, powering) in [(true, false), (true, true), (false, false), (false, true)] {
            let list = footer(SIZE.0, 0.0, power, powering);
            assert!(list.windows(2).all(|p| p[0].1[0] + p[0].1[2] <= p[1].1[0]), "{list:?}");
            assert!(list[0].0 == What::User && list[0].1[2] >= 150.0, "{list:?}");
            assert_eq!(list.iter().any(|i| i.0 == What::Power), power);
            assert_eq!(list.iter().filter(|i| matches!(i.0, What::Do(_))).count(), if power && powering { 5 } else { 0 });
        }
    }

    #[test]
    fn folding_one_gives_its_room_to_the_others() {
        let high = |open, i: usize| share(open, AREA, 500.0, 280.0)[i][3];
        assert!(high([true, false, true], FILES) > high([true; 3], FILES));
        assert!(high([true, true, false], PINS) > high([true; 3], PINS));
        let wide = |open, i: usize| share(open, AREA, 500.0, 280.0)[i][2];
        assert!(wide([false, true, true], PINS) > wide([true; 3], PINS));
        assert_eq!(wide([true, false, false], ALL), AREA[2]);
        // La lista a todo el ancho va en dos columnas, y las ancladas ganan las suyas
        assert_eq!(Panel { wide: 624.0, ..Default::default() }.columns(ALL), 2);
        assert_eq!(Panel { wide: 380.0, ..Default::default() }.columns(PINS), 4);
        assert_eq!(Panel { wide: 624.0, ..Default::default() }.columns(PINS), 6);
    }
}
