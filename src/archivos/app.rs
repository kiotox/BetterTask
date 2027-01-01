//! La ventana: qué se está viendo, qué hace cada tecla y cada clic, y cuándo se anima.
//! Quieta no gasta nada: el bucle solo despierta con un mensaje. Y al moverse algo se repinta
//! esa zona, no la ventana.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{w, Result, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::AddClipboardFormatListener;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{RegisterDragDrop, RevokeDragDrop};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::drag::{self, Clip};
use super::edit::Edit;
use super::files::{today, Entry, Info, Job, News, Reader, Want, What, WM_NEWS};
use super::grid::{Grid, Way};
use super::icons::Icons;
use super::ops::{self, Act, Report, Undo};
use super::order::{arrange, bands, By, Shape, View};
use super::prefs::{log, Prefs, Theme};
use super::shell::{self, Choice, Drive, Picked, Place, Watch};
use super::view::{cut, fonts, inside, rect, tip, Fonts, Palette, TABS};
use crate::comun::paint::{Bitmap, Painter, Rect};

const WM_WATCH: u32 = WM_APP + 2;
/// Solo en pruebas: un arrastre descrito en un archivo.
#[cfg(feature = "prueba")]
const WM_PRETEND: u32 = WM_APP + 9;
#[cfg(feature = "prueba")]
const WM_KEYS: u32 = WM_APP + 10;

// Relojes
const BLINK: usize = 1;
const RELOAD: usize = 2;
const NOTE: usize = 3;
const TIP: usize = 4;
const HOLD: usize = 5;
const DRAG: usize = 6;

/// Lo que tarda en entrar una carpeta.
pub const ENTER: f32 = 0.16;
/// Lo que ocupan como mucho las imágenes guardadas.
const MOST_PICTURES: usize = 24 << 20;
const MOST_UNDO: usize = 30;
/// Quieto encima de una carpeta con algo arrastrado, se abre.
const SPRING: Duration = Duration::from_millis(900);
/// Zonas sueltas por fotograma antes de juntarlas.
const MOST_DIRT: usize = 6;

#[derive(Clone, PartialEq, Debug)]
pub enum Loc {
    Home,
    Pc,
    Net,
    Folder(PathBuf),
}

impl Loc {
    fn up(&self) -> Option<Loc> {
        match self {
            Loc::Home => None,
            Loc::Pc | Loc::Net => Some(Loc::Home),
            Loc::Folder(p) if shell::server(p) => Some(Loc::Net),
            Loc::Folder(p) => Some(match (p.parent().filter(|q| !q.as_os_str().is_empty()), shell::server_of(p)) {
                (Some(q), _) => Loc::Folder(q.into()),
                (None, Some(server)) => Loc::Folder(server),
                (None, None) => Loc::Pc,
            }),
        }
    }

    /// Con qué nombre se recuerda su aspecto.
    fn key(&self) -> String {
        match self {
            Loc::Home => "inicio".into(),
            Loc::Pc => "equipo".into(),
            Loc::Net => "red".into(),
            Loc::Folder(p) => p.to_string_lossy().to_lowercase(),
        }
    }
}

/// Todo lo que se puede señalar.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Nothing, View, Thumb, Tab(usize), Shut(usize), NewTab, Theme, Min, Max, Close, Back, Ahead, Up, Reload, Find, Path,
    Crumb(usize), Nav(usize), Pc, Fold, Net, Drive(usize), Card(usize), Row(usize), Band(usize), Column(usize), Edge(usize),
    New, Cut, Copy, Paste, Rename, Delete, Pin, Sort, Views, Details, QuickDetails, QuickIcons, Undo, Bin,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    None,
    Find,
    Path,
    Name,
}

pub struct Tab {
    pub loc: Loc,
    pub back: Vec<Loc>,
    pub ahead: Vec<Loc>,
    pub age: f32,
    scroll: f32,
}

impl Tab {
    fn new(loc: Loc, age: f32) -> Self {
        Self { loc, back: Vec::new(), ahead: Vec::new(), age, scroll: 0.0 }
    }
}

pub struct Row {
    pub entry: Entry,
    pub sel: bool,
}

/// Resumen de lo elegido.
#[derive(Default, Clone, Copy, PartialEq)]
pub struct Sum {
    pub count: usize,
    pub bytes: u64,
    pub dirs: usize,
    /// Unidades y cosas de la red, que no se copian ni se borran.
    odd: usize,
}

pub struct Kept {
    pub when: u64,
    pub image: Option<Bitmap>,
}

#[derive(Default)]
pub struct Note {
    pub text: String,
    pub bin: bool,
    pub undo: bool,
}

/// Lo que abre ventanas o menús de Windows, o habla con el portapapeles, que siguen mandándonos
/// mensajes mientras tanto: se hace cuando nadie tiene cogida la aplicación.
enum Later {
    Open(PathBuf),
    Menu { paths: Vec<PathBuf>, folder: Option<PathBuf>, at: POINT },
    Pop(Hit, POINT),
    Verb(Vec<PathBuf>, &'static str),
    ToClipboard(Vec<PathBuf>, bool),
    Paste(PathBuf),
    Clip,
    Spent(u32),
    Drag(usize),
    Window(Loc),
    Show(SHOW_WINDOW_CMD),
    Close,
    Bin,
}

/// Lo que elige un menú nuestro.
#[derive(Clone, Copy)]
enum Deed {
    Nothing,
    Look(View),
    Order(By),
    Down(bool),
    Group(By),
    Folder,
    Text,
}

/// Lo que se está haciendo con el botón apretado.
#[derive(Clone, Copy)]
enum Grab {
    /// Fila pulsada; `alone` si al soltar sin mover queda solo ella.
    Row { i: usize, at: (f32, f32), alone: bool },
    /// Recuadro de selección, desde un punto de lo que se desplaza.
    Lasso { from: (f32, f32), at: (f32, f32) },
    /// Borde de una columna: ancho y ratón al empezar.
    Edge { i: usize, x: f32, was: i32 },
}

struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    bits: *mut u8,
    size: (i32, i32),
}

impl Surface {
    fn new(w: i32, h: i32) -> Result<Self> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &shell::header(w, h), DIB_RGB_COLORS, &mut bits, None, 0).inspect_err(|_| {
                let _ = DeleteDC(dc);
            })?;
            SelectObject(dc, bitmap.into());
            Ok(Self { dc, bitmap, bits: bits as *mut u8, size: (w, h) })
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}

pub struct App {
    hwnd: HWND,
    pub s: f32,
    pub size: (i32, i32),
    pub maximized: bool,
    pub painter: Painter,
    pub icons: Icons,
    pub fonts: Fonts,
    pub palette: Palette,
    pub prefs: Prefs,
    surface: Option<Surface>,
    reader: Reader,
    watch: Option<Watch>,
    later: Vec<Later>,

    pub places: Vec<Place>,
    pub drives: Vec<Drive>,
    pub pins: Vec<PathBuf>,
    pub tabs: Vec<Tab>,
    pub cur: usize,
    pub rows: Vec<Row>,
    pub shape: Shape,
    groups: Vec<(Arc<str>, usize, usize)>,
    folded: HashSet<Arc<str>>,
    pub grid: Grid,
    pub counts: Vec<Option<usize>>,
    pub trouble: Option<String>,
    pub loading: bool,
    /// Lo siguiente que llegue es la misma carpeta: se recoloca en vez de entrar.
    keep: bool,
    /// Se espera un momento a los datos para no pintar una carpeta en blanco.
    held: bool,
    hidden: bool,
    /// Lo que hay que dejar elegido cuando aparezca, y si además se le va a poner nombre.
    expect: Option<(Vec<PathBuf>, bool)>,
    scroll_back: f32,
    /// Desde dónde se amplía la selección con Mayús, y hasta dónde.
    pivot: usize,
    cursor: usize,
    pub sum: Sum,
    pub info: Info,
    pub preview: Option<Bitmap>,
    pub clip: Clip,
    pub cut: HashSet<PathBuf>,
    undo: Vec<Undo>,
    /// Operaciones de archivos en marcha.
    busy: usize,
    closing: bool,
    pasting: Option<u32>,
    pub pictures: HashMap<(PathBuf, i32, bool), Kept>,
    asked: Vec<Want>,
    /// Lo tecleado para saltar a un nombre, y cuándo.
    seek: Option<(String, Instant)>,

    pub focus: Field,
    pub find: Edit,
    path: Edit,
    name: Edit,
    pub naming: Option<PathBuf>,
    pub blink: bool,
    pub widths: RefCell<HashMap<(usize, String), f32>>,

    pub hits: Vec<(Rect, Hit)>,
    hover: Option<Hit>,
    pub down: Option<Hit>,
    pub tip: Option<Hit>,
    grab: Option<Grab>,
    /// Lo elegido antes de empezar el recuadro, si se suma a ello.
    base: HashSet<usize>,
    /// Altura del ratón y del desplazamiento al coger la barra lateral.
    grip: (f32, f32),
    mouse: (f32, f32),
    tracking: bool,
    /// Sitio en el que caería lo que se arrastra.
    pub drop: Option<Hit>,
    /// Dónde está lo arrastrado, sobre qué y desde cuándo.
    dragging: Option<((f32, f32), Option<Hit>, Instant)>,
    ticked: Instant,

    // Animación
    dirt: Vec<Rect>,
    /// Se ha corrido la lista ya dibujada: falta llevarla a la pantalla.
    slid: bool,
    moving: bool,
    calm: bool,
    light: f32,
    pub heat: HashMap<Hit, f32>,
    pub scroll: f32,
    scroll_to: f32,
    pub side_scroll: f32,
    pub mark: f32,
    /// Lo que le falta a cada fila del lateral para llegar a su sitio.
    pub nav_from: HashMap<Hit, f32>,
    /// Lo que le falta a cada archivo que cambia de sitio, y su opacidad.
    pub moves: HashMap<usize, (f32, f32, f32)>,
    pub lasso: Option<((f32, f32), (f32, f32))>,
    pub view_age: f32,
    pub find_width: f32,
    pub note: Note,
    note_on: bool,
    pub note_up: f32,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Usa la aplicación, salvo que ya la tenga cogida quien nos ha llamado.
fn with<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

fn approach(v: &mut f32, to: f32, dt: f32, tau: f32, eps: f32) -> bool {
    if *v == to {
        return false;
    }
    *v += (to - *v) * (1.0 - (-dt / tau).exp());
    if (*v - to).abs() < eps {
        *v = to;
    }
    true
}

/// En las pruebas, Ctrl, Mayús y Alt se fingen con un mensaje.
#[cfg(feature = "prueba")]
static KEYS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn pressed(key: VIRTUAL_KEY) -> bool {
    #[cfg(feature = "prueba")]
    if matches!(key, VK_CONTROL | VK_SHIFT | VK_MENU) {
        let bit = if key == VK_CONTROL { 1 } else if key == VK_SHIFT { 2 } else { 4 };
        return KEYS.load(std::sync::atomic::Ordering::Relaxed) & bit != 0;
    }
    unsafe { GetKeyState(key.0 as i32) < 0 }
}

fn grown(r: &Rect, by: f32) -> Rect {
    rect(r.left - by, r.top - by, r.right + by, r.bottom + by)
}

fn joined(a: &Rect, b: &Rect) -> Rect {
    rect(a.left.min(b.left), a.top.min(b.top), a.right.max(b.right), a.bottom.max(b.bottom))
}

fn meet(a: &Rect, b: &Rect) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

/// Apunta una zona por repintar. Las que se tocan se juntan, y si hay muchas, también.
fn add_dirt(dirt: &mut Vec<Rect>, mut r: Rect) {
    if r.right <= r.left || r.bottom <= r.top {
        return;
    }
    while let Some(i) = dirt.iter().position(|d| meet(d, &r)) {
        r = joined(&dirt.swap_remove(i), &r);
    }
    dirt.push(r);
    if dirt.len() > MOST_DIRT {
        let all = dirt.iter().skip(1).fold(dirt[0], |a, b| joined(&a, b));
        *dirt = vec![all];
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("Elemento {one}") } else { format!("{n} elementos {many}") }
}

impl App {
    pub fn tab(&self) -> &Tab {
        &self.tabs[self.cur]
    }

    pub fn at_home(&self) -> bool {
        self.tab().loc == Loc::Home && self.find.is_empty()
    }

    /// La carpeta que se está viendo, si se puede escribir en ella.
    fn folder(&self) -> Option<&Path> {
        match &self.tab().loc {
            Loc::Folder(p) if self.find.is_empty() && !shell::server(p) => Some(p),
            _ => None,
        }
    }

    pub fn title(&self, loc: &Loc) -> String {
        let path = match loc {
            Loc::Home => return "Inicio".into(),
            Loc::Pc => return "Este equipo".into(),
            Loc::Net => return "Red".into(),
            Loc::Folder(p) => p,
        };
        if let Some(p) = self.places.iter().find(|p| &p.path == path) {
            return p.name.into();
        }
        if let Some(d) = self.drives.iter().find(|d| &d.path == path) {
            return d.name.clone();
        }
        path.file_name().map_or_else(|| path.display().to_string().trim_start_matches('\\').into(), |n| n.to_string_lossy().into_owned())
    }

    /// El camino hasta aquí, desde la carpeta conocida más cercana.
    pub fn trail(&self) -> Vec<(String, Loc)> {
        let mut out = Vec::new();
        let mut at = Some(self.tab().loc.clone());
        while let Some(loc) = at {
            let known = matches!(&loc, Loc::Folder(p) if self.places.iter().any(|q| &q.path == p));
            at = match loc {
                Loc::Pc | Loc::Net => None,
                _ if known => Some(Loc::Home),
                _ => loc.up(),
            };
            out.push((self.title(&loc), loc));
        }
        out.reverse();
        out
    }

    pub fn edit(&self, field: Field) -> &Edit {
        match field {
            Field::Path => &self.path,
            Field::Name => &self.name,
            _ => &self.find,
        }
    }

    fn edit_mut(&mut self) -> Option<&mut Edit> {
        match self.focus {
            Field::None => None,
            Field::Find => Some(&mut self.find),
            Field::Path => Some(&mut self.path),
            Field::Name => Some(&mut self.name),
        }
    }

    /// Si esa orden tiene sentido ahora.
    pub fn can(&self, hit: Hit) -> bool {
        let real = self.sum.count > 0 && self.sum.odd == 0;
        match hit {
            Hit::Back => !self.tab().back.is_empty(),
            Hit::Ahead => !self.tab().ahead.is_empty(),
            Hit::Up => self.tab().loc != Loc::Home,
            Hit::New => self.folder().is_some(),
            Hit::Paste => self.clip.any && self.folder().is_some(),
            Hit::Cut | Hit::Copy | Hit::Delete => real,
            Hit::Rename => real && self.sum.count == 1,
            Hit::Pin => self.to_pin().is_some(),
            _ => true,
        }
    }

    /// Lo que anclaría el botón: la carpeta elegida o, sin nada elegido, la que se ve.
    fn to_pin(&self) -> Option<PathBuf> {
        match self.sum.count {
            0 => match &self.tab().loc {
                Loc::Folder(p) => Some(p.clone()),
                _ => None,
            },
            1 => self.rows.iter().find(|r| r.sel).filter(|r| r.entry.dir).map(|r| r.entry.path.clone()),
            _ => None,
        }
    }

    // ---- Zonas por repintar

    fn soil(&mut self, r: Rect) {
        add_dirt(&mut self.dirt, r);
    }

    fn soil_all(&mut self) {
        self.dirt = vec![rect(0.0, 0.0, self.wide(), self.tall())];
    }

    fn soil_hit(&mut self, hit: Hit) {
        if let Some(r) = self.area(hit) {
            self.soil(grown(&r, 1.0));
        }
        if hit == Hit::Thumb {
            self.soil(self.rail());
        }
    }

    fn soil_view(&mut self) {
        self.soil(self.view());
    }

    /// Lo que está pendiente de lo elegido.
    fn soil_bars(&mut self) {
        self.soil(self.tools_area());
        self.soil(self.foot_area());
        self.soil(self.pane_area());
    }

    fn set_timer(&self, id: usize, ms: u32) {
        unsafe {
            SetTimer(Some(self.hwnd), id, ms, None);
        }
    }

    fn stop_timer(&self, id: usize) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), id);
        }
    }

    // ---- Ir de un sitio a otro

    fn go(&mut self, loc: Loc) {
        self.finish_name();
        if loc == self.tab().loc && self.find.is_empty() {
            return;
        }
        let tab = &mut self.tabs[self.cur];
        if loc != tab.loc {
            let old = std::mem::replace(&mut tab.loc, loc);
            tab.back.push(old);
            tab.ahead.clear();
        }
        self.arrive();
    }

    fn step_back(&mut self, back: bool) {
        self.finish_name();
        let tab = &mut self.tabs[self.cur];
        let next = if back { tab.back.pop() } else { tab.ahead.pop() };
        let Some(loc) = next else { return };
        let old = std::mem::replace(&mut tab.loc, loc);
        if back {
            // Al volver queda elegida la carpeta de la que se viene
            if let Loc::Folder(p) = &old {
                self.expect = Some((vec![p.clone()], false));
            }
        }
        let tab = &mut self.tabs[self.cur];
        if back { tab.ahead.push(old) } else { tab.back.push(old) }
        self.arrive();
    }

    fn up(&mut self) {
        let Some(to) = self.tab().loc.up() else { return };
        if let Loc::Folder(p) = &self.tab().loc {
            self.expect = Some((vec![p.clone()], false));
        }
        self.go(to);
    }

    /// Cómo se enseña este sitio.
    fn usual_shape(&self) -> Shape {
        let loc = &self.tab().loc;
        let mut shape = self.prefs.shape(&loc.key());
        if *loc == Loc::Home || !self.find.is_empty() {
            // Los recientes van por lo reciente y lo encontrado por lo cercano
            (shape.by, shape.group) = (By::None, By::None);
        }
        if *loc == Loc::Pc && !self.prefs.shapes.iter().any(|s| s.0 == loc.key()) {
            (shape.view, shape.by) = (View::Tiles, By::None);
        }
        shape
    }

    fn arrive(&mut self) {
        self.find = Edit::default();
        self.set_focus(Field::None);
        self.shape = self.usual_shape();
        self.folded.clear();
        self.seek = None;
        (self.pivot, self.cursor) = (0, 0);
        self.drop = None;
        self.note_on = false;
        self.watch = match &self.tab().loc {
            Loc::Folder(p) if !shell::server(p) => Watch::new(self.hwnd, WM_WATCH, p),
            _ => None,
        };
        let title = HSTRING::from(self.title(&self.tab().loc));
        unsafe {
            let _ = SetWindowTextW(self.hwnd, &title);
        }
        self.load(false);
        self.soil_all();
    }

    fn load(&mut self, keep: bool) {
        self.keep = keep;
        self.loading = true;
        if !keep {
            self.trouble = None;
            self.rows.clear();
            (self.scroll, self.scroll_to) = (0.0, 0.0);
            self.lasso = None;
            self.grab = None;
            self.asked.clear();
            self.regroup();
            self.recount();
            // Casi siempre llegan en unos milisegundos: así se pinta una vez y no dos
            self.held = true;
            self.set_timer(HOLD, 60);
        }
        let text = self.find.text().trim().to_string();
        let job = match (&self.tab().loc, text.is_empty()) {
            (Loc::Home, true) => Job::Home(self.pins.clone()),
            (Loc::Pc, true) => Job::Pc,
            (Loc::Net, _) => Job::Net,
            (Loc::Folder(p), true) => Job::Folder(p.clone()),
            (Loc::Home, false) => Job::Search(self.pins.clone(), text),
            (Loc::Pc, false) => Job::Search(self.drives.iter().map(|d| d.path.clone()).collect(), text),
            (Loc::Folder(p), false) => Job::Search(vec![p.clone()], text),
        };
        self.reader.ask(job, self.hidden, self.shape);
    }

    fn news(&mut self) {
        while let Ok(news) = self.reader.from.try_recv() {
            match news {
                News::Rows { turn, rows, counts, done } if self.reader.is_last(turn) => {
                    self.held = false;
                    self.stop_timer(HOLD);
                    self.loading = !done;
                    let mut rows = rows.unwrap_or_else(|e| {
                        self.trouble = Some(e);
                        Vec::new()
                    });
                    if self.tab().loc == Loc::Net && !self.find.is_empty() {
                        let text = self.find.text().to_lowercase();
                        rows.retain(|r| r.name.to_lowercase().contains(text.trim()));
                    }
                    if self.at_home() && self.counts != counts {
                        self.counts = counts;
                        self.soil_view();
                    }
                    self.receive(rows);
                    self.keep = true;
                    self.soil(self.foot_area());
                }
                News::Rows { .. } => {}
                News::Picture(want, pixels) => self.picture(want, pixels.and_then(|(data, w, h)| Bitmap::new(data, w, h))),
                News::Info(turn, info) if self.reader.is_look(turn) => {
                    self.info = info;
                    self.soil(self.pane_area());
                }
                News::Preview(turn, pixels) if self.reader.is_look(turn) => {
                    self.preview = pixels.and_then(|(data, w, h)| Bitmap::new(data, w, h));
                    self.soil(self.pane_area());
                }
                News::Info(..) | News::Preview(..) => {}
                News::Done(report) => self.done(report),
            }
        }
    }

    fn picture(&mut self, want: Want, image: Option<Bitmap>) {
        self.asked.retain(|w| *w != want);
        let whole = want.key.to_string_lossy().starts_with("*.");
        if whole {
            self.soil_view();
        } else if let Some(i) = self.seen().into_iter().find(|i| self.rows[*i].entry.path == want.key) {
            self.soil_hit(Hit::Row(i));
        }
        self.pictures.insert((want.key, want.side, want.thumb), Kept { when: want.when, image });
    }

    fn seen(&self) -> Vec<usize> {
        let v = self.view();
        let mut out = self.grid.seen(self.scroll, self.scroll + v.bottom - v.top);
        out.retain(|i| *i < self.rows.len());
        out
    }

    /// Hace `change` y lleva cada archivo a la vista de donde estaba a donde queda.
    fn relocate(&mut self, change: impl FnOnce(&mut Self)) {
        let from = |a: &Self, i: usize| a.grid.at(i).map(|r| (r.left, r.top - a.scroll));
        let old: HashMap<PathBuf, (f32, f32)> = self.seen().into_iter().filter_map(|i| Some((self.rows[i].entry.path.clone(), from(self, i)?))).collect();
        change(self);
        self.moves.clear();
        // Lo dibujado ya no vale para correrlo
        self.soil_view();
        for i in self.seen() {
            let Some(now) = from(self, i) else { continue };
            match old.get(&self.rows[i].entry.path) {
                Some(was) if *was != now => {
                    self.moves.insert(i, (was.0 - now.0, was.1 - now.1, 1.0));
                }
                Some(_) => {}
                None => {
                    self.moves.insert(i, (0.0, 0.0, 0.0));
                }
            }
        }
        self.soil_view();
    }

    fn regroup(&mut self) {
        self.groups = bands(self.rows.iter().map(|r| &r.entry), self.shape.group, today());
        self.lay();
    }

    /// Recalcula dónde cae cada cosa.
    fn lay(&mut self) {
        let v = self.view();
        let heads = self.groups.iter().map(|(name, a, b)| (name.clone(), *a, *b, self.folded.contains(name))).collect();
        let pad = self.pad();
        self.grid = Grid::new(self.shape.view, heads, pad, self.first_line(), v.right - v.left - pad * 2.0, self.s);
        self.scroll_to = self.scroll_to.clamp(0.0, self.most_scroll());
    }

    fn receive(&mut self, entries: Vec<Entry>) {
        let expect = self.expect.take();
        let same = self.keep && entries.len() == self.rows.len() && entries.iter().zip(&self.rows).all(|(a, b)| *a == b.entry);
        let first = !self.keep;
        if !same {
            let sel: HashSet<PathBuf> = self.rows.iter().filter(|r| r.sel).map(|r| r.entry.path.clone()).collect();
            let place = |a: &mut Self| {
                a.rows = entries.into_iter().map(|entry| Row { sel: sel.contains(&entry.path), entry }).collect();
                a.regroup();
            };
            if first {
                place(self);
                self.moves.clear();
                self.view_age = 0.0;
                self.scroll_to = std::mem::take(&mut self.scroll_back).clamp(0.0, self.most_scroll());
                self.scroll = self.scroll_to;
                self.soil_view();
            } else {
                self.relocate(place);
            }
            self.heat.retain(|h, _| !matches!(h, Hit::Row(_) | Hit::Band(_)));
            self.recount();
        } else if first {
            self.soil_view();
        }
        if let Some((paths, name)) = expect {
            let wanted: HashSet<&PathBuf> = paths.iter().collect();
            let found: Vec<usize> = (0..self.rows.len()).filter(|i| wanted.contains(&self.rows[*i].entry.path)).collect();
            if let Some(i) = found.first().copied() {
                self.choose(i, false, false);
                if found.len() > 1 {
                    found.into_iter().for_each(|i| self.rows[i].sel = true);
                    self.recount();
                    self.soil_view();
                }
                if first {
                    self.scroll = self.scroll_to;
                }
                if name {
                    self.start_name();
                }
            } else if !first {
                // Aún no ha salido en el listado
                self.expect = Some((paths, name));
            }
        }
    }

    // ---- Aspecto

    fn reshape(&mut self, shape: Shape) {
        if shape == self.shape {
            return;
        }
        self.finish_name();
        let was = std::mem::replace(&mut self.shape, shape);
        if self.find.is_empty() {
            self.prefs.set_shape(self.tab().loc.key(), shape);
        }
        if (was.by, was.group) != (shape.by, shape.group) {
            self.folded.clear();
        }
        self.heat.retain(|h, _| !matches!(h, Hit::Row(_) | Hit::Band(_)));
        if was.view != shape.view {
            // Se sigue viendo lo que había arriba
            let first = self.seen().first().copied().unwrap_or(0);
            let top = self.scroll_to <= 0.0;
            self.moves.clear();
            self.regroup();
            self.scroll_to = if top { 0.0 } else { self.grid.at(first).map_or(0.0, |r| r.top - 8.0 * self.s).clamp(0.0, self.most_scroll()) };
            self.scroll = self.scroll_to;
            self.view_age = 0.0;
        } else if shape.by == By::None && was.by != By::None {
            // El orden en que llegan solo lo sabe quien las lee
            self.load(true);
        } else {
            self.relocate(|a| {
                let sel: HashSet<PathBuf> = a.rows.iter().filter(|r| r.sel).map(|r| r.entry.path.clone()).collect();
                let mut entries: Vec<Entry> = std::mem::take(&mut a.rows).into_iter().map(|r| r.entry).collect();
                arrange(&mut entries, &a.shape, today());
                a.rows = entries.into_iter().map(|entry| Row { sel: sel.contains(&entry.path), entry }).collect();
                a.regroup();
            });
            self.cursor = self.rows.iter().position(|r| r.sel).unwrap_or(0);
            self.pivot = self.cursor;
        }
        self.soil_all();
    }

    fn order_by(&mut self, by: By) {
        // Lo último y lo más grande primero, que es lo que se suele buscar
        let down = if self.shape.by == by { !self.shape.down } else { matches!(by, By::Date | By::Size) };
        self.reshape(Shape { by, down, ..self.shape });
    }

    fn fold_band(&mut self, i: usize) {
        let Some((name, inside)) = self.grid.bands.get(i).map(|b| (b.name.clone(), b.start..b.end)) else { return };
        // Lo que deja de verse no se queda elegido: se podría borrar sin querer
        self.select(|j, sel| sel && !inside.contains(&j));
        self.relocate(|a| {
            if !a.folded.remove(&name) {
                a.folded.insert(name);
            }
            a.lay();
            a.scroll = a.scroll.min(a.most_scroll());
        });
    }

    fn show_details(&mut self) {
        self.prefs.details = !self.prefs.details;
        self.prefs.save();
        self.relocate(|a| a.lay());
        self.inquire();
        self.soil_all();
    }

    /// Ancho de una columna, en puntos; a cero, el nombre ocupa lo que quede.
    fn set_column(&mut self, i: usize, wide: i32) {
        self.prefs.columns[i] = if wide == 0 { 0 } else { wide.clamp(if i == 0 { 100 } else { 60 }, 1200) };
        let v = self.view();
        self.soil(Rect { top: self.tools_area().bottom, ..v });
    }

    // ---- Elegir

    fn chosen(&self) -> Vec<PathBuf> {
        self.rows.iter().filter(|r| r.sel).map(|r| r.entry.path.clone()).collect()
    }

    /// Cambia lo elegido y ensucia solo lo que ha cambiado y se ve.
    fn select(&mut self, want: impl Fn(usize, bool) -> bool) {
        let mut changed = false;
        for (i, r) in self.rows.iter_mut().enumerate() {
            let new = want(i, r.sel);
            if new != r.sel {
                r.sel = new;
                changed = true;
                if let Some((a, _)) = self.hits.iter().find(|h| h.1 == Hit::Row(i)) {
                    add_dirt(&mut self.dirt, grown(a, 1.0));
                }
            }
        }
        if changed {
            self.recount();
        }
    }

    fn recount(&mut self) {
        let mut sum = Sum::default();
        for e in self.rows.iter().filter(|r| r.sel).map(|r| &r.entry) {
            sum.count += 1;
            sum.dirs += e.dir as usize;
            sum.odd += matches!(e.what, What::Drive | What::Far) as usize;
            sum.bytes += if e.what == What::File { e.size } else { 0 };
        }
        self.sum = sum;
        self.soil_bars();
        self.inquire();
    }

    /// Pide lo que enseña el panel de detalles.
    fn inquire(&mut self) {
        (self.info, self.preview) = (Info::default(), None);
        let far = self.rows.iter().any(|r| r.sel && r.entry.what == What::Far);
        let paths = if self.pane_width() > 0.0 && !far { self.chosen() } else { Vec::new() };
        self.reader.look(paths, (240.0 * self.s) as i32);
    }

    fn choose(&mut self, i: usize, add: bool, range: bool) {
        let Some(n) = self.rows.len().checked_sub(1) else { return };
        let i = i.min(n);
        if range {
            let pivot = self.pivot.min(n);
            let (a, b) = (pivot.min(i), pivot.max(i));
            self.select(|j, sel| (a..=b).contains(&j) || (add && sel));
        } else {
            self.select(|j, sel| if j == i { !add || !sel } else { add && sel });
            self.pivot = i;
        }
        self.cursor = i;
        self.reach(i);
    }

    fn choose_none(&mut self) {
        self.select(|_, _| false);
    }

    /// Baja o sube lo justo para que se vea.
    fn reach(&mut self, i: usize) {
        let v = self.view();
        let Some(r) = self.grid.at(i) else { return };
        let tall = v.bottom - v.top;
        if r.top < self.scroll_to + 4.0 * self.s {
            self.scroll_to = if i < self.grid.cols { 0.0 } else { r.top - 4.0 * self.s };
        } else if r.bottom > self.scroll_to + tall - 4.0 * self.s {
            self.scroll_to = r.bottom - tall + 4.0 * self.s;
        }
        self.scroll_to = self.scroll_to.clamp(0.0, self.most_scroll());
        self.moving = true;
    }

    fn tell(&mut self, text: &str, bin: bool, undo: bool) {
        self.note = Note { text: text.into(), bin, undo };
        self.note_on = true;
        self.moving = true;
        self.soil(self.note_area());
        self.set_timer(NOTE, 6000);
    }

    fn open_rows(&mut self) {
        let mut chosen: Vec<(PathBuf, bool)> = self.rows.iter().filter(|r| r.sel).map(|r| (r.entry.path.clone(), r.entry.dir)).collect();
        if let [(_, true)] = chosen.as_slice() {
            return self.go(Loc::Folder(chosen.remove(0).0));
        }
        // Abrir de golpe decenas de archivos casi nunca es lo que se quería
        for (path, dir) in chosen.into_iter().take(15) {
            if dir { self.new_tab(Loc::Folder(path), false) } else { self.later.push(Later::Open(path)) }
        }
    }

    // ---- Operaciones de archivos

    fn operate(&mut self, act: Act, number: Option<u32>) {
        self.busy += 1;
        self.pasting = number.or(self.pasting);
        ops::start(self.reader.line(), act, number.is_some());
    }

    fn done(&mut self, r: Report) {
        self.busy -= 1;
        if r.pasted {
            if let Some(n) = self.pasting.take().filter(|_| r.count > 0) {
                self.later.push(Later::Spent(n));
            }
        }
        let can_undo = r.undo.is_some();
        self.undo.extend(r.undo);
        let extra = self.undo.len().saturating_sub(MOST_UNDO);
        self.undo.drain(..extra);
        let n = r.count;
        let (good, bad) = match &r.act {
            Act::Copy(..) => (plural(n, "copiado", "copiados"), "No se ha podido copiar"),
            Act::Move(..) => (plural(n, "movido", "movidos"), "No se ha podido mover"),
            Act::Rename(..) => (String::new(), "No se ha podido cambiar el nombre"),
            Act::Recycle(_) => (plural(n, "eliminado", "eliminados"), "No se ha podido eliminar"),
            Act::Erase(_) => (plural(n, "eliminado para siempre", "eliminados para siempre"), "No se ha podido eliminar"),
            Act::Undo(_) => ("Deshecho".into(), "No se ha podido deshacer"),
        };
        if r.failed {
            self.tell(bad, false, false);
        } else if n > 0 && !good.is_empty() {
            self.tell(&good, matches!(r.act, Act::Recycle(_)), can_undo);
        }
        // Lo que ha llegado a esta carpeta queda elegido
        let here = self.folder().map(Path::to_path_buf);
        let made: Vec<PathBuf> = r.made.into_iter().filter(|p| p.parent().zip(here.as_deref()).is_some_and(|(a, b)| ops::same(a, b))).collect();
        if !made.is_empty() {
            self.expect = Some((made, false));
        }
        if self.focus != Field::Name {
            self.load(true);
        }
        if self.closing && self.busy == 0 {
            self.later.push(Later::Close);
        }
    }

    fn delete(&mut self, paths: Vec<PathBuf>, forever: bool) {
        if !paths.is_empty() {
            self.operate(if forever { Act::Erase(paths) } else { Act::Recycle(paths) }, None);
        }
    }

    fn take_back(&mut self) {
        match self.undo.pop() {
            Some(u) => self.operate(Act::Undo(u), None),
            None => self.tell("No hay nada que deshacer", false, false),
        }
    }

    fn paste(&mut self) {
        if let Some(p) = self.folder() {
            let p = p.to_path_buf();
            self.later.push(Later::Paste(p));
        }
    }

    fn make(&mut self, text: bool) {
        let Some(at) = self.folder() else { return };
        match if text { shell::new_text(at) } else { shell::new_folder(at) } {
            Ok(path) => {
                self.undo.push(Undo::Drop(vec![path.clone()]));
                self.expect = Some((vec![path], true));
                self.load(true);
            }
            Err(_) => self.tell("No se puede crear nada en esta carpeta", false, false),
        }
    }

    // ---- Lateral

    fn nav_path(&self, hit: Hit) -> Option<PathBuf> {
        match hit {
            Hit::Nav(i) => self.pins.get(i.checked_sub(1)?).cloned(),
            Hit::Drive(i) => self.drives.get(i).map(|d| d.path.clone()),
            Hit::Card(i) => self.pins.get(i).cloned(),
            Hit::Row(i) => self.rows.get(i).map(|r| r.entry.path.clone()),
            _ => None,
        }
    }

    /// Hace `change` y lleva cada fila de donde estaba a donde queda. Las nuevas salen de abajo.
    fn shift_navs(&mut self, change: impl FnOnce(&mut Self)) {
        let key = |a: &Self, h: Hit| (a.nav_path(h), if a.nav_path(h).is_some() { Hit::Nothing } else { h });
        let before: Vec<_> = self.navs().into_iter().map(|(h, y)| (key(self, h), y)).collect();
        change(self);
        self.nav_from = self
            .navs()
            .into_iter()
            .map(|(h, y)| {
                let me = key(self, h);
                (h, before.iter().find(|b| b.0 == me).map_or(-12.0 * self.s, |b| b.1 - y))
            })
            .collect();
        self.side_scroll = self.side_scroll.clamp(0.0, self.side_most());
        self.soil(self.side_area());
    }

    fn pin(&mut self, path: &Path) {
        self.shift_navs(|a| {
            if let Some(i) = a.pins.iter().position(|p| p == path) {
                a.pins.remove(i);
                if i < a.counts.len() {
                    a.counts.remove(i);
                }
            } else {
                a.pins.push(path.into());
            }
        });
        self.prefs.pins = Some(self.pins.clone());
        self.prefs.save();
        if self.at_home() {
            self.relocate(|a| a.lay());
            self.load(true);
        }
    }

    fn fold_pc(&mut self) {
        self.shift_navs(|a| a.prefs.folded = !a.prefs.folded);
        self.prefs.save();
    }

    // ---- Escribir

    fn set_focus(&mut self, field: Field) {
        if self.focus == field && field == Field::None {
            return;
        }
        if let Some(r) = self.text_area() {
            self.soil(grown(&r, 12.0 * self.s));
        }
        if self.focus == Field::Name && field != Field::Name {
            self.naming = None;
        }
        self.focus = field;
        self.blink = true;
        self.soil(self.road_area());
        if field == Field::None {
            self.stop_timer(BLINK);
        } else {
            self.set_timer(BLINK, unsafe { GetCaretBlinkTime() }.clamp(200, 2000));
        }
        if field == Field::Path {
            let text = if let Loc::Folder(p) = &self.tab().loc { p.display().to_string() } else { String::new() };
            self.path = Edit::with(&text, usize::MAX);
        }
        self.moving = true;
        self.soil_text();
    }

    fn soil_text(&mut self) {
        if let Some(r) = self.text_area() {
            self.soil(grown(&r, 12.0 * self.s));
        }
    }

    fn start_name(&mut self) {
        if !self.can(Hit::Rename) {
            return;
        }
        let Some(i) = self.rows.iter().position(|r| r.sel) else { return };
        let e = &self.rows[i].entry;
        // Sin la extensión, que casi nunca se cambia
        let stem = if e.dir { usize::MAX } else { e.path.file_stem().map_or(usize::MAX, |s| s.to_string_lossy().chars().count()) };
        self.name = Edit::with(&e.name, stem);
        self.naming = Some(e.path.clone());
        self.reach(i);
        self.set_focus(Field::Name);
        self.soil_view();
    }

    fn finish_name(&mut self) {
        let Some(path) = self.naming.clone() else { return };
        let name = self.name.text().trim().trim_end_matches('.').to_string();
        self.set_focus(Field::None);
        let same = path.file_name().is_some_and(|n| n.to_string_lossy() == name);
        if name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
            self.tell("Un nombre no puede llevar \\ / : * ? \" < > |", false, false);
        } else if !name.is_empty() && !same {
            self.operate(Act::Rename(path, name), None);
        }
    }

    fn typed(&mut self) {
        self.blink = true;
        self.soil_text();
        if self.focus == Field::Find {
            self.shape = self.usual_shape();
            self.soil(self.road_area());
            self.load(false);
            let v = self.view();
            self.soil(Rect { top: self.tools_area().top, ..v });
        }
    }

    fn accept(&mut self) {
        match self.focus {
            Field::Name => self.finish_name(),
            Field::Find => {
                self.set_focus(Field::None);
                self.choose(0, false, false);
            }
            Field::Path => {
                let text = self.path.text().trim().trim_matches('"').to_string();
                self.set_focus(Field::None);
                let path = PathBuf::from(&text);
                match text.to_lowercase().as_str() {
                    "inicio" => self.go(Loc::Home),
                    "este equipo" => self.go(Loc::Pc),
                    "red" => self.go(Loc::Net),
                    _ if shell::server(&path) || path.is_absolute() && path.is_dir() => self.go(Loc::Folder(path)),
                    _ if path.is_absolute() && path.is_file() => self.later.push(Later::Open(path)),
                    _ => self.tell("No se encuentra esa dirección", false, false),
                }
            }
            Field::None => {}
        }
    }

    // ---- Pestañas

    fn new_tab(&mut self, loc: Loc, front: bool) {
        self.tabs.insert(self.cur + 1, Tab::new(loc, 0.0));
        self.moving = true;
        if front {
            self.leave_tab();
            self.cur += 1;
            self.arrive();
        }
        self.soil_all();
    }

    fn leave_tab(&mut self) {
        self.finish_name();
        let y = self.scroll_to;
        self.tabs[self.cur].scroll = y;
    }

    fn switch(&mut self, i: usize) {
        if i != self.cur && i < self.tabs.len() {
            self.leave_tab();
            self.cur = i;
            self.scroll_back = self.tabs[i].scroll;
            self.arrive();
        }
    }

    fn shut(&mut self, i: usize) {
        if self.tabs.len() == 1 {
            return self.later.push(Later::Close);
        }
        self.finish_name();
        self.tabs.remove(i);
        let was = self.cur;
        if self.cur > i || self.cur == self.tabs.len() {
            self.cur -= 1;
        }
        self.heat.clear();
        self.soil_all();
        if was == i {
            self.scroll_back = self.tabs[self.cur].scroll;
            self.arrive();
        }
    }

    // ---- Ratón

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|h| inside(&h.0, x, y)).map(|h| h.1)
    }

    fn area(&self, hit: Hit) -> Option<Rect> {
        self.hits.iter().rev().find(|h| h.1 == hit).map(|h| h.0)
    }

    fn over(&mut self, hit: Option<Hit>) {
        if hit == self.hover {
            return;
        }
        self.hover = hit;
        self.moving = true;
        self.hide_tip();
        if hit.is_some_and(|h| tip(h).is_some()) {
            self.set_timer(TIP, 600);
        } else {
            self.stop_timer(TIP);
        }
    }

    fn hide_tip(&mut self) {
        if let Some(r) = self.tip_rect() {
            self.soil(r);
        }
        self.tip = None;
    }

    fn tip_rect(&self) -> Option<Rect> {
        let hit = self.tip?;
        Some(grown(&self.tip_area(&self.area(hit)?, tip(hit)?), 2.0))
    }

    /// Un punto de la ventana, en lo que se desplaza.
    fn within_view(&self, x: f32, y: f32) -> (f32, f32) {
        let v = self.view();
        (x - v.left, y - v.top + self.scroll)
    }

    fn mouse_move(&mut self, x: f32, y: f32) {
        self.mouse = (x, y);
        if !self.tracking {
            let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
            self.tracking = unsafe { TrackMouseEvent(&mut t) }.is_ok();
        }
        let far = |at: (f32, f32)| (x - at.0).hypot(y - at.1) > 5.0 * self.s;
        match (self.down, self.grab) {
            (Some(Hit::Thumb), _) => {
                let v = self.view();
                let (tall, most) = (v.bottom - v.top, self.most_scroll());
                let part = (tall * tall / (tall + most)).max(36.0 * self.s);
                self.scroll = (self.grip.1 + (y - self.grip.0) * most / (tall - part).max(1.0)).clamp(0.0, most);
                self.scroll_to = self.scroll;
                self.soil_view();
            }
            (Some(Hit::Find | Hit::Path), _) => self.drag_text(x, true),
            (_, Some(Grab::Edge { i, x: from, was })) => self.set_column(i, was + ((x - from) / self.s) as i32),
            (_, Some(Grab::Row { i, at, .. })) if far(at) => {
                self.grab = None;
                self.down = None;
                if self.rows.get(i).is_some_and(|r| r.sel) {
                    self.later.push(Later::Drag(i));
                }
            }
            (_, Some(Grab::Lasso { from, at })) if self.lasso.is_some() || far(at) => {
                if self.lasso.is_none() {
                    self.lasso = Some((from, from));
                }
                self.pull_lasso();
            }
            (_, Some(_)) => {}
            _ => {
                let hit = self.hit(x, y);
                self.over(hit);
            }
        }
    }

    fn pull_lasso(&mut self) {
        let Some((from, _)) = self.lasso else { return };
        let to = self.within_view(self.mouse.0, self.mouse.1);
        self.lasso = Some((from, to));
        let r = rect(from.0.min(to.0), from.1.min(to.1), from.0.max(to.0), from.1.max(to.1));
        let inside: HashSet<usize> = self.grid.seen(r.top, r.bottom).into_iter().filter(|i| self.grid.at(*i).is_some_and(|b| meet(&b, &r))).collect();
        let base = std::mem::take(&mut self.base);
        // Con Ctrl, lo que ya estaba elegido se quita
        self.select(|i, _| inside.contains(&i) != base.contains(&i));
        self.base = base;
        self.soil_view();
    }

    /// Zona del texto del campo en uso.
    fn text_area(&self) -> Option<Rect> {
        let s = self.s;
        Some(match self.focus {
            Field::Find => {
                let r = self.area(Hit::Find)?;
                Rect { left: r.left + 34.0 * s, right: r.right - 10.0 * s, ..r }
            }
            Field::Path => {
                let r = self.area(Hit::Path)?;
                Rect { left: r.left + 10.0 * s, right: r.right - 10.0 * s, ..r }
            }
            Field::Name => {
                let i = self.rows.iter().position(|r| Some(&r.entry.path) == self.naming.as_ref())?;
                let (r, v) = (self.grid.at(i)?, self.view());
                let y = v.top - self.scroll.round();
                self.name_area(&rect(r.left + v.left, r.top + y, r.right + v.left, r.bottom + y))
            }
            Field::None => return None,
        })
    }

    fn drag_text(&mut self, x: f32, extend: bool) {
        let Some(area) = self.text_area() else { return };
        let at = self.letter(self.focus, &area, x);
        if let Some(e) = self.edit_mut() {
            e.put(at, extend);
        }
        self.blink = true;
        self.soil_text();
    }

    fn mouse_down(&mut self, x: f32, y: f32, double: bool) {
        self.mouse = (x, y);
        let hit = self.hit(x, y);
        self.down = hit;
        self.grab = None;
        self.hide_tip();
        self.stop_timer(TIP);
        if let Some(h) = hit.filter(|h| !matches!(h, Hit::View | Hit::Nothing)) {
            self.soil_hit(h);
        }
        unsafe {
            SetCapture(self.hwnd);
        }
        if self.focus == Field::Name && self.text_area().is_some_and(|r| inside(&grown(&r, 5.0 * self.s), x, y)) {
            self.down = None;
            return self.drag_text(x, false);
        }
        self.finish_name();
        match hit {
            Some(Hit::Find) => {
                if self.focus != Field::Find {
                    self.set_focus(Field::Find);
                }
                if double {
                    self.find.all();
                    self.soil_text();
                } else {
                    self.drag_text(x, false);
                }
                return;
            }
            Some(Hit::Path) => {
                if self.focus == Field::Path && !double {
                    self.drag_text(x, false);
                } else {
                    self.set_focus(Field::Path);
                    self.path.all();
                    self.down = None;
                }
                return;
            }
            _ => {}
        }
        self.set_focus(Field::None);
        let (ctrl, shift) = (pressed(VK_CONTROL), pressed(VK_SHIFT));
        match hit {
            Some(Hit::Thumb) => self.grip = (y, self.scroll),
            Some(Hit::Edge(0)) if double => {
                self.set_column(0, 0);
                self.prefs.save();
            }
            Some(Hit::Edge(i)) => {
                // Con el nombre ocupando lo que sobra, los bordes no seguirían al ratón
                if self.prefs.columns[0] == 0 {
                    self.prefs.columns[0] = (self.columns()[0].3 / self.s) as i32;
                }
                self.grab = Some(Grab::Edge { i, x, was: self.prefs.columns[i] });
            }
            Some(Hit::Row(i)) if double && !ctrl && !shift => {
                self.choose(i, false, false);
                self.open_rows();
            }
            Some(Hit::Row(i)) => {
                let was = self.rows[i].sel;
                // En detalles, a la derecha del nombre empieza el recuadro, no el arrastre
                let left = self.area(Hit::Row(i)).map_or(x, |r| r.left);
                let blank = self.shape.view == View::Details && x > left + self.columns()[0].3 && !was;
                let alone = was && !ctrl && !shift;
                if !alone {
                    self.choose(i, ctrl, shift);
                }
                self.grab = Some(if blank {
                    self.base = if ctrl { self.selected() } else { HashSet::new() };
                    Grab::Lasso { from: self.within_view(x, y), at: (x, y) }
                } else {
                    Grab::Row { i, at: (x, y), alone }
                });
            }
            Some(Hit::View) if inside(&self.rail(), x, y) && self.most_scroll() > 0.0 => {
                let v = self.view();
                let ahead = self.area(Hit::Thumb).is_some_and(|r| y > r.bottom);
                let by = (v.bottom - v.top) * 0.9;
                self.wheel(if ahead { by } else { -by });
            }
            Some(Hit::View) => {
                if !ctrl {
                    self.choose_none();
                }
                self.base = self.selected();
                self.grab = Some(Grab::Lasso { from: self.within_view(x, y), at: (x, y) });
            }
            _ => {}
        }
    }

    fn selected(&self) -> HashSet<usize> {
        self.rows.iter().enumerate().filter(|r| r.1.sel).map(|r| r.0).collect()
    }

    fn mouse_up(&mut self, x: f32, y: f32) {
        let down = self.down.take();
        let grab = self.grab.take();
        unsafe {
            let _ = ReleaseCapture();
        }
        if self.lasso.take().is_some() {
            self.soil_view();
        }
        if let Some(h) = down {
            self.soil_hit(h);
        }
        match grab {
            Some(Grab::Edge { .. }) => return self.prefs.save(),
            Some(Grab::Row { i, alone: true, .. }) => self.choose(i, false, false),
            _ => {}
        }
        let hit = self.hit(x, y);
        self.over(hit);
        if let Some(h) = hit.filter(|_| hit == down) {
            self.click(h);
        }
    }

    /// Se ha perdido el ratón a medias.
    fn let_go(&mut self) {
        (self.down, self.grab) = (None, None);
        if self.lasso.take().is_some() {
            self.soil_view();
        }
    }

    fn click(&mut self, hit: Hit) {
        if !self.can(hit) {
            return;
        }
        match hit {
            Hit::Tab(i) => self.switch(i),
            Hit::Shut(i) => self.shut(i),
            Hit::NewTab => self.new_tab(Loc::Home, true),
            Hit::Theme => {
                self.prefs.theme = if self.prefs.light() { Theme::Dark } else { Theme::Light };
                self.prefs.save();
                self.frame_color();
                self.moving = true;
            }
            Hit::Min => self.later.push(Later::Show(SW_MINIMIZE)),
            Hit::Max => self.later.push(Later::Show(if self.maximized { SW_RESTORE } else { SW_MAXIMIZE })),
            Hit::Close => self.later.push(Later::Close),
            Hit::Back => self.step_back(true),
            Hit::Ahead => self.step_back(false),
            Hit::Up => self.up(),
            Hit::Reload => self.refresh(),
            Hit::Crumb(i) => {
                if let Some((_, loc)) = self.trail().into_iter().nth(i) {
                    self.go(loc);
                }
            }
            Hit::Nav(0) => self.go(Loc::Home),
            Hit::Pc => self.go(Loc::Pc),
            Hit::Net => self.go(Loc::Net),
            Hit::Fold => self.fold_pc(),
            Hit::Nav(_) | Hit::Drive(_) | Hit::Card(_) => {
                if let Some(p) = self.nav_path(hit) {
                    self.go(Loc::Folder(p));
                }
            }
            Hit::Band(i) => self.fold_band(i),
            Hit::Column(i) => self.order_by([By::Name, By::Date, By::Kind, By::Size][i]),
            Hit::New | Hit::Sort | Hit::Views => {
                if let Some(r) = self.area(hit) {
                    let at = self.to_screen(r.left, r.bottom + 2.0);
                    self.later.push(Later::Pop(hit, at));
                }
            }
            Hit::Cut | Hit::Copy => self.later.push(Later::ToClipboard(self.chosen(), hit == Hit::Cut)),
            Hit::Paste => self.paste(),
            Hit::Rename => self.start_name(),
            Hit::Delete => self.delete(self.chosen(), pressed(VK_SHIFT)),
            Hit::Pin => {
                if let Some(p) = self.to_pin() {
                    self.pin(&p);
                }
            }
            Hit::Details => self.show_details(),
            Hit::QuickDetails => self.reshape(Shape { view: View::Details, ..self.shape }),
            Hit::QuickIcons => self.reshape(Shape { view: View::Large, ..self.shape }),
            Hit::Undo => {
                self.note_on = false;
                self.take_back();
            }
            Hit::Bin => self.later.push(Later::Bin),
            _ => {}
        }
    }

    fn deed(&mut self, deed: Deed) {
        let shape = self.shape;
        match deed {
            Deed::Nothing => {}
            Deed::Look(view) => self.reshape(Shape { view, ..shape }),
            Deed::Order(by) => self.reshape(Shape { by, ..shape }),
            Deed::Down(down) => self.reshape(Shape { down, ..shape }),
            Deed::Group(group) => self.reshape(Shape { group, ..shape }),
            Deed::Folder => self.make(false),
            Deed::Text => self.make(true),
        }
    }

    fn refresh(&mut self) {
        self.drives = shell::drives();
        self.soil(self.side_area());
        self.load(true);
    }

    fn to_screen(&self, x: f32, y: f32) -> POINT {
        let mut at = POINT { x: x as i32, y: y as i32 };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut at);
        }
        at
    }

    fn context(&mut self, x: f32, y: f32) {
        self.finish_name();
        let at = self.to_screen(x, y);
        let hit = self.hit(x, y);
        if let Some(Hit::Row(i)) = hit {
            if !self.rows[i].sel {
                self.choose(i, false, false);
            }
            return self.later.push(Later::Menu { paths: self.chosen(), folder: None, at });
        }
        match (hit, self.folder().map(Path::to_path_buf)) {
            (Some(Hit::View | Hit::Band(_)), folder @ Some(_)) => {
                self.choose_none();
                self.later.push(Later::Menu { paths: Vec::new(), folder, at });
            }
            (Some(h @ (Hit::Nav(_) | Hit::Drive(_) | Hit::Card(_))), _) => {
                if let Some(p) = self.nav_path(h) {
                    self.later.push(Later::Menu { paths: vec![p], folder: None, at });
                }
            }
            _ => {}
        }
    }

    fn middle(&mut self, x: f32, y: f32) {
        match self.hit(x, y) {
            Some(Hit::Tab(i) | Hit::Shut(i)) => self.shut(i),
            Some(Hit::Pc) => self.new_tab(Loc::Pc, false),
            Some(h) if matches!(h, Hit::Row(_) | Hit::Card(_) | Hit::Nav(_) | Hit::Drive(_)) => {
                let file = matches!(h, Hit::Row(i) if !self.rows[i].entry.dir);
                if let Some(p) = self.nav_path(h).filter(|_| !file) {
                    self.new_tab(Loc::Folder(p), false);
                }
            }
            _ => {}
        }
    }

    fn wheel(&mut self, by: f32) {
        self.scroll_to = (self.scroll_to + by).clamp(0.0, self.most_scroll());
        self.moving |= self.scroll_to != self.scroll;
    }

    // ---- Arrastre

    /// La carpeta que hay bajo un punto.
    fn drop_path(&self, hit: Hit) -> Option<PathBuf> {
        let folder = |l: &Loc| if let Loc::Folder(p) = l { Some(p.clone()).filter(|p| !shell::server(p)) } else { None };
        match hit {
            Hit::Row(i) if self.rows.get(i)?.entry.dir => self.nav_path(hit),
            Hit::Row(_) | Hit::View | Hit::Band(_) => self.folder().map(Path::to_path_buf),
            Hit::Nav(_) | Hit::Drive(_) | Hit::Card(_) => self.nav_path(hit),
            Hit::Crumb(i) => folder(&self.trail().get(i)?.1),
            Hit::Tab(i) => folder(&self.tabs.get(i)?.loc),
            _ => None,
        }
    }

    fn drag_over(&mut self, x: f32, y: f32, can: impl Fn(&Path) -> bool) -> Option<PathBuf> {
        let hit = self.hit(x, y);
        let to = hit.and_then(|h| Some((h, self.drop_path(h)?))).filter(|t| can(&t.1));
        // Sobre un archivo se suelta en la carpeta entera
        let lit = to.as_ref().map(|t| if matches!(t.0, Hit::Band(_)) || matches!(t.0, Hit::Row(i) if !self.rows[i].entry.dir) { Hit::View } else { t.0 });
        if lit != self.drop {
            for h in [self.drop, lit].into_iter().flatten() {
                self.soil_hit(h);
            }
            self.drop = lit;
        }
        // Una de las que se llevan no se puede abrir
        let spring = hit.filter(|h| match h {
            Hit::Row(i) => to.is_some() && self.rows[*i].entry.dir,
            Hit::Nav(_) | Hit::Pc | Hit::Drive(_) | Hit::Card(_) | Hit::Crumb(_) | Hit::Tab(_) => true,
            _ => false,
        });
        match &mut self.dragging {
            Some((at, over, _)) if *over == spring => *at = (x, y),
            d => {
                if d.is_none() {
                    self.ticked = Instant::now();
                    unsafe {
                        SetTimer(Some(self.hwnd), DRAG, 10, None);
                    }
                }
                *d = Some(((x, y), spring, Instant::now()));
            }
        }
        to.map(|t| t.1)
    }

    /// Mientras se arrastra manda el bucle de Windows: aquí se abre sola la carpeta y se
    /// desplaza la lista al acercarse a un borde.
    fn drag_tick(&mut self) {
        let dt = self.ticked.elapsed().as_secs_f32().min(0.05);
        self.ticked = Instant::now();
        if let Some(((x, y), over, since)) = self.dragging {
            if let Some(h) = over.filter(|_| since.elapsed() > SPRING) {
                self.dragging = Some(((x, y), None, Instant::now()));
                match h {
                    Hit::Row(_) => {
                        if let Some(p) = self.nav_path(h) {
                            self.go(Loc::Folder(p));
                        }
                    }
                    h => self.click(h),
                }
            }
            self.edge_scroll(x, y, dt);
        }
        self.frame(dt);
    }

    fn edge_scroll(&mut self, x: f32, y: f32, dt: f32) {
        let (v, near) = (self.view(), 34.0 * self.s);
        if x < v.left || x > v.right {
            return;
        }
        let push = if y < v.top + near { (y - v.top - near).max(-near * 2.0) } else { (y - v.bottom + near).clamp(0.0, near * 2.0) };
        if push != 0.0 {
            self.wheel(push * dt * 22.0);
        }
    }

    fn drag_end(&mut self) {
        self.stop_timer(DRAG);
        self.dragging = None;
        if let Some(h) = self.drop.take() {
            self.soil_hit(h);
        }
    }

    // ---- Teclado

    fn key(&mut self, vk: VIRTUAL_KEY) -> bool {
        let (ctrl, shift, alt) = (pressed(VK_CONTROL), pressed(VK_SHIFT), pressed(VK_MENU));
        if self.focus != Field::None && !alt {
            match vk {
                VK_RETURN => self.accept(),
                VK_ESCAPE => {
                    if self.focus == Field::Find && !self.find.is_empty() {
                        self.find = Edit::default();
                        self.typed();
                    }
                    let naming = self.focus == Field::Name;
                    self.set_focus(Field::None);
                    if naming {
                        self.soil_view();
                    }
                }
                VK_V if ctrl => {
                    let text = shell::clipboard(self.hwnd).unwrap_or_default();
                    if let Some(e) = self.edit_mut() {
                        e.insert(&text);
                    }
                    self.typed();
                }
                VK_C | VK_X if ctrl => {
                    let chosen = self.edit(self.focus).chosen();
                    if !chosen.is_empty() {
                        shell::to_clipboard(self.hwnd, &chosen);
                        if vk == VK_X {
                            if let Some(e) = self.edit_mut() {
                                e.insert("");
                            }
                            self.typed();
                        }
                    }
                }
                VK_DOWN if self.focus == Field::Find => self.accept(),
                _ => {
                    let Some(e) = self.edit_mut() else { return false };
                    let before = e.len();
                    if !e.key(vk, shift, ctrl) {
                        return false;
                    }
                    if e.len() != before {
                        self.typed();
                    } else {
                        self.blink = true;
                        self.soil_text();
                    }
                }
            }
            return true;
        }
        let page = ((self.view().bottom - self.view().top) / self.grid.h).max(1.0) as usize;
        let none = self.sum.count == 0;
        let step = |app: &mut Self, way: Way, times: usize| {
            // Sin nada elegido, la primera flecha elige el primero
            let to = if none { app.grid.edge(false) } else { (0..times).fold(app.cursor.min(app.rows.len().saturating_sub(1)), |i, _| app.grid.next(i, way)) };
            app.choose(to, false, shift);
        };
        match vk {
            VK_LEFT if alt => self.step_back(true),
            VK_RIGHT if alt => self.step_back(false),
            VK_UP if alt => self.up(),
            VK_D if alt => self.set_focus_all(Field::Path),
            VK_P if alt && shift => self.show_details(),
            VK_RETURN if alt => {
                let mut paths = self.chosen();
                if paths.is_empty() {
                    paths.extend(self.folder().map(Path::to_path_buf));
                }
                if !paths.is_empty() {
                    self.later.push(Later::Verb(paths, "properties"));
                }
            }
            _ if alt => return false,
            VK_LEFT => step(self, Way::Left, 1),
            VK_RIGHT => step(self, Way::Right, 1),
            VK_UP => step(self, Way::Up, 1),
            VK_DOWN => step(self, Way::Down, 1),
            VK_PRIOR => step(self, Way::Up, page),
            VK_NEXT => step(self, Way::Down, page),
            VK_HOME => self.choose(self.grid.edge(false), false, shift),
            VK_END => self.choose(self.grid.edge(true), false, shift),
            VK_RETURN => self.open_rows(),
            VK_BACK => self.step_back(true),
            VK_DELETE if self.can(Hit::Delete) => self.delete(self.chosen(), shift),
            VK_ESCAPE => {
                self.choose_none();
                // Como en Windows, se olvida lo cortado
                if self.clip.cut {
                    self.later.push(Later::Spent(self.clip.number));
                }
            }
            VK_F2 => self.start_name(),
            VK_F3 => self.set_focus_all(Field::Find),
            VK_F4 => self.set_focus_all(Field::Path),
            VK_F5 => self.refresh(),
            VK_APPS => self.key_menu(),
            VK_F10 if shift => self.key_menu(),
            VK_A if ctrl => {
                let seen: Vec<bool> = (0..self.rows.len()).map(|i| self.grid.at(i).is_some()).collect();
                self.select(|i, _| seen[i]);
            }
            VK_F | VK_E if ctrl => self.set_focus_all(Field::Find),
            VK_L if ctrl => self.set_focus_all(Field::Path),
            VK_R if ctrl => self.refresh(),
            VK_T if ctrl => self.new_tab(Loc::Home, true),
            VK_W if ctrl => self.shut(self.cur),
            VK_H if ctrl => {
                self.hidden = !self.hidden;
                self.load(true);
            }
            VK_N if ctrl && shift => self.make(false),
            VK_N if ctrl => self.later.push(Later::Window(self.tab().loc.clone())),
            VK_Z if ctrl => self.take_back(),
            VK_TAB if ctrl => {
                let n = self.tabs.len();
                self.switch((self.cur + if shift { n - 1 } else { 1 }) % n);
            }
            VK_C | VK_X if ctrl => self.click(if vk == VK_X { Hit::Cut } else { Hit::Copy }),
            VK_V if ctrl => self.click(Hit::Paste),
            VIRTUAL_KEY(n @ 0x31..=0x38) if ctrl && shift => self.reshape(Shape { view: View::ALL[n as usize - 0x31].0, ..self.shape }),
            _ => return false,
        }
        true
    }

    /// El menú, sin ratón: junto a lo elegido.
    fn key_menu(&mut self) {
        let row = self.rows.iter().position(|r| r.sel).and_then(|i| self.area(Hit::Row(i)));
        let v = self.view();
        let (x, y) = row.map_or((v.left + 20.0, v.top + 20.0), |r| (r.left + 24.0 * self.s, (r.top + r.bottom) / 2.0));
        let at = self.to_screen(x, y);
        let paths = self.chosen();
        let folder = self.folder().map(Path::to_path_buf).filter(|_| paths.is_empty());
        if !paths.is_empty() || folder.is_some() {
            self.later.push(Later::Menu { paths, folder, at });
        }
    }

    fn set_focus_all(&mut self, field: Field) {
        self.finish_name();
        self.set_focus(field);
        if let Some(e) = self.edit_mut() {
            e.all();
        }
    }

    fn char(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        if let Some(e) = self.edit_mut() {
            e.insert(c.encode_utf8(&mut [0; 4]));
            return self.typed();
        }
        // Varias letras seguidas buscan un nombre que empiece así; una sola va pasando por los suyos
        let mut text = self.seek.take().filter(|s| s.1.elapsed() < Duration::from_secs(1)).map_or(String::new(), |s| s.0);
        text.extend(c.to_lowercase());
        let first = text.chars().next().unwrap_or(c);
        let again = text.chars().all(|c| c == first);
        let look = if again { first.to_string() } else { text.clone() };
        let n = self.rows.len();
        let from = if self.sum.count == 0 { 0 } else { self.cursor + again as usize };
        let found = (0..n).map(|k| (from + k) % n).find(|i| self.rows[*i].entry.name.to_lowercase().starts_with(&look));
        self.seek = Some((text, Instant::now()));
        if let Some(i) = found {
            self.choose(i, false, false);
        }
    }

    // ---- Ventana

    fn frame_color(&self) {
        let dark = BOOL::from(!self.prefs.light());
        unsafe {
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const _, 4);
        }
    }

    fn scale(&mut self, dpi: u32) {
        let s = dpi as f32 / 96.0;
        if s != self.s {
            self.painter.forget_text();
            self.widths.borrow_mut().clear();
            if let Ok(f) = fonts(&self.painter, s) {
                (self.fonts, self.s) = (f, s);
            }
            self.pictures.clear();
            self.asked.clear();
            self.snap();
        }
    }

    /// Todo a su sitio sin animarlo: ha cambiado el tamaño de la ventana.
    fn snap(&mut self) {
        self.lay();
        self.moves.clear();
        self.scroll = self.scroll_to;
        self.side_scroll = self.side_scroll.clamp(0.0, self.side_most());
        self.find_width = self.find_goal();
        self.mark = self.mark_goal();
        self.soil_all();
    }

    fn resized(&mut self) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
            self.maximized = IsZoomed(self.hwnd).as_bool();
            if IsIconic(self.hwnd).as_bool() {
                self.surface = None;
                return;
            }
        }
        let size = (r.right.max(1), r.bottom.max(1));
        if size != self.size {
            self.size = size;
            self.snap();
        }
    }

    fn find_goal(&self) -> f32 {
        let open = self.focus == Field::Find || !self.find.is_empty();
        self.s * match (self.narrow(), open) {
            (true, false) => 38.0,
            (true, true) => 150.0,
            (false, false) => 220.0,
            (false, true) => 300.0,
        }
    }

    fn mark_goal(&self) -> f32 {
        let here = self.here();
        self.navs().into_iter().find(|n| n.0 == here).map_or(0.0, |n| n.1)
    }

    /// Avanza las animaciones y apunta lo que ensucian. Devuelve si alguna sigue en marcha.
    fn step(&mut self, dt: f32) -> bool {
        // Con las animaciones de Windows desactivadas, todo llega al momento
        let dt = if self.calm { 10.0 } else { dt };
        let mut on = false;
        if approach(&mut self.light, if self.prefs.light() { 1.0 } else { 0.0 }, dt, 0.07, 0.004) {
            self.palette = Palette::at(self.light);
            self.soil_all();
            on = true;
        }

        if let Some(h) = self.hover.filter(|h| !matches!(h, Hit::Nothing | Hit::View)) {
            self.heat.entry(h).or_insert(0.0);
        }
        let hover = self.hover;
        let mut warm = Vec::new();
        self.heat.retain(|h, v| {
            let to = if Some(*h) == hover { 1.0 } else { 0.0 };
            if approach(v, to, dt, 0.045, 0.02) {
                warm.push(*h);
            }
            *v > 0.0 || to > 0.0
        });
        on |= !warm.is_empty();
        for h in warm {
            self.soil_hit(h);
        }

        if self.lasso.is_some() {
            let (x, y) = self.mouse;
            let was = self.scroll_to;
            self.edge_scroll(x.clamp(self.view().left, self.view().right), y, dt.min(0.05));
            if self.scroll_to != was {
                self.scroll = self.scroll_to;
                self.pull_lasso();
                on = true;
            }
        }
        let was = self.scroll;
        if approach(&mut self.scroll, self.scroll_to, dt, 0.05, 0.6) {
            self.slide((self.scroll.round() - was.round()) as i32);
            on = true;
        }
        let goal = self.mark_goal();
        if approach(&mut self.mark, goal, dt, 0.05, 0.5) {
            self.soil(self.side_area());
            on = true;
        }
        if !self.nav_from.is_empty() {
            self.nav_from.retain(|_, v| approach(v, 0.0, dt, 0.06, 0.5) && *v != 0.0);
            self.soil(self.side_area());
            on = true;
        }
        if !self.moves.is_empty() {
            self.moves.retain(|_, m| {
                let live = approach(&mut m.0, 0.0, dt, 0.05, 0.6) | approach(&mut m.1, 0.0, dt, 0.05, 0.6) | approach(&mut m.2, 1.0, dt, 0.05, 0.02);
                live && *m != (0.0, 0.0, 1.0)
            });
            self.soil_view();
            on = true;
        }
        let goal = self.find_goal();
        if approach(&mut self.find_width, goal, dt, 0.05, 0.6) {
            self.soil(self.road_area());
            on = true;
        }
        if approach(&mut self.note_up, if self.note_on { 1.0 } else { 0.0 }, dt, 0.05, 0.01) {
            self.soil(self.note_area());
            on = true;
        }
        if self.view_age < ENTER && !self.held {
            self.view_age += dt;
            self.soil_view();
            on = true;
        }
        let mut young = false;
        for t in self.tabs.iter_mut().filter(|t| t.age < 0.2) {
            t.age += dt;
            young = true;
        }
        if young {
            self.soil(rect(0.0, 0.0, self.wide(), TABS * self.s));
            on = true;
        }
        on
    }

    /// La lista ha bajado `by` píxeles: lo ya dibujado se corre y solo se pinta lo que asoma.
    fn slide(&mut self, by: i32) {
        let v = self.view();
        let tall = (v.bottom - v.top) as i32;
        let whole = [v.left, v.top, v.right, v.bottom].iter().all(|n| n.fract() == 0.0);
        let quiet = self.moves.is_empty() && self.view_age >= ENTER && self.lasso.is_none() && self.drop.is_none() && self.note_up == 0.0 && self.tip.is_none();
        let clean = !self.dirt.iter().any(|d| meet(d, &v));
        let Some(f) = self.surface.as_ref().filter(|f| f.size == self.size && whole && quiet && clean && by.abs() < tall * 3 / 4) else {
            return self.soil_view();
        };
        if by == 0 {
            return;
        }
        let (x, y, w) = (v.left as i32, v.top as i32, (v.right - v.left) as i32);
        let (from, to) = (y + by.max(0), y - by.min(0));
        unsafe {
            let _ = BitBlt(f.dc, x, to, w, tall - by.abs(), Some(f.dc), x, from, SRCCOPY);
        }
        let mut rail = self.rail();
        rail.left = rail.left.floor();
        let strip = Rect { right: rail.left, ..v };
        self.soil(if by > 0 { Rect { top: v.bottom - by as f32, ..strip } } else { Rect { bottom: v.top - by as f32, ..strip } });
        self.soil(rail);
        self.slid = true;
    }

    fn paint(&mut self) {
        if self.surface.as_ref().is_none_or(|f| f.size != self.size) {
            self.surface = None;
            self.surface = Surface::new(self.size.0, self.size.1).inspect_err(|e| log(&format!("dibujo: {e}"))).ok();
            self.soil_all();
        }
        let dirt = std::mem::take(&mut self.dirt);
        let whole = rect(0.0, 0.0, self.wide(), self.tall());
        let mut done = Vec::new();
        for d in dirt {
            let d = cut(&d, &whole);
            let Some(f) = &self.surface else { return };
            let clip = RECT { left: d.left.floor() as i32, top: d.top.floor() as i32, right: d.right.ceil() as i32, bottom: d.bottom.ceil() as i32 };
            if clip.right <= clip.left || clip.bottom <= clip.top {
                continue;
            }
            unsafe {
                let _ = GdiFlush();
                self.painter.begin(f.bits, f.size.0, f.size.1, clip);
            }
            let hits = self.draw();
            self.painter.end();
            self.hits = hits;
            done.push(clip);
        }
        if std::mem::take(&mut self.slid) {
            let v = self.view();
            done.push(RECT { left: v.left as i32, top: v.top as i32, right: v.right as i32, bottom: v.bottom as i32 });
        }
        // A la pantalla de una vez, para que no se vea a medias
        unsafe {
            let dc = GetDC(Some(self.hwnd));
            done.into_iter().for_each(|r| self.show(dc, r));
            ReleaseDC(Some(self.hwnd), dc);
        }
        self.ask_pictures();
    }

    /// Un .bmp y, al lado, lo que ha costado cada fotograma.
    fn save_photo(&self, to: &Path, times: &[u128]) {
        let Some(f) = &self.surface else { return };
        let (w, h) = f.size;
        let bytes = unsafe { std::slice::from_raw_parts(f.bits, (w * h * 4) as usize) };
        let mut out = b"BM".to_vec();
        for n in [54 + bytes.len() as u32, 0, 54, 40, w as u32, -h as u32, 32 << 16 | 1, 0, 0, 0, 0, 0, 0] {
            out.extend(n.to_le_bytes());
        }
        out.extend(bytes);
        let at = |k: usize| times.get(times.len() * k / 100).copied().unwrap_or(0);
        let text = format!("{w}x{h} escala {} fotogramas {} mediana {} us p95 {} us\n", self.s, times.len(), at(50), at(95));
        if std::fs::write(to, out).and(std::fs::write(to.with_extension("txt"), text)).is_err() {
            log("no se ha podido guardar la foto");
        }
    }

    fn show(&self, dc: HDC, r: RECT) {
        if let Some(f) = &self.surface {
            unsafe {
                let _ = BitBlt(dc, r.left, r.top, r.right - r.left, r.bottom - r.top, Some(f.dc), r.left, r.top, SRCCOPY);
            }
        }
    }

    /// Pide la imagen de lo que se ve y aún no la tiene.
    fn ask_pictures(&mut self) {
        let side = self.shape.view.icon() * self.s;
        let wants: Vec<Want> = self.seen().into_iter().filter_map(|i| self.wants(&self.rows[i], side)).collect();
        let held: usize = self.pictures.values().filter_map(|k| k.image.as_ref()).map(|b| b.data().len()).sum();
        if held > MOST_PICTURES {
            let now: HashSet<(PathBuf, i32, bool)> = wants.iter().map(|w| (w.key.clone(), w.side, w.thumb)).collect();
            self.pictures.retain(|k, _| now.contains(k));
        }
        let mut missing: Vec<Want> = Vec::new();
        for w in wants {
            let known = self.pictures.get(&(w.key.clone(), w.side, w.thumb)).is_some_and(|k| k.when == w.when);
            if !known && !missing.iter().any(|m| m.key == w.key && m.thumb == w.thumb) {
                missing.push(w);
            }
        }
        // Lo ya pedido sigue su curso: repetirlo haría leer dos veces lo que está a medias
        if missing.iter().any(|w| !self.asked.contains(w)) {
            self.asked = missing.clone();
            self.reader.pictures(missing);
        }
    }

    /// Un fotograma si hace falta. Devuelve si hay que seguir.
    fn frame(&mut self, dt: f32) -> bool {
        if self.held {
            return false;
        }
        if self.moving || !self.dirt.is_empty() {
            self.moving = self.step(dt);
            if !self.dirt.is_empty() {
                self.paint();
            }
            // Bajo un ratón quieto puede haber pasado a estar otra cosa
            if self.down.is_none() && self.tracking && self.dragging.is_none() {
                let hit = self.hit(self.mouse.0, self.mouse.1);
                self.over(hit);
            }
        }
        self.moving || !self.dirt.is_empty()
    }
}

// ---- Lo que llama el arrastre

/// Señala dónde caería lo que se lleva y dice qué carpeta es.
pub fn drag_over(x: f32, y: f32, can: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    with(|a| {
        let to = a.drag_over(x, y, can);
        a.drag_tick();
        to
    })
    .flatten()
}

pub fn drag_end() {
    with(App::drag_end);
}

pub fn operate(act: Act, number: Option<u32>) {
    with(|a| a.operate(act, number));
}

/// Lo aplazado, ya con la aplicación libre.
fn settle(hwnd: HWND) {
    while let Some(work) = with(|a| std::mem::take(&mut a.later)).filter(|w| !w.is_empty()) {
        for w in work {
            run_later(hwnd, w);
        }
    }
}

fn menu_lines(app: &App, which: Hit) -> Vec<(Choice, Deed)> {
    let line = |text, on, deed| (Choice { text, on }, deed);
    let gap = || (Choice { text: "", on: false }, Deed::Nothing);
    let shape = app.shape;
    match which {
        Hit::New => vec![line("Carpeta", false, Deed::Folder), line("Documento de texto", false, Deed::Text)],
        Hit::Views => View::ALL.iter().map(|v| line(v.2, v.0 == shape.view, Deed::Look(v.0))).collect(),
        _ => {
            let mut out: Vec<_> = By::ALL.iter().skip(1).map(|b| line(b.2, b.0 == shape.by, Deed::Order(b.0))).collect();
            out.push(gap());
            out.push(line("Ascendente", !shape.down, Deed::Down(false)));
            out.push(line("Descendente", shape.down, Deed::Down(true)));
            out.push(gap());
            let names = ["Sin agrupar", "Agrupar por nombre", "Agrupar por fecha de modificación", "Agrupar por tipo", "Agrupar por tamaño"];
            out.extend(By::ALL.iter().zip(names).map(|(b, name)| line(name, b.0 == shape.group, Deed::Group(b.0))));
            out
        }
    }
}

fn run_later(hwnd: HWND, work: Later) {
    let reload = || {
        with(|a| a.load(true));
    };
    match work {
        Later::Open(path) => {
            shell::open(hwnd, &path);
        }
        Later::Bin => shell::open_bin(),
        Later::Close => unsafe {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        },
        Later::Show(how) => unsafe {
            let _ = ShowWindow(hwnd, how);
        },
        Later::Window(loc) => {
            let mut me = std::process::Command::new(std::env::current_exe().unwrap_or_default());
            me.arg("--archivos");
            if let Loc::Folder(p) = loc {
                me.arg(p);
            }
            if let Err(e) = me.spawn() {
                log(&format!("otra ventana: {e}"));
            }
        }
        Later::Verb(paths, verb) => {
            if let Err(e) = shell::verb(hwnd, &paths, verb) {
                log(&format!("{verb}: {e}"));
            }
        }
        Later::ToClipboard(paths, cut) => {
            if let Err(e) = drag::to_clipboard(&paths, cut) {
                log(&format!("copiar: {e}"));
                with(|a| a.tell("No se ha podido copiar", false, false));
            }
            #[cfg(feature = "prueba")]
            run_later(hwnd, Later::Clip);
        }
        Later::Clip => {
            let clip = drag::clip();
            with(|a| {
                let cut: HashSet<PathBuf> = if clip.cut { clip.paths.iter().cloned().collect() } else { HashSet::new() };
                if cut != a.cut {
                    a.cut = cut;
                    a.soil_view();
                }
                a.clip = clip;
                a.soil(a.tools_area());
            });
        }
        Later::Spent(number) => {
            drag::spent(number);
            #[cfg(feature = "prueba")]
            run_later(hwnd, Later::Clip);
        }
        Later::Paste(to) => {
            // Lo del portapapeles puede haber cambiado sin que haya llegado el aviso
            let clip = drag::clip();
            if clip.paths.is_empty() {
                if let Err(e) = shell::verb(hwnd, &[to], "paste") {
                    log(&format!("pegar: {e}"));
                    with(|a| a.tell("No hay archivos que pegar", false, false));
                }
            } else if ops::copies(&clip.paths, &to, !clip.cut, clip.cut).is_none() {
                let own = clip.paths.iter().any(|p| ops::within(&to, p));
                with(|a| if own { a.tell("Una carpeta no cabe dentro de sí misma", false, false) });
            } else {
                let act = if clip.cut { Act::Move(clip.paths, to) } else { Act::Copy(clip.paths, to) };
                operate(act, clip.cut.then_some(clip.number));
            }
        }
        Later::Drag(i) => {
            let Some((paths, image)) = with(|a| (a.chosen(), a.drag_image(i))) else { return };
            unsafe {
                let _ = ReleaseCapture();
            }
            if let Err(e) = drag::carry(hwnd, &paths, image) {
                log(&format!("arrastrar: {e}"));
            }
            with(|a| {
                a.drag_end();
                a.let_go();
                a.tracking = false;
            });
            reload();
        }
        Later::Pop(which, at) => {
            let Some(lines) = with(|a| menu_lines(a, which)) else { return };
            let (lines, deeds): (Vec<Choice>, Vec<Deed>) = lines.into_iter().unzip();
            if let Some(deed) = shell::pop(hwnd, &lines, at).and_then(|i| deeds.get(i).copied()) {
                with(|a| a.deed(deed));
            }
        }
        Later::Menu { paths, folder, at } => {
            // En carpetas sueltas, lo nuestro va arriba
            let one = paths.first().filter(|p| paths.len() == 1 && p.is_dir()).cloned();
            let pinned = one.as_ref().and_then(|p| with(|a| a.pins.contains(p))).unwrap_or(false);
            let extra: Vec<&str> = match (&one, &folder) {
                (Some(_), _) => vec!["Abrir en una pestaña nueva", if pinned { "Desanclar de BetterTask" } else { "Anclar en BetterTask" }],
                (None, Some(_)) => vec!["Ver…", "Ordenar y agrupar…", "Actualizar", "Nueva carpeta"],
                _ => vec![],
            };
            match shell::menu(hwnd, &paths, folder.as_deref(), &extra, at) {
                Ok(Picked::Ours(i)) => {
                    with(|a| match (&one, i) {
                        (Some(p), 0) => a.new_tab(Loc::Folder(p.clone()), true),
                        (Some(p), _) => a.pin(p),
                        (None, 0) => a.later.push(Later::Pop(Hit::Views, at)),
                        (None, 1) => a.later.push(Later::Pop(Hit::Sort, at)),
                        (None, 2) => a.refresh(),
                        _ => a.make(false),
                    });
                }
                Ok(Picked::Verb(verb)) => match verb.as_str() {
                    "rename" => {
                        with(|a| if a.chosen() == paths { a.start_name() });
                    }
                    "delete" => {
                        with(|a| a.delete(paths, pressed(VK_SHIFT)));
                    }
                    "cut" | "copy" => run_later(hwnd, Later::ToClipboard(paths, verb == "cut")),
                    _ => {
                        if let Some(to) = folder.or(one) {
                            run_later(hwnd, Later::Paste(to));
                        }
                    }
                },
                Ok(Picked::Other) => reload(),
                Err(e) => log(&format!("menú: {e}")),
            }
        }
    }
}

fn point(lp: LPARAM) -> (f32, f32) {
    ((lp.0 & 0xffff) as i16 as f32, (lp.0 >> 16 & 0xffff) as i16 as f32)
}

extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let out = unsafe { handle(hwnd, msg, wp, lp) };
    settle(hwnd);
    out.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) })
}

/// Nada si el mensaje es para Windows.
unsafe fn handle(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let zero = Some(LRESULT(0));
    match msg {
        // Sin barra de título: el resto del marco se queda para poder cambiar el tamaño
        WM_NCCALCSIZE if wp.0 != 0 => {
            let p = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
            let top = p.rgrc[0].top;
            DefWindowProcW(hwnd, msg, wp, lp);
            p.rgrc[0].top = top + if IsZoomed(hwnd).as_bool() { frame_height(hwnd) } else { 0 };
            zero
        }
        WM_NCHITTEST => {
            let usual = DefWindowProcW(hwnd, msg, wp, lp);
            if usual.0 as u32 != HTCLIENT {
                return Some(usual);
            }
            let (x, y) = point(lp);
            let mut p = POINT { x: x as i32, y: y as i32 };
            let _ = ScreenToClient(hwnd, &mut p);
            let hit = with(|a| {
                if !a.maximized && p.y < (6.0 * a.s) as i32 {
                    return HTTOP;
                }
                match a.hit(p.x as f32, p.y as f32) {
                    // Con esto Windows 11 ofrece sus diseños de ventana
                    Some(Hit::Max) => HTMAXBUTTON,
                    None if (p.y as f32) < TABS * a.s => HTCAPTION,
                    _ => HTCLIENT,
                }
            });
            Some(LRESULT(hit.unwrap_or(HTCLIENT) as isize))
        }
        WM_NCMOUSEMOVE => {
            let on = wp.0 as u32 == HTMAXBUTTON;
            with(|a| a.over(on.then_some(Hit::Max)));
            if on { zero } else { None }
        }
        WM_NCMOUSELEAVE => {
            with(|a| if a.hover == Some(Hit::Max) { a.over(None) });
            None
        }
        WM_NCLBUTTONDOWN if wp.0 as u32 == HTMAXBUTTON => {
            with(|a| a.down = Some(Hit::Max));
            zero
        }
        WM_NCLBUTTONUP if wp.0 as u32 == HTMAXBUTTON => {
            with(|a| if a.down.take() == Some(Hit::Max) { a.click(Hit::Max) });
            zero
        }
        WM_MOUSEMOVE => {
            let (x, y) = point(lp);
            with(|a| a.mouse_move(x, y));
            zero
        }
        WM_MOUSELEAVE => {
            // En el escritorio de pruebas el ratón de verdad siempre está fuera
            #[cfg(feature = "prueba")]
            return zero;
            #[cfg(not(feature = "prueba"))]
            with(|a| {
                a.tracking = false;
                a.over(None);
            });
            #[cfg(not(feature = "prueba"))]
            zero
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = point(lp);
            with(|a| a.mouse_down(x, y, msg == WM_LBUTTONDBLCLK));
            zero
        }
        WM_LBUTTONUP => {
            let (x, y) = point(lp);
            with(|a| a.mouse_up(x, y));
            zero
        }
        WM_CAPTURECHANGED => {
            with(|a| if HWND(lp.0 as *mut _) != hwnd { a.let_go() });
            zero
        }
        WM_RBUTTONUP => {
            let (x, y) = point(lp);
            with(|a| a.context(x, y));
            zero
        }
        WM_MBUTTONUP => {
            let (x, y) = point(lp);
            with(|a| a.middle(x, y));
            zero
        }
        // Los botones laterales del ratón
        WM_XBUTTONUP => {
            with(|a| a.step_back(wp.0 >> 16 & 0xffff == 1));
            Some(LRESULT(1))
        }
        WM_MOUSEWHEEL => {
            let (x, _) = point(lp);
            let turn = (wp.0 >> 16 & 0xffff) as i16 as f32 / 120.0;
            let mut p = POINT { x: x as i32, y: 0 };
            let _ = ScreenToClient(hwnd, &mut p);
            with(|a| {
                let by = turn * 110.0 * a.s;
                if wp.0 as u32 & 0x0008 != 0 {
                    // Con Ctrl, iconos más grandes o más pequeños
                    a.reshape(Shape { view: a.shape.view.next(turn > 0.0), ..a.shape });
                } else if (p.x as f32) < a.side_width() {
                    a.side_scroll = (a.side_scroll - by).clamp(0.0, a.side_most());
                    a.soil(a.side_area());
                } else {
                    a.wheel(-by);
                }
            });
            zero
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => with(|a| a.key(VIRTUAL_KEY(wp.0 as u16))).filter(|used| *used).map(|_| LRESULT(0)),
        WM_CHAR => {
            // Los símbolos de fuera del plano básico llegan en dos mitades, que aquí no hacen falta
            if let Some(c) = char::from_u32(wp.0 as u32).filter(|_| !pressed(VK_CONTROL) || pressed(VK_MENU)) {
                with(|a| a.char(c));
            }
            zero
        }
        WM_SETCURSOR if (lp.0 & 0xffff) as u32 == HTCLIENT => {
            let shape = with(|a| {
                let naming = a.focus == Field::Name && a.text_area().is_some_and(|r| inside(&r, a.mouse.0, a.mouse.1));
                match a.hover {
                    Some(Hit::Edge(_)) => IDC_SIZEWE,
                    Some(Hit::Find) => IDC_IBEAM,
                    Some(Hit::Path) if a.focus == Field::Path => IDC_IBEAM,
                    _ if naming => IDC_IBEAM,
                    _ => IDC_ARROW,
                }
            });
            SetCursor(LoadCursorW(None, shape.unwrap_or(IDC_ARROW)).ok());
            Some(LRESULT(1))
        }
        WM_TIMER => {
            with(|a| match wp.0 {
                BLINK => {
                    a.blink = !a.blink;
                    a.soil_text();
                }
                RELOAD => {
                    a.stop_timer(RELOAD);
                    // Mientras se escribe un nombre no se mueve nada
                    if a.focus != Field::Name {
                        a.load(true);
                    }
                }
                NOTE => {
                    a.stop_timer(NOTE);
                    a.note_on = false;
                    a.moving = true;
                }
                TIP => {
                    a.stop_timer(TIP);
                    a.tip = a.hover.filter(|_| a.down.is_none());
                    if let Some(r) = a.tip_rect() {
                        a.soil(r);
                    }
                }
                HOLD => {
                    a.stop_timer(HOLD);
                    a.held = false;
                }
                DRAG => a.drag_tick(),
                _ => {}
            });
            zero
        }
        WM_NEWS => {
            with(|a| a.news());
            zero
        }
        // Suelen llegar muchos seguidos: se espera a que paren
        WM_WATCH => {
            SetTimer(Some(hwnd), RELOAD, 150, None);
            zero
        }
        WM_CLIPBOARDUPDATE => {
            with(|a| a.later.push(Later::Clip));
            zero
        }
        #[cfg(feature = "prueba")]
        WM_KEYS => {
            KEYS.store(wp.0, std::sync::atomic::Ordering::Relaxed);
            zero
        }
        #[cfg(feature = "prueba")]
        WM_PRETEND => {
            pretend(hwnd);
            zero
        }
        WM_DEVICECHANGE => {
            with(|a| {
                a.drives = shell::drives();
                a.soil(a.side_area());
                if a.tab().loc == Loc::Pc {
                    a.load(true);
                }
            });
            None
        }
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR => shell::menu_message(msg, wp, lp),
        WM_SETTINGCHANGE => {
            with(|a| {
                a.calm = calm();
                a.frame_color();
                a.moving = true;
            });
            None
        }
        WM_SIZE => {
            // Al estirar la ventana manda Windows y nuestro bucle no corre
            with(|a| {
                a.resized();
                if !IsIconic(hwnd).as_bool() {
                    a.step(0.0);
                    a.paint();
                }
            });
            zero
        }
        WM_DPICHANGED => {
            let r = *(lp.0 as *const RECT);
            with(|a| a.scale((wp.0 & 0xffff) as u32));
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            zero
        }
        WM_GETMINMAXINFO => {
            let k = GetDpiForWindow(hwnd) as f32 / 96.0;
            let info = &mut *(lp.0 as *mut MINMAXINFO);
            info.ptMinTrackSize = POINT { x: (520.0 * k) as i32, y: (360.0 * k) as i32 };
            zero
        }
        WM_ERASEBKGND => Some(LRESULT(1)),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            with(|a| if a.surface.is_none() { a.paint() } else { a.show(dc, ps.rcPaint) });
            let _ = EndPaint(hwnd, &ps);
            zero
        }
        WM_CLOSE => {
            // Cerrar ahora dejaría la copia a medias
            let busy = with(|a| {
                a.closing = a.busy > 0;
                if a.closing {
                    a.tell("Se cerrará cuando termine con los archivos", false, false);
                }
                a.closing
            });
            if busy == Some(true) {
                return zero;
            }
            let mut place = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            if GetWindowPlacement(hwnd, &mut place).is_ok() {
                let r = place.rcNormalPosition;
                with(|a| {
                    a.prefs.window = Some([r.left, r.top, r.right - r.left, r.bottom - r.top]);
                    a.prefs.save();
                });
            }
            None
        }
        WM_DESTROY => {
            let _ = RevokeDragDrop(hwnd);
            PostQuitMessage(0);
            zero
        }
        _ => None,
    }
}

/// `arrastra.txt`: teclas, puntos `x,y;x,y`, milisegundos en cada uno y, debajo, las rutas.
#[cfg(feature = "prueba")]
fn pretend(hwnd: HWND) {
    use windows::Win32::System::SystemServices::{MK_CONTROL, MK_LBUTTON, MK_SHIFT};
    let Some(text) = std::env::current_exe().ok().and_then(|p| std::fs::read_to_string(p.with_file_name("arrastra.txt")).ok()) else { return };
    let mut lines = text.lines();
    let keys = match lines.next() {
        Some("ctrl") => MK_LBUTTON | MK_CONTROL,
        Some("shift") => MK_LBUTTON | MK_SHIFT,
        _ => MK_LBUTTON,
    };
    let stops: Vec<(i32, i32)> = lines.next().unwrap_or("").split(';').filter_map(|p| p.split_once(',')).filter_map(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?))).collect();
    let wait = lines.next().and_then(|n| n.parse().ok()).unwrap_or(50);
    let paths: Vec<PathBuf> = lines.filter(|l| !l.is_empty()).map(PathBuf::from).collect();
    log(&format!("arrastre de prueba: {:?}", drag::pretend(hwnd, &paths, &stops, keys, wait)));
}

fn frame_height(hwnd: HWND) -> i32 {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

/// Si Windows tiene quitadas las animaciones.
fn calm() -> bool {
    let mut on = BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    !on.as_bool()
}

/// Nuestro dibujo de carpeta como icono de la ventana.
fn window_icon(icons: &Icons, side: i32) -> Option<HICON> {
    let image = icons.folder(0x1597e5, None, 0.0, side as f32)?;
    let (w, h) = (side as usize, image.size().1 as usize);
    let mut square = vec![0u8; (side * side * 4) as usize];
    let top = (side as usize).saturating_sub(h) / 2;
    for (y, line) in image.data().chunks_exact(w * 4).enumerate().take(side as usize - top) {
        // Los iconos llevan el color sin multiplicar por su opacidad
        for (to, from) in square[(y + top) * w * 4..].chunks_exact_mut(4).zip(line.chunks_exact(4)) {
            let a = from[3] as u32;
            for c in 0..3 {
                to[c] = (from[c] as u32 * 255).checked_div(a).unwrap_or(0).min(255) as u8;
            }
            to[3] = from[3];
        }
    }
    unsafe {
        let color = CreateBitmap(side, side, 1, 32, Some(square.as_ptr() as *const _));
        let mask = CreateBitmap(side, side, 1, 1, Some(vec![0u8; ((side + 15) / 16 * 2 * side) as usize].as_ptr() as *const _));
        let icon = CreateIconIndirect(&ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: color, ..Default::default() }).ok();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

/// Con `photo` no enseña la ventana: a los dos segundos guarda ahí su dibujo y termina.
pub fn run(open: Option<PathBuf>, photo: Option<PathBuf>, find: Option<String>) -> Result<()> {
    const CLASS: PCWSTR = w!("BetterTaskArchivos");
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&class);
        let prefs = Prefs::load();
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0), CLASS, w!("BetterTask"), WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, CW_USEDEFAULT, 1000, 680, None, None, Some(instance), None,
        )?;
        let s = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        // Donde estaba, si ese monitor sigue ahí; si no, a la vista en el principal
        let saved = prefs.window.map(|[x, y, w, h]| (RECT { left: x, top: y, right: x + w, bottom: y + h }, w, h));
        match saved.filter(|r| !MonitorFromRect(&r.0, MONITOR_DEFAULTTONULL).is_invalid()) {
            Some((r, w, h)) => SetWindowPos(hwnd, None, r.left, r.top, w, h, SWP_NOZORDER | SWP_NOACTIVATE)?,
            None => SetWindowPos(hwnd, None, 0, 0, (1100.0 * s) as i32, (710.0 * s) as i32, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE)?,
        }
        let painter = Painter::new()?;
        painter.keep_text(500);
        let places = shell::places();
        let pins = prefs.pins.clone().unwrap_or_else(|| places.iter().map(|p| p.path.clone()).collect());
        let s = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        #[cfg(feature = "prueba")]
        let s = std::env::var("BETTERTASK_ESCALA").ok().and_then(|t| t.parse().ok()).unwrap_or(s);
        let light = if prefs.light() { 1.0 } else { 0.0 };
        let shape = prefs.shape("");
        let mut app = App {
            hwnd, s, size: (1, 1), maximized: false, fonts: fonts(&painter, s)?, painter, icons: Icons::default(), palette: Palette::at(light), prefs,
            surface: None, reader: Reader::new(hwnd), watch: None, later: vec![Later::Clip], places, drives: shell::drives(), pins,
            tabs: vec![Tab::new(open.map_or(Loc::Home, Loc::Folder), 1.0)], cur: 0, rows: Vec::new(), shape, groups: Vec::new(), folded: HashSet::new(),
            grid: Grid::new(shape.view, Vec::new(), 0.0, 0.0, 1.0, s), counts: Vec::new(), trouble: None, loading: true, keep: false, held: false,
            hidden: false, expect: None, scroll_back: 0.0, pivot: 0, cursor: 0, sum: Sum::default(), info: Info::default(), preview: None,
            clip: Clip::default(), cut: HashSet::new(), undo: Vec::new(), busy: 0, closing: false, pasting: None, pictures: HashMap::new(), asked: Vec::new(),
            seek: None, focus: Field::None, find: Edit::default(), path: Edit::default(), name: Edit::default(), naming: None, blink: true,
            widths: RefCell::default(), hits: Vec::new(), hover: None, down: None, tip: None, grab: None, base: HashSet::new(), grip: (0.0, 0.0),
            mouse: (-1.0, -1.0), tracking: false, drop: None, dragging: None, ticked: Instant::now(), dirt: Vec::new(), slid: false, moving: true, calm: calm(), light,
            heat: HashMap::new(), scroll: 0.0, scroll_to: 0.0, side_scroll: 0.0, mark: 0.0, nav_from: HashMap::new(), moves: HashMap::new(), lasso: None,
            view_age: 0.0, find_width: 0.0, note: Note::default(), note_on: false, note_up: 0.0,
        };
        app.resized();
        app.frame_color();
        for (kind, side) in [(ICON_SMALL, 16.0), (ICON_BIG, 32.0)] {
            if let Some(icon) = window_icon(&app.icons, (side * s) as i32) {
                SendMessageW(hwnd, WM_SETICON, Some(WPARAM(kind as usize)), Some(LPARAM(icon.0 as isize)));
            }
        }
        app.arrive();
        if let Some(text) = find {
            app.find = Edit::with(&text, 0);
            let end = app.find.len();
            app.find.put(end, false);
            app.set_focus(Field::Find);
            app.typed();
        }
        app.mark = app.mark_goal();
        APP.set(Some(app));
        // El marco nuevo, sin barra de título, se aplica al recalcularlo
        SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)?;
        with(|a| {
            a.resized();
            a.frame(0.0);
        });
        if let Some(to) = photo {
            let start = Instant::now();
            let mut times = Vec::new();
            while start.elapsed() < Duration::from_secs(2) {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
                let t = Instant::now();
                if with(|a| a.frame(0.006)).unwrap_or(false) {
                    times.push(t.elapsed().as_micros());
                }
                std::thread::sleep(Duration::from_millis(6));
            }
            times.sort();
            with(|a| a.save_photo(&to, &times));
            let _ = DestroyWindow(hwnd);
        } else {
            if let Err(e) = RegisterDragDrop(hwnd, &drag::target(hwnd)) {
                log(&format!("soltar aquí: {e}"));
            }
            if let Err(e) = AddClipboardFormatListener(hwnd) {
                log(&format!("portapapeles: {e}"));
            }
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            super::SHOWN.store(true, std::sync::atomic::Ordering::Relaxed);
            run_loop();
        }
        APP.set(None);
    }
    Ok(())
}

unsafe fn run_loop() {
    let mut last: Option<Instant> = None;
    let mut msg = MSG::default();
    loop {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            if msg.message == WM_QUIT {
                return;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let now = Instant::now();
        // Tras un rato quieta, el primer paso es corto: si no, daría un salto
        let dt = last.map_or(0.008, |l| now.duration_since(l).as_secs_f32().min(0.05));
        if with(|a| a.frame(dt)).unwrap_or(false) {
            last = Some(now);
            // Al ritmo de la pantalla, sin pasar de unos 180 fotogramas por segundo
            let shown = DwmFlush().is_ok();
            let spent = now.elapsed();
            if !shown || spent < Duration::from_micros(5400) {
                std::thread::sleep(Duration::from_micros(5400).saturating_sub(spent));
            }
        } else {
            last = None;
            let _ = WaitMessage();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_arrive_and_stop() {
        let mut v = 0.0;
        let steps = (0..1000).take_while(|_| approach(&mut v, 10.0, 0.005, 0.06, 0.3)).count();
        assert!(v == 10.0 && steps < 100, "{v} {steps}");
    }

    #[test]
    fn dirty_zones_join_when_they_touch_or_are_many() {
        let mut d = Vec::new();
        let sq = |x: f32, y: f32| rect(x, y, x + 10.0, y + 10.0);
        add_dirt(&mut d, sq(0.0, 0.0));
        add_dirt(&mut d, sq(100.0, 0.0));
        add_dirt(&mut d, rect(5.0, 5.0, 5.0, 50.0));
        assert_eq!(d.len(), 2);
        // Una que toca a las dos las deja en una
        add_dirt(&mut d, rect(5.0, 0.0, 105.0, 4.0));
        assert!(d.len() == 1 && (d[0].left, d[0].right, d[0].bottom) == (0.0, 110.0, 10.0));
        (0..20).for_each(|i| add_dirt(&mut d, sq(0.0, 30.0 * i as f32)));
        assert!(d.len() <= MOST_DIRT && d.iter().map(|r| r.bottom).fold(0.0, f32::max) == 580.0);
    }

    #[test]
    fn going_up_ends_at_home() {
        let climb = |p: &str| {
            let mut at = Loc::Folder(p.into());
            let mut out = Vec::new();
            while let Some(up) = at.up() {
                out.push(up.key());
                at = up;
            }
            out
        };
        assert_eq!(climb(r"C:\Uno\dos"), [r"c:\uno", r"c:\", "equipo", "inicio"]);
        assert_eq!(climb(r"\\PC\fotos\a")[..].last().unwrap(), "inicio");
        assert!(climb(r"\\PC\fotos\a").contains(&r"\\pc".to_string()));
    }
}
