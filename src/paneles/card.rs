//! La tarjeta que sale encima de la barra: vistas previas de ventanas, historial de
//! rendimiento, aplicaciones en segundo plano, reproductor o calendario. Es una sola ventana que se desliza de un icono a otro.
//!
//! Las miniaturas las compone Windows (DWM) sobre la tarjeta: no se captura nada.
//! Al cerrarse se liberan junto con el búfer de dibujo.

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT};
use crate::comun::paint::Bitmap;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::barra::anim::{approach, Tween};
use crate::barra::gfx::{Icon, Surface};
use crate::inicio::power::{self, Power};
use crate::comun::settings::Palette;
use crate::barra::winlist;

pub const CARD_CLASS: PCWSTR = w!("BetterTaskCard");

pub const PAD: f32 = 10.0;
pub const HEADER: f32 = 28.0;
/// Franja sobre cada miniatura, para su botón de cerrar. En la primera fila es la línea del nombre.
pub const STRIP: f32 = 24.0;
const CELL_PAD: f32 = 6.0;
const THUMB: (f32, f32) = (208.0, 117.0);
const MIN_CELL: f32 = 110.0;
const ROWS: usize = 2;
/// Lado del botón de cerrar de cada miniatura, en puntos.
pub const CLOSE_SIDE: f32 = 20.0;
/// Tamaño, en puntos, de la tarjeta de rendimiento.
pub const PERF_SIZE: (f32, f32) = (300.0, 256.0);

/// Cuadrícula de iconos en segundo plano.
pub const TRAY_CELL: f32 = 36.0;
const TRAY_COLUMNS: usize = 6;
/// El tamaño al que las aplicaciones entregan sus iconos: así no se amplían.
pub const TRAY_ICON: f32 = 16.0;

const SLIDE: f32 = 0.220;
const FADE: f32 = 0.140;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Windows(u32),
    Perf,
    Tray,
    Media,
    Calendar,
    Power,
    /// Ajustes rápidos y notificaciones.
    Quick,
}

/// Opciones de encendido: ancho de la tarjeta y alto de cada una, en puntos.
const POWER_WIDTH: f32 = 184.0;
const POWER_ROW: f32 = 36.0;
const POWER_PAD: f32 = 8.0;

/// Zonas sensibles de la tarjeta del reproductor, en este orden.
pub const PREVIOUS: usize = 0;
pub const TOGGLE: usize = 1;
pub const NEXT: usize = 2;
pub const MUTE: usize = 3;
pub const VOLUME: usize = 4;
pub const COVER: usize = 5;
pub const SEEK: usize = 6;
/// Icono de la aplicación que suena.
pub const APP: usize = 7;
/// Tamaño de la tarjeta y zonas anteriores, en puntos: x, y, ancho y alto.
const MEDIA_SIZE: (f32, f32) = (300.0, 146.0);
const MEDIA_AREAS: [[f32; 4]; 8] = [
    [90.0, 50.0, 30.0, 30.0],
    [124.0, 50.0, 30.0, 30.0],
    [158.0, 50.0, 30.0, 30.0],
    [10.0, 112.0, 26.0, 26.0],
    [36.0, 112.0, 218.0, 26.0],
    [14.0, 14.0, 272.0, 36.0],
    [44.0, 86.0, 210.0, 26.0],
    [62.0, 62.0, 24.0, 24.0],
];
/// Extremos de la línea de tiempo dentro de su zona.
pub const SEEK_BAR: (f32, f32) = (52.0, 246.0);
/// Lado del icono de la aplicación sobre la carátula.
pub const APP_SIZE: f32 = 20.0;
pub const COVER_SIZE: f32 = 66.0;
/// Extremos del control de volumen dentro de su zona.
pub const VOLUME_BAR: (f32, f32) = (44.0, 246.0);

/// Miniatura registrada en DWM; se libera sola.
struct Thumb(isize);

impl Thumb {
    fn new(card: HWND, source: HWND) -> Option<(Self, (f32, f32))> {
        unsafe {
            let thumb = Self(DwmRegisterThumbnail(card, source).ok()?);
            let size = DwmQueryThumbnailSourceSize(thumb.0).ok()?;
            // De algunas ventanas minimizadas solo queda la barra de título
            (size.cx >= 100 && size.cy >= 60).then_some((thumb, (size.cx as f32, size.cy as f32)))
        }
    }

    fn show(&self, area: RECT) {
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
            rcDestination: area,
            opacity: 255,
            fVisible: true.into(),
            ..Default::default()
        };
        unsafe {
            let _ = DwmUpdateThumbnailProperties(self.0, &props);
        }
    }
}

impl Drop for Thumb {
    fn drop(&mut self) {
        unsafe {
            let _ = DwmUnregisterThumbnail(self.0);
        }
    }
}

pub struct Cell {
    pub hwnd: HWND,
    pub title: HSTRING,
    /// Zona sensible: x, y, ancho y alto.
    pub area: [f32; 4],
    /// Sin miniatura: se pinta el icono en su lugar.
    pub blank: bool,
    /// Icono de la bandeja: su número y su dibujo.
    pub tray: u32,
    pub image: Option<Bitmap>,
    /// Dónde se está pintando, camino de su zona.
    pub at: [f32; 2],
    _thumb: Option<Thumb>,
}

pub struct Card {
    pub hwnd: HWND,
    pub kind: Option<Kind>,
    /// Barra sobre la que está.
    pub bar: HWND,
    pub scale: f32,
    pub name: HSTRING,
    pub icon: Option<Icon>,
    pub cells: Vec<Cell>,
    pub hover: Option<usize>,
    /// El ratón está sobre el botón de cerrar de la miniatura señalada.
    pub over_close: bool,
    /// Punto de la línea de tiempo al que se está arrastrando, de 0 a 1.
    pub seek: Option<f32>,
    /// Icono de la bandeja que se está arrastrando.
    pub dragged: Option<u32>,
    /// Opción de encendido que espera la segunda pulsación.
    pub armed: Option<Power>,
    /// Tiene que recibir el teclado en cuanto se vea, para cerrarse con Esc o al pulsar fuera.
    pub take_focus: bool,
    /// El ratón está encima.
    pub inside: bool,
    /// Hay que volver a pintar el contenido.
    pub dirty: bool,
    pub surface: Option<Surface>,
    /// No caben todas las ventanas.
    pub crowded: bool,
    /// Hay que volver a copiarlo a la ventana.
    stale: bool,
    shown: bool,
    from: [f32; 4],
    to: [f32; 4],
    slide: Tween,
    alpha: Tween,
}

impl Card {
    pub fn new() -> Result<Self> {
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                CARD_CLASS, w!("Vista previa"), WS_POPUP, 0, 0, 0, 0, None, None, None, None,
            )?
        };
        unsafe {
            let round = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as *const _, 4);
            let on = 1i32;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_EXCLUDED_FROM_PEEK, &on as *const _ as *const _, 4);
        }
        Ok(Self {
            hwnd,
            kind: None,
            bar: HWND::default(),
            scale: 1.0,
            name: HSTRING::new(),
            icon: None,
            cells: Vec::new(),
            hover: None,
            over_close: false,
            seek: None,
            dragged: None,
            armed: None,
            take_focus: false,
            inside: false,
            dirty: false,
            surface: None,
            crowded: false,
            stale: false,
            shown: false,
            from: [0.0; 4],
            to: [0.0; 4],
            slide: Tween::at(1.0),
            alpha: Tween::at(0.0),
        })
    }

    /// Abierta y sin estar cerrándose.
    pub fn is_open(&self) -> bool {
        self.kind.is_some() && self.alpha.to() > 0.0
    }

    pub fn shows(&self, kind: Kind) -> bool {
        self.is_open() && self.kind == Some(kind)
    }

    /// De las que esperan un poco antes de cerrarse al apartar el ratón.
    pub fn lingers(&self) -> bool {
        self.shows(Kind::Tray) || self.shows(Kind::Media)
    }

    /// De las que reciben el teclado: se cierran con Esc o al pulsar fuera.
    pub fn takes_keys(&self) -> bool {
        self.is_open() && matches!(self.kind, Some(Kind::Tray | Kind::Calendar | Kind::Power | Kind::Quick))
    }

    pub fn shows_windows(&self) -> bool {
        self.is_open() && matches!(self.kind, Some(Kind::Windows(_)))
    }

    /// Tamaño final, sin contar la animación.
    pub fn size(&self) -> (f32, f32) {
        (self.to[2], self.to[3])
    }

    /// Prepara las miniaturas de una aplicación. Devuelve el tamaño que necesita.
    pub fn set_windows(&mut self, id: u32, name: &str, mut windows: Vec<HWND>, max_width: f32) -> (f32, f32) {
        // Orden fijo: el orden Z cambia al activar una y las miniaturas bailarían
        windows.sort_by_key(|h| h.0 as isize);
        self.cells.clear();
        self.hover = None;
        self.kind = Some(Kind::Windows(id));
        let s = self.scale;
        let mut found: Vec<(HWND, Option<Thumb>, (f32, f32))> = Vec::new();
        for hwnd in &windows {
            let (thumb, size) = match Thumb::new(self.hwnd, *hwnd) {
                Some((thumb, size)) => (Some(thumb), fit(size, s)),
                None => (None, (160.0 * s, 90.0 * s)),
            };
            found.push((*hwnd, thumb, size));
        }
        let widths: Vec<f32> = found.iter().map(|f| f.2 .0).collect();
        // Tan altas como la más alta: las apaisadas no dejan hueco sobre las demás
        let tall = found.iter().map(|f| f.2 .1).fold(0.0, f32::max);
        let (areas, size) = layout(&widths, tall, max_width, s);
        let hidden = windows.len() - areas.len();
        self.crowded = hidden > 0;
        self.name = if hidden > 0 { format!("{name}  (+{hidden} más)") } else { name.to_string() }.into();
        for ((hwnd, thumb, (w, h)), area) in found.into_iter().zip(areas) {
            if let Some(thumb) = &thumb {
                let left = (area[0] + (area[2] - w) / 2.0).round();
                let top = (area[1] + (STRIP + 2.0) * s + (tall - h) / 2.0).round();
                thumb.show(RECT {
                    left: left as i32,
                    top: top as i32,
                    right: (left + w).round() as i32,
                    bottom: (top + h).round() as i32,
                });
            }
            self.cells.push(Cell {
                hwnd,
                title: winlist::title(hwnd).into(),
                area,
                blank: thumb.is_none(),
                tray: 0,
                image: None,
                at: [area[0], area[1]],
                _thumb: thumb,
            });
        }
        size
    }

    pub fn set_perf(&mut self) -> (f32, f32) {
        self.cells.clear();
        self.hover = None;
        self.icon = None;
        self.name = "Rendimiento".into();
        self.kind = Some(Kind::Perf);
        (PERF_SIZE.0 * self.scale, PERF_SIZE.1 * self.scale)
    }

    /// Cuadrícula de aplicaciones en segundo plano.
    pub fn set_tray(&mut self, icons: Vec<(u32, String, Option<Bitmap>)>) -> (f32, f32) {
        // Al actualizarse no se pierde el icono señalado
        let kept = self.hover.and_then(|i| self.cells.get(i)).map(|c| c.tray).filter(|id| *id != 0);
        let s = self.scale;
        self.kind = Some(Kind::Tray);
        self.icon = None;
        self.name = if icons.is_empty() { "No hay ninguna abierta" } else { "En segundo plano" }.into();
        let rows = icons.len().div_ceil(TRAY_COLUMNS);
        let before: Vec<(u32, [f32; 2])> = self.cells.iter().map(|c| (c.tray, c.at)).collect();
        self.cells = icons
            .into_iter()
            .enumerate()
            .map(|(i, (id, tip, image))| {
                let area = tray_area(i, s);
                Cell {
                    hwnd: HWND::default(),
                    title: tip.into(),
                    area,
                    blank: false,
                    tray: id,
                    image,
                    at: before.iter().find(|b| b.0 == id).map_or([area[0], area[1]], |b| b.1),
                    _thumb: None,
                }
            })
            .collect();
        self.hover = kept.and_then(|id| self.cells.iter().position(|c| c.tray == id));
        let width = PAD * 2.0 + TRAY_CELL * TRAY_COLUMNS as f32;
        (width * s, (PAD * 2.0 + HEADER + TRAY_CELL * rows as f32) * s)
    }

    /// Lleva el icono arrastrado al punto indicado y aparta a los demás.
    pub fn drag_to(&mut self, id: u32, x: f32, y: f32) {
        let s = self.scale;
        let Some(from) = self.cells.iter().position(|c| c.tray == id) else { return };
        let (cell, last) = (TRAY_CELL * s, self.cells.len() - 1);
        let column = ((x - PAD * s) / cell).round().clamp(0.0, TRAY_COLUMNS as f32 - 1.0) as usize;
        let row = ((y - (PAD + HEADER) * s) / cell).round().max(0.0) as usize;
        let to = (row * TRAY_COLUMNS + column).min(last);
        self.cells[from].at = [
            x.clamp(0.0, (self.to[2] - cell).max(0.0)),
            y.clamp(0.0, (self.to[3] - cell).max(0.0)),
        ];
        let moved = self.cells.remove(from);
        self.cells.insert(to, moved);
        for (i, cell) in self.cells.iter_mut().enumerate() {
            cell.area = tray_area(i, s);
        }
        self.dragged = Some(id);
        self.hover = Some(to);
        self.dirty = true;
    }

    pub fn set_media(&mut self) -> (f32, f32) {
        self.set_fixed(Kind::Media, &MEDIA_AREAS, MEDIA_SIZE)
    }

    pub fn set_power(&mut self) -> (f32, f32) {
        self.armed = None;
        let row = |i: usize| [POWER_PAD, POWER_PAD + POWER_ROW * i as f32, POWER_WIDTH - POWER_PAD * 2.0, POWER_ROW];
        let areas: [[f32; 4]; power::ALL.len()] = std::array::from_fn(row);
        self.set_fixed(Kind::Power, &areas, (POWER_WIDTH, POWER_PAD * 2.0 + POWER_ROW * areas.len() as f32))
    }

    /// Señala otra zona. Al dejar una opción de encendido, su segunda pulsación se olvida.
    pub fn point(&mut self, to: Option<usize>) {
        if self.hover != to {
            self.hover = to;
            self.armed = None;
            self.dirty = true;
        }
    }

    /// Una tarjeta con zonas fijas, en puntos, como la del reproductor.
    pub fn set_fixed(&mut self, kind: Kind, areas: &[[f32; 4]], size: (f32, f32)) -> (f32, f32) {
        let s = self.scale;
        self.icon = None;
        self.name = HSTRING::new();
        if self.kind != Some(kind) {
            self.hover = None;
        }
        self.kind = Some(kind);
        self.cells = areas
            .iter()
            .map(|a| {
                let area = a.map(|v| v * s);
                Cell {
                    hwnd: HWND::default(), title: HSTRING::new(), area, blank: false, tray: 0,
                    image: None, at: [area[0], area[1]], _thumb: None,
                }
            })
            .collect();
        (size.0 * s, size.1 * s)
    }

    /// Volumen que corresponde a una posición del ratón.
    pub fn volume_at(&self, x: i32) -> f32 {
        self.along(VOLUME_BAR, x)
    }

    /// Parte de la canción que corresponde a una posición del ratón.
    pub fn seek_at(&self, x: i32) -> f32 {
        self.along(SEEK_BAR, x)
    }

    fn along(&self, (from, to): (f32, f32), x: i32) -> f32 {
        let (from, to) = (from * self.scale, to * self.scale);
        ((x as f32 - from) / (to - from)).clamp(0.0, 1.0)
    }

    /// Lleva la tarjeta junto a `near`, la isla, centrada en `center`. Sale hacia arriba, o
    /// hacia abajo si ahí hay más sitio o la isla está en lo alto, sin salirse del monitor.
    pub fn place(&mut self, size: (f32, f32), center: f32, near: &RECT, below: bool, monitor: &RECT) -> Result<()> {
        let gap = 10.0 * self.scale;
        let (x, y, down) = locate(size, center, near, below, monitor, self.scale);
        let target = [x, y, size.0.round(), size.1.round()];
        // De una pantalla a otra no cruza el escritorio: sale de nuevo en su sitio
        let (x0, y0) = (self.to[0] + self.to[2] / 2.0, self.to[1] + self.to[3] / 2.0);
        let same = (monitor.left as f32..monitor.right as f32).contains(&x0) && (monitor.top as f32..monitor.bottom as f32).contains(&y0);
        if self.shown && same {
            self.from = self.rect();
        } else {
            self.from = [x, if down { y - gap } else { y + gap }, target[2], target[3]];
            self.alpha = Tween::at(0.0);
        }
        self.to = target;
        self.slide = Tween::at(0.0);
        self.slide.go(1.0, SLIDE);
        self.alpha.go(1.0, FADE);
        let need = (self.from[2].max(target[2]).ceil() as i32, self.from[3].max(target[3]).ceil() as i32);
        if self.surface.as_ref().is_none_or(|s| s.size.0 < need.0 || s.size.1 < need.1) {
            self.surface = Some(Surface::new(need.0, need.1)?);
        }
        self.dirty = true;
        Ok(())
    }

    pub fn close(&mut self) {
        self.take_focus = false;
        self.seek = None;
        self.dragged = None;
        self.armed = None;
        self.alpha.go(0.0, FADE);
        self.inside = false;
    }

    /// Cierra sin animación y suelta miniaturas y memoria.
    pub fn drop_now(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.cells.clear();
        self.surface = None;
        self.icon = None;
        self.kind = None;
        self.hover = None;
        self.over_close = false;
        self.inside = false;
        self.seek = None;
        self.dragged = None;
        self.shown = false;
        self.dirty = false;
        self.alpha = Tween::at(0.0);
    }

    fn rect(&self) -> [f32; 4] {
        let t = self.slide.value();
        std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * t)
    }

    fn moving(&self) -> bool {
        self.kind.is_some() && !(self.slide.done() && self.alpha.done())
    }

    /// Avanza la animación. Devuelve si queda movimiento.
    pub fn step(&mut self, dt: f32, animate: bool) -> bool {
        let mut sorting = false;
        for cell in &mut self.cells {
            if self.dragged.is_some() && self.dragged == Some(cell.tray) {
                continue;
            }
            for i in 0..2 {
                if animate {
                    sorting |= approach(&mut cell.at[i], cell.area[i], dt, 0.060, 0.3);
                } else if cell.at[i] != cell.area[i] {
                    cell.at[i] = cell.area[i];
                    self.dirty = true;
                }
            }
        }
        self.dirty |= sorting;
        if !self.moving() {
            return sorting;
        }
        if animate {
            self.slide.step(dt);
            self.alpha.step(dt);
        } else {
            self.slide.snap();
            self.alpha.snap();
        }
        if self.alpha.done() && self.alpha.to() == 0.0 {
            self.drop_now();
            return false;
        }
        let r = self.rect().map(|v| v.round() as i32);
        let alpha = (self.alpha.value() * 255.0).round() as u8;
        unsafe {
            let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA);
            let show = if self.shown { SET_WINDOW_POS_FLAGS(0) } else { SWP_SHOWWINDOW };
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), r[0], r[1], r[2], r[3], SWP_NOACTIVATE | show);
        }
        if !self.shown || r[2] != self.to[2] as i32 || r[3] != self.to[3] as i32 || self.slide.done() {
            self.stale = true;
        }
        self.shown = true;
        self.moving() || sorting
    }

    pub fn repaint(&mut self) {
        self.stale = true;
    }

    /// Copia el contenido a la ventana si hace falta.
    pub fn present(&mut self, painted: bool) {
        if (painted || self.stale) && self.shown {
            if let Some(surface) = &self.surface {
                surface.copy_to(self.hwnd);
            }
            self.stale = false;
            if std::mem::take(&mut self.take_focus) {
                unsafe {
                    let _ = SetForegroundWindow(self.hwnd);
                }
            }
        }
    }


    /// Hasta dónde puede llegar el nombre sin meterse bajo el botón de cerrar que se ve.
    pub fn name_end(&self, end: f32) -> f32 {
        let close = self.hover.filter(|i| self.cells.get(*i).is_some_and(|c| c.area[1] < (PAD + STRIP) * self.scale));
        close.and_then(|i| self.close_area(i)).map_or(end, |c| end.min(c[0] - 4.0 * self.scale))
    }

    /// Botón de cerrar de una miniatura: arriba, en su franja. Encima de la
    /// miniatura no se vería, porque Windows la compone sobre la tarjeta.
    pub fn close_area(&self, i: usize) -> Option<[f32; 4]> {
        let cell = self.cells.get(i).filter(|_| matches!(self.kind, Some(Kind::Windows(_))))?;
        let ([x, y, w, _], s) = (cell.area, self.scale);
        let side = CLOSE_SIDE * s;
        let top = y + (STRIP * s - side) / 2.0;
        Some([(x + w - side - 4.0 * s).round(), top.round(), side, side])
    }

    /// Miniatura cuyo botón de cerrar está bajo el ratón.
    pub fn close_hit(&self, at: POINT) -> Option<usize> {
        let i = self.hit(at)?;
        let [l, t, w, h] = self.close_area(i)?;
        let (x, y) = (at.x as f32, at.y as f32);
        (x >= l && x < l + w && y >= t && y < t + h).then_some(i)
    }

    /// Señala o deja el botón de cerrar.
    pub fn point_close(&mut self, on: bool) {
        if self.over_close != on {
            self.over_close = on;
            self.dirty = true;
        }
    }

    pub fn hit(&self, at: POINT) -> Option<usize> {
        let (x, y) = (at.x as f32, at.y as f32);
        // El icono de la aplicación va encima de la carátula
        self.cells.iter().rposition(|c| {
            let [l, t, w, h] = c.area;
            x >= l && x < l + w && y >= t && y < t + h
        })
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        self.cells.clear();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// Sitio de una ventana junto a la isla `near`: dónde, y si sale hacia abajo.
pub fn locate(size: (f32, f32), center: f32, near: &RECT, below: bool, monitor: &RECT, s: f32) -> (f32, f32, bool) {
    let (margin, gap) = (8.0 * s, 10.0 * s);
    let (left, right) = (monitor.left as f32 + margin, monitor.right as f32 - margin);
    let x = (center - size.0 / 2.0).min(right - size.0).max(left).round();
    let (top, bottom) = (monitor.top as f32 + margin, monitor.bottom as f32 - margin);
    let (over, under) = (near.top as f32 - gap - size.1, near.bottom as f32 + gap);
    let (fits_over, fits_under) = (over >= top, under + size.1 <= bottom);
    let down = if fits_over && fits_under { below } else { fits_under || (!fits_over && bottom - under > over + size.1 - top) };
    (x, if down { under } else { over }.min(bottom - size.1).max(top).round(), down)
}

/// Borde de la ventana, que pinta Windows, del color de la línea del tema.
pub fn style_border(hwnd: HWND, palette: &Palette) {
    let (c, b) = (palette.line, palette.back);
    let mix = |v: f32, b: f32| ((v * c.a + b * (1.0 - c.a)) * 255.0).round() as u32;
    let color = COLORREF(mix(c.r, b.r) | mix(c.g, b.g) << 8 | mix(c.b, b.b) << 16);
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &color as *const _ as *const _, 4);
    }
}

/// Casilla de la cuadrícula de iconos en segundo plano.
fn tray_area(i: usize, s: f32) -> [f32; 4] {
    [
        (PAD + TRAY_CELL * (i % TRAY_COLUMNS) as f32) * s,
        (PAD + HEADER + TRAY_CELL * (i / TRAY_COLUMNS) as f32) * s,
        TRAY_CELL * s,
        TRAY_CELL * s,
    ]
}

/// Reduce una ventana al hueco de la miniatura sin deformarla ni agrandarla.
fn fit((w, h): (f32, f32), s: f32) -> (f32, f32) {
    let k = (THUMB.0 * s / w).min(THUMB.1 * s / h).min(1.0);
    ((w * k).round().max(1.0), (h * k).round().max(1.0))
}

/// Reparte las miniaturas en un máximo de dos filas. Devuelve las que caben y el
/// tamaño total de la tarjeta.
/// `tall` es el alto de la miniatura más alta.
fn layout(widths: &[f32], tall: f32, max_width: f32, s: f32) -> (Vec<[f32; 4]>, (f32, f32)) {
    let pad = PAD * s;
    let height = (tall + (STRIP + 2.0 + CELL_PAD) * s).round();
    let (mut x, mut row, mut right) = (pad, 0, 0.0f32);
    let mut areas = Vec::new();
    for w in widths {
        let w = w.max(MIN_CELL * s) + CELL_PAD * 2.0 * s;
        if x > pad && x + w + pad > max_width {
            (x, row) = (pad, row + 1);
            if row == ROWS {
                break;
            }
        }
        areas.push([x, pad + row as f32 * height, w, height]);
        x += w;
        right = right.max(x);
    }
    let rows = row.min(ROWS - 1) + 1;
    (areas, (right + pad, pad * 2.0 + rows as f32 * height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_keep_their_shape() {
        assert_eq!(fit((1920.0, 1080.0), 1.0), (208.0, 117.0));
        assert_eq!(fit((1080.0, 1920.0), 1.0), (66.0, 117.0));
        assert_eq!(fit((100.0, 80.0), 1.0), (100.0, 80.0));
    }

    #[test]
    fn the_thumbnail_sits_right_under_the_name() {
        // La franja de la X es la línea del nombre, y una miniatura apaisada no deja hueco encima
        for tall in [117.0, 60.0] {
            let (areas, (_, h)) = layout(&[208.0, 208.0], tall, 1904.0, 1.0);
            assert_eq!((areas[0][1], areas[0][3]), (PAD, tall + STRIP + 2.0 + CELL_PAD));
            assert_eq!(h, PAD * 2.0 + areas[0][3]);
        }
    }

    #[test]
    fn the_card_never_gets_wider_than_the_monitor() {
        for count in 1..40 {
            for max in [1064.0, 1904.0] {
                let (areas, (w, h)) = layout(&vec![208.0; count], 117.0, max, 1.0);
                assert!(!areas.is_empty() && areas.len() <= count);
                assert!(w <= max && h <= 400.0, "{count}: {w}x{h}");
            }
        }
        assert_eq!(layout(&[208.0; 3], 117.0, 1904.0, 1.0).0.len(), 3);
        assert_eq!(layout(&[208.0; 20], 117.0, 1064.0, 1.0).0.len(), 8);
    }
}
