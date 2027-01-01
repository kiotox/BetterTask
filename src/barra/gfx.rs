//! Dibujo de la barra y de la tarjeta, por software.
//!
//! Una barra son muy pocos píxeles, así que la CPU los pinta en una fracción de
//! milisegundo y se evita cargar el controlador de la gráfica, que costaría
//! decenas de MB en un proceso que casi siempre está quieto.
//!
//! Las barras comparten un búfer; la tarjeta tiene el suyo solo mientras se ve.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY};
use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, ICONINFO, DrawIconEx, UpdateLayeredWindowIndirect, DI_NORMAL, HICON, ULW_ALPHA, UPDATELAYEREDWINDOWINFO,};

use crate::barra::anim::{Item, CLOCK, MEDIA, NET, PERF, POWER, QUICK, SOUND, START, TRAY};
use crate::paneles::calendar::Calendar;
use crate::paneles::card::{self, Card, Kind, HEADER, PAD, STRIP, TRAY_ICON};
use crate::barra::media::{clock, Song};
use crate::barra::net::{Link, Net};
use crate::comun::paint::{Bitmap, Brush, Color, Painter, Rect};
use crate::barra::perf::{NAMES, SAMPLES};
use crate::barra::places::Side;
use crate::inicio::power::{self, Power};
use crate::paneles::quick::Quick;
use crate::comun::settings::{rgba, Palette};

/// Alcance de la sombra de la barra flotante.
pub const SHADOW: f32 = 14.0;
const SHADOW_DROP: f32 = 3.0;
/// Casi invisible, pero basta para que la ventana reciba el ratón en esa zona.
/// Rojo del botón de cerrar señalado, el de Windows.
const CLOSE_RED: Color = Color { r: 0.769, g: 0.169, b: 0.110, a: 1.0 };
const TOUCH: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 / 255.0 };

/// Un icono en sus dos tamaños de uso, en reposo y crecido, para que siempre salga nítido.
#[derive(Clone)]
pub struct Icon {
    pub small: Bitmap,
    pub big: Bitmap,
}

pub struct Fonts {
    pub text: IDWriteTextFormat,
    pub glyph: IDWriteTextFormat,
    pub value: IDWriteTextFormat,
    pub label: IDWriteTextFormat,
    pub small_glyph: IDWriteTextFormat,
    pub tiny_glyph: IDWriteTextFormat,
    /// Título y artista en la barra.
    pub song: IDWriteTextFormat,
    pub artist: IDWriteTextFormat,
    pub heading: IDWriteTextFormat,
    pub title: IDWriteTextFormat,
    /// Hora en la barra y números del calendario de siete días.
    pub time: IDWriteTextFormat,
    pub day: IDWriteTextFormat,
}

/// Búfer de píxeles donde se pinta antes de pasar a una ventana.
pub struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    bits: *mut u8,
    pub size: (i32, i32),
}

impl Surface {
    pub fn new(width: i32, height: i32) -> Result<Self> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &header(width, height), DIB_RGB_COLORS, &mut bits, None, 0)
                .inspect_err(|_| {
                    let _ = DeleteDC(dc);
                })?;
            SelectObject(dc, bitmap.into());
            Ok(Self { dc, bitmap, bits: bits as *mut u8, size: (width, height) })
        }
    }

    /// Copia todo a una ventana opaca.
    pub fn copy_to(&self, hwnd: HWND) {
        unsafe {
            let window = GetDC(Some(hwnd));
            let _ = BitBlt(window, 0, 0, self.size.0, self.size.1, Some(self.dc), 0, 0, SRCCOPY);
            ReleaseDC(Some(hwnd), window);
        }
    }

    /// Pasa el dibujo a una ventana con transparencia y la coloca, todo a la vez.
    fn present(&self, hwnd: HWND, view: &View, dirty: Option<RECT>) -> Result<()> {
        let size = SIZE { cx: view.size.0, cy: view.size.1 };
        let (at, origin) = (view.at, view.from);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: view.alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        let info = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            pptDst: &at,
            psize: &size,
            hdcSrc: self.dc,
            pptSrc: &origin,
            crKey: COLORREF(0),
            pblend: &blend,
            dwFlags: ULW_ALPHA,
            prcDirty: dirty.as_ref().map_or(std::ptr::null(), |d| d as *const _),
            ..Default::default()
        };
        unsafe { UpdateLayeredWindowIndirect(hwnd, &info) }.ok()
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

/// Parte del dibujo que se ve y dónde va en el escritorio.
#[derive(Clone, Copy, PartialEq)]
pub struct View {
    pub at: POINT,
    pub size: (i32, i32),
    /// Primer píxel del dibujo que se ve: lo demás queda fuera del monitor.
    pub from: POINT,
    pub alpha: u8,
}

pub struct Gfx {
    target: Painter,
    /// Búfer de las barras. Solo existe mientras se pinta o algo se mueve.
    bar: RefCell<Option<Surface>>,
    /// Ventana cuyo dibujo entero está en el búfer.
    holder: Cell<HWND>,
}

/// Lo que suena, con su carátula lista para pintar.
pub struct Player {
    pub song: Song,
    pub small: Option<Bitmap>,
    pub big: Option<Bitmap>,
    /// Icono de la aplicación, en la barra y en la tarjeta, y de qué aplicación es.
    pub badge: Option<(Bitmap, Bitmap)>,
    pub source: String,
    pub name: String,
}

/// Lado de la carátula y ancho del botón de reproducir en la barra.
pub const ART: f32 = 26.0;
pub const PLAY: f32 = 28.0;
/// Lado del icono de la aplicación sobre la carátula de la barra.
pub const BADGE: f32 = 14.0;

pub struct Scene<'a> {
    pub items: &'a [Item],
    pub palette: &'a Palette,
    pub fonts: &'a Fonts,
    pub time: &'a HSTRING,
    pub date: &'a HSTRING,
    pub battery: &'a HSTRING,
    /// Notificaciones sin cerrar.
    pub notices: usize,
    /// Dibujo del icono de sonido, según el volumen.
    pub speaker: &'static str,
    /// Nada mientras la medición está en pausa.
    pub perf: Option<[u8; 3]>,
    pub player: Option<&'a Player>,
    /// El ratón está sobre el botón de reproducir.
    pub over_play: bool,
    pub corner: f32,
    pub net: &'a Net,
    pub speed: bool,
    pub scale: f32,
    pub floating: bool,
    /// Los iconos crecen al pasar el ratón en vez de iluminarse.
    pub zoom: bool,
    pub icon: f32,
    /// Izquierda, arriba, derecha y abajo de la barra dentro de su ventana.
    pub panel: [f32; 4],
    /// La barra va entera: una raya separa los botones de lo demás.
    pub whole: bool,
    /// Está arriba: los iconos crecen hacia abajo y sus marcas van en el borde de arriba.
    pub flipped: bool,
    /// Borde de la pantalla al que está pegada.
    pub stuck: Option<Side>,
}

/// Lo que queda a la vista de las islas escondidas en un borde.
pub struct Strip {
    pub side: Side,
    /// Intensidad de la línea.
    pub strength: f32,
    pub attention: bool,
    pub scale: f32,
}

fn header(w: i32, h: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // de arriba abajo
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> Rect {
    Rect { left, top, right, bottom }
}

fn fade(c: Color, a: f32) -> Color {
    Color { a: c.a * a, ..c }
}

impl Gfx {
    pub fn new() -> Result<Self> {
        Ok(Self { target: Painter::new()?, bar: RefCell::default(), holder: Cell::default() })
    }

    /// Nada se mueve: se suelta el búfer hasta la próxima vez.
    pub fn rest(&self) {
        self.bar.take();
        self.holder.take();
    }

    pub fn fonts(&self, scale: f32) -> Result<Fonts> {
        self.target.forget_text();
        let make = |family, size: f32, weight, align| self.format(family, size * scale, weight, align);
        // Los textos largos de la tarjeta terminan en puntos suspensivos
        let trimmed = |f| self.trimmed(f);
        let (text, small) = (w!("Segoe UI Variable Text"), w!("Segoe UI Variable Small"));
        let (normal, strong) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
        let (left, center, right) =
            (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_TRAILING);
        Ok(Fonts {
            text: make(text, 12.0, normal, right)?,
            glyph: make(w!("Segoe Fluent Icons"), 16.0, normal, center)?,
            value: make(text, 12.0, normal, center)?,
            label: make(small, 9.0, normal, center)?,
            small_glyph: make(w!("Segoe Fluent Icons"), 12.0, normal, center)?,
            tiny_glyph: make(w!("Segoe Fluent Icons"), 9.0, normal, center)?,
            song: trimmed(make(text, 11.5, normal, left)?)?,
            artist: trimmed(make(small, 10.0, normal, left)?)?,
            heading: trimmed(make(text, 12.5, strong, left)?)?,
            title: trimmed(make(text, 12.0, normal, left)?)?,
            time: make(text, 12.5, strong, right)?,
            day: make(text, 15.0, strong, center)?,
        })
    }

    /// Pinta con `paint` la zona `dirty` de un dibujo de `size`, sin enseñarlo todavía.
    fn fill(&self, hwnd: HWND, size: (i32, i32), dirty: RECT, paint: impl FnOnce(&Rect)) -> Result<()> {
        let mut kept = self.bar.borrow_mut();
        let have = kept.as_ref().map_or((0, 0), |b| b.size);
        if have.0 < size.0 || have.1 < size.1 {
            *kept = None;
            *kept = Some(Surface::new(size.0.max(have.0), size.1.max(have.1))?);
            self.holder.take();
        }
        let Some(bar) = &*kept else { return Ok(()) };
        if dirty.left <= 0 && dirty.right >= size.0 {
            self.holder.set(hwnd);
        } else if self.holder.get() != hwnd {
            self.holder.take();
        }
        unsafe {
            let _ = GdiFlush();
            self.target.begin(bar.bits, bar.size.0, bar.size.1, dirty);
            self.target.clear(Color::default());
            paint(&rect(dirty.left as f32, dirty.top as f32, dirty.right as f32, dirty.bottom as f32));
            self.target.end();
        }
        Ok(())
    }

    /// Si el dibujo entero de esa ventana sigue en el búfer.
    pub fn holds(&self, hwnd: HWND) -> bool {
        self.holder.get() == hwnd
    }

    /// Pinta una isla entre dos columnas.
    pub fn draw(&self, hwnd: HWND, size: (i32, i32), (left, right): (i32, i32), scene: &Scene) -> Result<()> {
        self.fill(hwnd, size, RECT { left, top: 0, right, bottom: size.1 }, |clip| self.paint(clip, scene))
    }

    /// Enseña lo pintado; con `columns`, solo han cambiado esas.
    pub fn show(&self, hwnd: HWND, view: &View, columns: Option<(i32, i32)>) -> Result<()> {
        let kept = self.bar.borrow();
        let Some(bar) = &*kept else { return Ok(()) };
        bar.present(hwnd, view, columns.map(|(left, right)| RECT { left, top: 0, right, bottom: view.size.1 }))
    }

    /// Franja sensible al ratón en un borde de la pantalla, con su línea en el centro.
    pub fn draw_strip(&self, hwnd: HWND, view: &View, p: &Palette, strip: &Strip) -> Result<()> {
        let (w, h) = (view.size.0 as f32, view.size.1 as f32);
        let s = strip.scale;
        self.fill(hwnd, view.size, RECT { left: 0, top: 0, right: view.size.0, bottom: view.size.1 }, |_| {
            // Distancias al borde: [desde, hasta], y a lo largo de él
            let band = |along: [f32; 2], deep: [f32; 2]| match strip.side {
                Side::Bottom => rect(along[0], h - deep[1], along[1], h - deep[0]),
                Side::Top => rect(along[0], deep[0], along[1], deep[1]),
                Side::Left => rect(deep[0], along[0], deep[1], along[1]),
                Side::Right => rect(w - deep[1], along[0], w - deep[0], along[1]),
            };
            let long = if matches!(strip.side, Side::Top | Side::Bottom) { w } else { h };
            let brush = Brush::new(TOUCH);
            self.target.fill(&band([0.0, long], [0.0, (2.0 * s).round().max(1.0)]), &brush);
            if strip.strength > 0.0 {
                let color = if strip.attention { rgba(0xF08A24, 1.0) } else { fade(p.muted, 0.75) };
                brush.set(fade(color, strip.strength));
                let (middle, from) = ((long / 2.0).round(), (3.0 * s).round());
                let half = (60.0 * s).min(long / 2.0 - 4.0 * s);
                self.target.pill(&band([middle - half, middle + half], [from, from + 4.0 * s]), 2.0 * s, &brush);
            }
        })?;
        self.show(hwnd, view, None)
    }
    fn paint(&self, clip: &Rect, scene: &Scene) {
        let s = scene.scale;
        let p = scene.palette;
        let brush = Brush::new(p.line);
        let [left, top, right, bottom] = scene.panel;
        let height = bottom - top;

        if scene.floating {
            // Bajo un cristal la sombra no puede verse: la superficie sustituye lo que tape
            self.shadow([left, top, right, bottom], scene.corner, s, p.shadow);
            let edge = s.round().max(1.0);
            // Lanzar el ratón contra el borde de la pantalla también acierta en la barra
            brush.set(TOUCH);
            let far = SHADOW * s;
            match scene.stuck {
                Some(Side::Bottom) => self.target.fill(&rect(left, bottom, right, bottom + far), &brush),
                Some(Side::Top) => self.target.fill(&rect(left, top - far, right, top), &brush),
                Some(Side::Left) => self.target.fill(&rect(left - far, top, left, bottom), &brush),
                Some(Side::Right) => self.target.fill(&rect(right, top, right + far, bottom), &brush),
                None => {}
            }
            match &p.material {
                Some(m) => self.target.panel(&rect(left, top, right, bottom), scene.corner * s, &m.skin(edge, false)),
                None => {
                    brush.set(p.line);
                    self.pill(left, top, right, bottom, scene.corner * s, &brush);
                    brush.set(p.back);
                    self.pill(left + edge, top + edge, right - edge, bottom - edge, scene.corner * s - edge, &brush);
                }
            }
            let status = scene.items.iter().filter(|i| i.shown && !i.grows()).map(|i| i.x).fold(f32::MAX, f32::min);
            if scene.whole && status < right {
                brush.set(p.line);
                let (x, inset) = ((status - 7.0 * s).round(), height * 0.29);
                self.target.fill(&rect(x, top + inset, x + edge, bottom - inset), &brush);
            }
        } else {
            match &p.material {
                Some(m) => self.target.panel(&rect(left, top, right, bottom), 0.0, &m.skin(s.round().max(1.0), false)),
                None => {
                    brush.set(p.back);
                    self.target.fill(&rect(left, top, right, bottom), &brush);
                }
            }
            brush.set(p.line);
            self.target.fill(&rect(left, top, right, top + s.round().max(1.0)), &brush);
        }
        // Hacia dónde crecen los iconos: arriba, salvo con la isla en lo alto de la pantalla
        let up = if scene.flipped { -1.0 } else { 1.0 };
        let lifted = scene.items.iter().filter(|i| i.lifted);
        for item in scene.items.iter().filter(|i| !i.lifted).chain(lifted) {
            if item.vis <= 0.0 || item.x - 8.0 * s > clip.right || item.x + item.w + 8.0 * s < clip.left {
                continue;
            }
            // Fondo al pasar el ratón
            let zooms = scene.zoom && item.grows();
            let back = if zooms { 0.0 } else { item.hover.max(item.act * 0.75) * item.vis };
            if back > 0.0 {
                brush.set(fade(p.hover, back));
                let (mx, my) = (2.0 * s, if scene.floating { height * 0.12 } else { 4.0 * s });
                self.pill(item.x + mx, top + my, item.x + item.w - mx, bottom - my, 7.0 * s, &brush);
            }

            let shrink = 1.0 - 0.12 * item.press;
            let (cx, cy) = (item.x + item.w / 2.0, top + height / 2.0);
            // Los iconos dejan sitio debajo para la marca de ventana abierta
            let lift = if scene.floating { s * up } else { 0.0 };
            match item.id {
                START => {
                    // Cuatro cuadrados que se separan un poco al pasar el ratón
                    brush.set(p.text);
                    let side = 7.5 * s * shrink * item.zoom;
                    let gap = (1.0 + 0.6 * item.hover) * s * item.zoom;
                    let cy = cy - lift - 8.5 * s * (item.zoom - 1.0) * up;
                    for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                        let (x, y) = (cx + dx * (gap + side / 2.0), cy + dy * (gap + side / 2.0));
                        let r = side / 2.0;
                        self.pill(x - r, y - r, x + r, y + r, 1.5 * s * item.zoom, &brush);
                    }
                }
                QUICK => {
                    brush.set(p.text);
                    let mut area = rect(item.x, top, item.x + item.w, bottom);
                    if !scene.battery.is_empty() {
                        area.right = item.x + 40.0 * s;
                        let text = Rect { right: item.x + item.w - 10.0 * s, ..area };
                        self.text(scene.battery, &scene.fonts.text, &text, &brush);
                    }
                    self.text(&HSTRING::from("\u{E9E9}"), &scene.fonts.glyph, &area, &brush);
                    if scene.notices > 0 {
                        let (x, y) = ((area.left + area.right) / 2.0 + 7.0 * s, (top + bottom) / 2.0 - 7.0 * s);
                        let (w, h) = (if scene.notices > 9 { 8.5 } else { 6.5 } * s, 6.5 * s);
                        // Un borde del color del fondo lo separa del icono
                        let edge = 1.5 * s;
                        brush.set(Color { a: 1.0, ..p.back });
                        self.pill(x - w - edge, y - h - edge, x + w + edge, y + h + edge, h + edge, &brush);
                        brush.set(p.accent);
                        self.pill(x - w, y - h, x + w, y + h, h, &brush);
                        brush.set(p.on_accent);
                        let text = if scene.notices > 9 { "9+".into() } else { HSTRING::from(scene.notices.to_string()) };
                        self.text(&text, &scene.fonts.label, &rect(x - w, y - h, x + w, y + h), &brush);
                    }
                }
                POWER => {
                    brush.set(fade(p.text, item.vis));
                    let area = rect(item.x, top, item.x + item.w, bottom);
                    self.text(&Power::Off.glyph().into(), &scene.fonts.glyph, &area, &brush);
                }
                SOUND => {
                    brush.set(fade(p.text, item.vis));
                    let area = rect(item.x, top, item.x + item.w, bottom);
                    self.text(&scene.speaker.into(), &scene.fonts.glyph, &area, &brush);
                }
                CLOCK => {
                    let right = item.x + item.w - 10.0 * s;
                    brush.set(p.text);
                    self.text(scene.time, &scene.fonts.time, &rect(item.x, cy - 17.0 * s, right, cy - s), &brush);
                    brush.set(p.muted);
                    self.text(scene.date, &scene.fonts.text, &rect(item.x, cy, right, cy + 16.0 * s), &brush);
                }
                MEDIA => {
                    let Some(player) = scene.player else { continue };
                    let song = &player.song;
                    let half = ART * s / 2.0;
                    let l = (item.x + 6.0 * s).round();
                    let area = rect(l, (cy - half).round(), l + (half * 2.0).round(), (cy + half).round());
                    self.cover(player.small.as_ref(), &area, 4.0 * s, item.vis, p, &scene.fonts.glyph, &brush);
                    if let Some((badge, _)) = player.badge.as_ref().filter(|_| song.art.is_some()) {
                        self.badge(badge, (area.right + 3.0 * s, area.bottom + 3.0 * s), s, fade(p.back, item.vis), &brush);
                    }
                    let play = rect(item.x + item.w - PLAY * s, top, item.x + item.w, bottom);
                    let (from, to) = (area.right + 8.0 * s, play.left - 2.0 * s);
                    // Al aparecer o encogerse, el texto espera a tener sitio
                    if to - from > 30.0 * s {
                        let mid = if song.artist.is_empty() { cy + 8.0 * s } else { cy + s };
                        brush.set(fade(p.text, item.vis));
                        self.text(&song.title, &scene.fonts.song, &rect(from, mid - 16.0 * s, to, mid), &brush);
                        brush.set(fade(p.muted, item.vis));
                        self.text(&song.artist, &scene.fonts.artist, &rect(from, cy, to, cy + 14.0 * s), &brush);
                    }
                    if scene.over_play && song.can_toggle {
                        brush.set(fade(p.hover, item.vis * 1.5));
                        let (mx, r) = ((play.left + play.right) / 2.0, 12.0 * s);
                        self.pill(mx - r, cy - r, mx + r, cy + r, 6.0 * s, &brush);
                    }
                    brush.set(fade(p.text, item.vis * if song.can_toggle { 1.0 } else { 0.35 }));
                    let glyph = if song.playing { "\u{E769}" } else { "\u{E768}" };
                    self.text(&glyph.into(), &scene.fonts.small_glyph, &play, &brush);
                }
                TRAY => {
                    brush.set(fade(p.text, item.vis));
                    let area = rect(item.x, top, item.x + item.w, bottom);
                    let arrow = if scene.flipped { "\u{E70D}" } else { "\u{E70E}" };
                    self.text(&arrow.into(), &scene.fonts.small_glyph, &area, &brush);
                }
                NET => {
                    let (l, r) = (item.x, item.x + item.w);
                    let area = if scene.speed { rect(l, cy - 20.0 * s, r, cy - 2.0 * s) } else { rect(l, top, r, bottom) };
                    let glyph = |code: &str, color: Color| {
                        brush.set(fade(color, item.vis));
                        // En la barra pequeña, el icono deja sitio a las dos cifras
                        let small = scene.speed && height < 50.0 * s;
                        let font = if small { &scene.fonts.small_glyph } else { &scene.fonts.glyph };
                        self.text(&code.into(), font, &area, &brush);
                    };
                    match scene.net.link {
                        Link::Cable => glyph("\u{E839}", p.text),
                        Link::None => glyph("\u{F384}", p.muted),
                        Link::Wifi(level) => {
                            // El abanico entero apagado y encima la señal que hay
                            glyph("\u{E701}", fade(p.muted, 0.45));
                            glyph(["\u{E872}", "\u{E873}", "\u{E874}", "\u{E701}"][level.clamp(1, 4) as usize - 1], p.text);
                        }
                    }
                    if scene.speed {
                        let live = scene.perf.is_some() && scene.net.link != Link::None;
                        for (arrow, value, y) in [("↓", &scene.net.down, -3.0), ("↑", &scene.net.up, 8.0)] {
                            let (t, b) = (cy + y * s, cy + (y + 11.0) * s);
                            brush.set(fade(p.accent, item.vis));
                            self.text(&arrow.into(), &scene.fonts.label, &rect(l + 4.0 * s, t, l + 14.0 * s, b), &brush);
                            brush.set(fade(p.text, item.vis));
                            let dash = HSTRING::from("–");
                            let value = if live { value } else { &dash };
                            self.text(value, &scene.fonts.label, &rect(l + 13.0 * s, t, r - 3.0 * s, b), &brush);
                        }
                    }
                }
                PERF => {
                    let step = (item.w - 12.0 * s) / 3.0;
                    for (i, value) in scene.perf.unwrap_or_default().into_iter().enumerate() {
                        let l = item.x + 6.0 * s + step * i as f32;
                        let r = l + step;
                        brush.set(fade(p.muted, item.vis));
                        let label = HSTRING::from(NAMES[i]);
                        self.text(&label, &scene.fonts.label, &rect(l, cy - 18.0 * s, r, cy - 7.0 * s), &brush);
                        brush.set(fade(p.text, item.vis));
                        let text = scene.perf.map_or("–".into(), |_| HSTRING::from(format!("{value}%")));
                        self.text(&text, &scene.fonts.value, &rect(l, cy - 8.0 * s, r, cy + 8.0 * s), &brush);
                        let (l, r) = ((l + 5.0 * s).round(), (r - 5.0 * s).round());
                        let (t, b) = ((cy + 11.0 * s).round(), (cy + 14.0 * s).round());
                        brush.set(fade(p.hover, item.vis * 1.6));
                        self.pill(l, t, r, b, 1.5 * s, &brush);
                        brush.set(fade(p.accent, item.vis));
                        let full = l + ((r - l) * value as f32 / 100.0).max(if value > 0 { b - t } else { 0.0 });
                        self.pill(l, t, full, b, 1.5 * s, &brush);
                    }
                }
                _ => {
                    // Crece desde la base; si los huecos se estrechan, el icono también
                    let base = (scene.icon * s).min(item.w - 4.0 * s);
                    let size = base * shrink * (0.6 + 0.4 * item.vis) * item.zoom;
                    if let Some(icon) = &item.icon {
                        // Con el icono quieto se ajusta a píxeles enteros para que salga nítido
                        let snap = |v: f32| if item.settled() { v.round() } else { v };
                        let floor = cy - lift + (base / 2.0 - base * (1.0 - (size / base).min(1.0)) / 2.0) * up;
                        let y = if scene.flipped { floor } else { floor - size };
                        let (l, t, size) = (snap(cx - size / 2.0), snap(y), snap(size));
                        let icon = if item.zoom > 1.0 { &icon.big } else { &icon.small };
                        self.icon(icon, rect(l, t, l + size, t + size), item.vis);
                    }
                    let mark = item.run * item.vis;
                    if mark > 0.0 {
                        let color = if item.attention {
                            rgba(0xF08A24, 1.0)
                        } else if item.active {
                            p.accent
                        } else {
                            p.muted
                        };
                        brush.set(fade(color, mark));
                        let r = (2.0 + 6.0 * item.act) * s * mark;
                        let low = if scene.flipped { top + 7.0 * s } else { bottom - if scene.floating { 4.0 * s } else { 2.0 * s } };
                        self.pill(cx - r, low - 3.0 * s, cx + r, low, 1.5 * s, &brush);
                    }
                }
            }
        }
    }

    /// Sombra suave: solo se pinta el borde, mucho más barato que difuminar toda la
    /// barra en cada fotograma.
    fn shadow(&self, [l, t, r, b]: [f32; 4], corner: f32, s: f32, strength: f32) {
        let drop = SHADOW_DROP * s;
        let reach = (SHADOW - SHADOW_DROP) * s;
        self.target.shadow(&rect(l, t + drop, r, b + drop), corner * s, drop.ceil(), reach, strength);
    }

    /// El fondo de un panel: liso o con el material elegido. Son ventanas opacas: se ve el
    /// degradado y el brillo, no lo que hay detrás.
    fn backdrop(&self, p: &Palette, size: (i32, i32), s: f32) {
        self.target.clear(p.back);
        if let Some(m) = &p.material {
            let all = rect(0.0, 0.0, size.0 as f32, size.1 as f32);
            self.target.panel(&all, 8.0 * s, &m.skin(s.round().max(1.0), true));
        }
    }

    /// Pinta un búfer entero con `paint`, sobre el fondo de esa paleta.
    pub fn on(&self, surface: &Surface, p: &Palette, s: f32, paint: impl FnOnce()) {
        let area = RECT { left: 0, top: 0, right: surface.size.0, bottom: surface.size.1 };
        unsafe {
            let _ = GdiFlush();
            self.target.begin(surface.bits, surface.size.0, surface.size.1, area);
        }
        self.backdrop(p, surface.size, s);
        paint();
        self.target.end();
    }

    pub fn within(&self, area: &Rect, paint: impl FnOnce()) {
        self.target.within(area, paint);
    }

    pub fn keep_text(&self, count: usize) {
        self.target.keep_text(count);
    }

    pub fn width(&self, text: &HSTRING, format: &IDWriteTextFormat) -> f32 {
        self.target.width(text, format)
    }

    /// Texto de una línea, centrado en altura.
    pub fn format(&self, family: PCWSTR, size: f32, weight: DWRITE_FONT_WEIGHT, align: DWRITE_TEXT_ALIGNMENT) -> Result<IDWriteTextFormat> {
        unsafe {
            let (style, stretch) = (DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL);
            let f = self.target.dwrite().CreateTextFormat(family, None, weight, style, stretch, size, w!(""))?;
            f.SetTextAlignment(align)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            Ok(f)
        }
    }

    /// Lo que no quepa termina en puntos suspensivos.
    pub fn trimmed(&self, f: IDWriteTextFormat) -> Result<IDWriteTextFormat> {
        unsafe {
            let sign = self.target.dwrite().CreateEllipsisTrimmingSign(&f)?;
            let rule = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
            f.SetTrimming(&rule, &sign)?;
        }
        Ok(f)
    }

    /// Pinta la tarjeta entera en su búfer. Las miniaturas las pone Windows encima.
    pub fn draw_card(
        &self, card: &Card, size: (f32, f32), p: &Palette, fonts: &Fonts, history: &VecDeque<[u8; 3]>,
        player: Option<&Player>, calendar: &Calendar, quick: &Quick,
    ) -> Result<()> {
        let Some(surface) = &card.surface else { return Ok(()) };
        if card.kind == Some(Kind::Calendar) {
            self.on(surface, p, card.scale, || calendar.draw(self, card.hover, card.scale, p, fonts));
            return Ok(());
        }
        if card.kind == Some(Kind::Quick) {
            self.on(surface, p, card.scale, || quick.draw(self, card.scale, p, fonts));
            return Ok(());
        }
        if card.kind == Some(Kind::Power) {
            self.on(surface, p, card.scale, || self.power(card, p, fonts));
            return Ok(());
        }
        let s = card.scale;
        let pad = PAD * s;
        unsafe {
            let area = RECT { left: 0, top: 0, right: surface.size.0, bottom: surface.size.1 };
            let _ = GdiFlush();
            self.target.begin(surface.bits, surface.size.0, surface.size.1, area);
            self.backdrop(p, surface.size, s);
            {
                let brush = Brush::new(p.text);
                let mut left = pad + 6.0 * s;
                let mark = rect(left, pad + 4.0 * s, left + 16.0 * s, pad + 20.0 * s);
                if card.icon.is_some() {
                    left += 24.0 * s;
                }
                let line = rect(left, pad, size.0 - pad - 4.0 * s, pad + 24.0 * s);
                // En la bandeja, el nombre del icono señalado ocupa el título
                let pointed = card.hover.and_then(|i| card.cells.get(i)).filter(|c| c.tray != 0 && !c.title.is_empty());
                let name = pointed.map_or(&card.name, |c| &c.title);
                // En la vista previa se escribe después: el fondo de la señalada lo taparía
                let previews = matches!(card.kind, Some(Kind::Windows(_)));
                if !previews {
                    if let Some(icon) = &card.icon {
                        self.icon(&icon.small, mark, 1.0);
                    }
                    self.text(name, &fonts.heading, &line, &brush);
                }
                match card.kind {
                    Some(Kind::Perf) => self.graphs(size, s, p, fonts, history, &brush),
                    Some(Kind::Media) => {
                        if let Some(player) = player {
                            self.player(card, player, size, s, p, fonts, &brush);
                        }
                    }
                    Some(Kind::Tray) => {
                        let dragged = |c: &card::Cell| card.dragged == Some(c.tray);
                        let cells = || card.cells.iter().enumerate();
                        for (i, cell) in cells().filter(|c| !dragged(c.1)).chain(cells().filter(|c| dragged(c.1))) {
                            let ([x, y], [_, _, w, h]) = (cell.at, cell.area);
                            if card.hover == Some(i) {
                                brush.set(p.hover);
                                let m = 2.0 * s;
                                self.pill(x + m, y + m, x + w - m, y + h - m, 6.0 * s, &brush);
                            }
                            let r = TRAY_ICON * s / 2.0;
                            let (l, t) = ((x + w / 2.0 - r).round(), (y + h / 2.0 - r).round());
                            match &cell.image {
                                Some(image) => {
                                    // A su tamaño, centrado y sobre píxeles enteros
                                    let size = image.size();
                                    let l = (x + (w - size.0) / 2.0).round();
                                    let t = (y + (h - size.1) / 2.0).round();
                                    self.icon(image, rect(l, t, l + size.0, t + size.1), 1.0)
                                }
                                None => {
                                    brush.set(p.muted);
                                    self.pill(l + r / 2.0, t + r / 2.0, l + r * 1.5, t + r * 1.5, r, &brush);
                                }
                            }
                        }
                    }
                    _ => {
                        for (i, cell) in card.cells.iter().enumerate() {
                            let [x, y, w, h] = cell.area;
                            if card.hover == Some(i) {
                                brush.set(p.hover);
                                self.pill(x, y, x + w, y + h - 2.0 * s, 6.0 * s, &brush);
                            }
                            let base = y + STRIP * s;
                            if cell.blank {
                                if let Some(icon) = &card.icon {
                                    let r = (icon.big.size().0 / 2.0).min(20.0 * s);
                                    let (cx, cy) = (x + w / 2.0, (base + y + h) / 2.0);
                                    self.icon(&icon.big, rect(cx - r, cy - r, cx + r, cy + r), 1.0);
                                }
                            }
                            // Como en Windows: el botón de cerrar sale al señalar la miniatura. El
                            // nombre de la aplicación ya está arriba: lo que hace cada ventana no se
                            // escribe
                            let close = card.close_area(i).filter(|_| card.hover == Some(i));
                            if let Some([cx, cy, cw, ch]) = close {
                                if card.over_close {
                                    brush.set(CLOSE_RED);
                                    self.pill(cx, cy, cx + cw, cy + ch, 4.0 * s, &brush);
                                }
                                brush.set(if card.over_close { Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 } } else { p.text });
                                self.text(&"\u{E8BB}".into(), &fonts.small_glyph, &rect(cx, cy, cx + cw, cy + ch), &brush);
                            }
                        }
                    }
                }
                if previews {
                    if let Some(icon) = &card.icon {
                        self.icon(&icon.small, mark, 1.0);
                    }
                    brush.set(p.text);
                    let end = card.name_end(size.0 - pad - 4.0 * s);
                    self.text(name, &fonts.heading, &rect(left, pad, end, pad + 24.0 * s), &brush);
                }
            }
            self.target.end();
        }
        Ok(())
    }

    /// Las opciones de encendido, una por fila.
    fn power(&self, card: &Card, p: &Palette, fonts: &Fonts) {
        let s = card.scale;
        let brush = Brush::new(p.text);
        for (i, (cell, power)) in card.cells.iter().zip(power::ALL).enumerate() {
            let [x, y, w, h] = cell.area;
            if card.hover == Some(i) {
                brush.set(p.hover);
                self.pill(x, y + s, x + w, y + h - s, 8.0 * s, &brush);
            }
            let sure = card.armed == Some(power);
            brush.set(if sure { p.accent } else { p.text });
            self.text(&power.glyph().into(), &fonts.glyph, &rect(x + 4.0 * s, y, x + 36.0 * s, y + h), &brush);
            let label = if sure { format!("¿{}?", power.name()) } else { power.name().into() };
            self.text(&label.into(), &fonts.title, &rect(x + 42.0 * s, y, x + w - 6.0 * s, y + h), &brush);
        }
    }

    /// Tres líneas, una por medida, con los últimos minutos.
    fn graphs(
        &self, size: (f32, f32), s: f32, p: &Palette, fonts: &Fonts, history: &VecDeque<[u8; 3]>,
        brush: &Brush,
    ) {
        let (left, right) = ((PAD + 6.0) * s, size.0 - (PAD + 6.0) * s);
        brush.set(p.muted);
        self.text(&"Últimos 3 min".into(), &fonts.text, &rect(left, PAD * s, right, (PAD + 24.0) * s), brush);
        let first = (PAD + HEADER) * s;
        let each = (size.1 - first - PAD * s) / 3.0;
        for (i, name) in NAMES.iter().enumerate() {
            let top = first + each * i as f32;
            let row = rect(left, top, right, top + 18.0 * s);
            brush.set(p.muted);
            self.text(&HSTRING::from(*name), &fonts.title, &row, brush);
            brush.set(p.text);
            let value = history.back().map_or("…".into(), |h| format!("{} %", h[i]));
            self.text(&value.into(), &fonts.text, &row, brush);

            let (high, low) = (top + 22.0 * s, top + each - 8.0 * s);
            brush.set(p.line);
            for y in [high, low] {
                self.target.fill(&rect(left, y.round(), right, y.round() + s.round().max(1.0)), brush);
            }
            if history.len() < 2 {
                continue;
            }
            // El dato más reciente queda siempre a la derecha
            let points: Vec<(f32, f32)> = history
                .iter()
                .enumerate()
                .map(|(n, h)| {
                    let age = (history.len() - 1 - n) as f32 / (SAMPLES - 1) as f32;
                    (right - (right - left) * age, low - (low - high) * h[i] as f32 / 100.0)
                })
                .collect();
            brush.set(p.accent);
            self.target.line(&points, 1.5 * s, brush);        }
    }

    /// Contenido de la tarjeta del reproductor.
    #[allow(clippy::too_many_arguments)]
    fn player(
        &self, card: &Card, player: &Player, size: (f32, f32), s: f32, p: &Palette, fonts: &Fonts,
        brush: &Brush,
    ) {
        let song = &player.song;
        let area = |i: usize| {
            let [x, y, w, h] = card.cells[i].area;
            rect(x, y, x + w, y + h)
        };
        let (l, side) = (14.0 * s, card::COVER_SIZE * s);
        let cover = rect(l.round(), l.round(), (l + side).round(), (l + side).round());
        self.cover(player.big.as_ref(), &cover, 6.0 * s, 1.0, p, &fonts.glyph, brush);
        if let Some((_, badge)) = player.badge.as_ref().filter(|_| song.art.is_some()) {
            self.badge(badge, (cover.right + 4.0 * s, cover.bottom + 4.0 * s), s, p.back, brush);
        }
        let (from, right) = (92.0 * s, size.0 - 14.0 * s);
        brush.set(p.text);
        self.text(&song.title, &fonts.heading, &rect(from, 11.0 * s, right, 31.0 * s), brush);
        brush.set(p.muted);
        // Sobre el icono de la aplicación, su nombre
        let app = HSTRING::from(player.name.as_str());
        let second = if card.hover == Some(card::APP) && !app.is_empty() { &app } else { &song.artist };
        self.text(second, &fonts.title, &rect(from, 29.0 * s, right, 47.0 * s), brush);

        let muted = song.volume.is_none_or(|v| v.1 || v.0 == 0.0);
        let buttons = [
            (card::PREVIOUS, "\u{E892}", song.can_previous),
            (card::TOGGLE, if song.playing { "\u{E769}" } else { "\u{E768}" }, song.can_toggle),
            (card::NEXT, "\u{E893}", song.can_next),
            (card::MUTE, if muted { "\u{E74F}" } else { "\u{E767}" }, song.volume.is_some()),
        ];
        for (i, glyph, on) in buttons {
            let a = area(i);
            if on && card.hover == Some(i) {
                brush.set(p.hover);
                self.pill(a.left, a.top, a.right, a.bottom, 6.0 * s, brush);
            }
            brush.set(if on { p.text } else { fade(p.text, 0.3) });
            self.text(&glyph.into(), if i == card::MUTE { &fonts.small_glyph } else { &fonts.glyph }, &a, brush);
        }

        let track = |y: f32, from: f32, to: f32, part: f32, color: Color, thick: f32| {
            let (t, b) = (y - thick * s / 2.0, y + thick * s / 2.0);
            brush.set(fade(p.hover, 1.8));
            self.pill(from, t, to, b, thick * s / 2.0, brush);
            if part > 0.0 {
                brush.set(color);
                self.pill(from, t, from + ((to - from) * part.min(1.0)).max(b - t), b, thick * s / 2.0, brush);
            }
        };
        // Progreso; las emisiones en directo no tienen duración
        let y = 99.0 * s;
        if song.length >= 1.0 {
            // Mientras se arrastra se ve a dónde se irá; el salto se da al soltar
            let now = card.seek.map_or_else(|| song.position(), |part| part as f64 * song.length);
            let part = (now / song.length) as f32;
            let (from, to) = (card::SEEK_BAR.0 * s, card::SEEK_BAR.1 * s);
            let live = song.seekable() && (card.seek.is_some() || card.hover == Some(card::SEEK));
            track(y, from, to, part, p.accent, if live { 4.0 } else { 3.0 });
            if live {
                let (x, r) = (from + (to - from) * part, if card.seek.is_some() { 6.5 } else { 5.0 } * s);
                brush.set(p.accent);
                self.pill(x - r, y - r, x + r, y + r, r, brush);
            }
            brush.set(if card.seek.is_some() { p.text } else { p.muted });
            let row = |a: f32, b: f32| rect(a, y - 8.0 * s, b, y + 8.0 * s);
            self.text(&clock(now).into(), &fonts.artist, &row(14.0 * s, 52.0 * s), brush);
            brush.set(p.muted);
            self.text(&clock(song.length).into(), &fonts.artist, &row(size.0 - 46.0 * s, size.0 - 8.0 * s), brush);
        }

        let y = 125.0 * s;
        let (from, to) = (card::VOLUME_BAR.0 * s, card::VOLUME_BAR.1 * s);
        let level = song.volume.map_or(0.0, |v| if v.1 { 0.0 } else { v.0 });
        track(y, from, to, level, if song.volume.is_some() { p.text } else { p.hover }, 4.0);
        if song.volume.is_some() {
            let (x, r) = (from + (to - from) * level, if card.hover == Some(card::VOLUME) { 6.5 } else { 5.0 } * s);
            brush.set(p.text);
            self.pill(x - r, y - r, x + r, y + r, r, brush);
        }
        brush.set(p.muted);
        let text = song.volume.map_or("–".into(), |_| HSTRING::from(format!("{:.0} %", level * 100.0)));
        self.text(&text, &fonts.artist, &rect(size.0 - 42.0 * s, y - 8.0 * s, size.0 - 8.0 * s, y + 8.0 * s), brush);
    }

    /// Carátula, que ya viene con las esquinas redondeadas, o, si no hay, una nota musical.
    #[allow(clippy::too_many_arguments)]
    fn cover(
        &self, image: Option<&Bitmap>, area: &Rect, radius: f32, opacity: f32, p: &Palette,
        glyph: &IDWriteTextFormat, brush: &Brush,
    ) {
        let Some(image) = image else {
            brush.set(fade(p.hover, opacity));
            self.target.pill(area, radius, brush);
            brush.set(fade(p.muted, opacity));
            self.text(&"\u{E8D6}".into(), glyph, area, brush);
            return;
        };
        self.icon(image, *area, opacity);
    }

    /// Icono pequeño con un cerco del color del fondo; `corner` es la esquina de abajo a la derecha.
    fn badge(&self, icon: &Bitmap, corner: (f32, f32), s: f32, ring: Color, brush: &Brush) {
        let side = icon.size().0;
        let (l, t) = ((corner.0 - side).round(), (corner.1 - side).round());
        let edge = 1.5 * s;
        brush.set(ring);
        self.pill(l - edge, t - edge, l + side + edge, t + side + edge, side * 0.28 + edge, brush);
        self.icon(icon, rect(l, t, l + side, t + side), ring.a);
    }

    /// Reduce un icono al tamaño exacto en que se va a enseñar, para que salga nítido.
    pub fn reduced(&self, icon: &Bitmap, side: i32) -> Option<Bitmap> {
        let (w, h) = icon.size();
        if w != h || w as i32 <= side {
            return Some(icon.clone());
        }
        Bitmap::new(shrink(icon.data(), w as usize, side as usize), side as usize, side as usize)
    }

    pub fn icon(&self, icon: &Bitmap, area: Rect, opacity: f32) {
        self.target.image(icon, &area, opacity);
    }

    pub fn round(&self, area: &Rect, radius: f32, brush: &Brush) {
        self.target.pill(area, radius, brush);
    }

    /// Línea quebrada de izquierda a derecha.
    pub fn line(&self, points: &[(f32, f32)], thick: f32, brush: &Brush) {
        self.target.line(points, thick, brush);
    }

    fn pill(&self, left: f32, top: f32, right: f32, bottom: f32, radius: f32, brush: &Brush) {
        self.target.pill(&rect(left, top, right, bottom), radius, brush);
    }

    pub fn text(&self, s: &HSTRING, format: &IDWriteTextFormat, area: &Rect, brush: &Brush) {
        // Un texto que no se puede formar no debe dejar la barra sin pintar
        let _ = self.target.write(s, format, area, brush);
    }
    /// Alternativa para ventanas que solo ofrecen un HICON.
    pub fn window_icon(&self, icon: HICON, size: i32) -> Option<Bitmap> {
        self.upload(icon_pixels(icon, size)?, size, size)
    }

    /// Icono de la bandeja a `size` como mucho: los grandes se reducen y los pequeños
    /// se quedan como son, sin ampliar.
    pub fn tray_icon(&self, icon: HICON, size: i32) -> Option<Bitmap> {
        let real = icon_size(icon).unwrap_or(size).clamp(1, 256);
        if real <= size {
            return self.window_icon(icon, real);
        }
        let mut pixels = icon_pixels(icon, real)?;
        fix_alpha(&mut pixels);
        self.upload(shrink(&pixels, real as usize, size as usize), size, size)
    }

    pub fn upload(&self, mut pixels: Vec<u8>, w: i32, h: i32) -> Option<Bitmap> {
        fix_alpha(&mut pixels);
        Bitmap::new(pixels, w as usize, h as usize)
    }
}

/// Píxeles BGRA, ancho y alto.
pub type Pixels = (Vec<u8>, i32, i32);

/// Icono de cualquier elemento del shell: un .exe, un .lnk o una app de la Tienda.
pub fn shell_pixels(path: &str, size: i32) -> Option<Pixels> {
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let hbmp = factory.GetImage(SIZE { cx: size, cy: size }, SIIGBF_ICONONLY).ok()?;
        let mut info = BITMAP::default();
        GetObjectW(hbmp.into(), size_of::<BITMAP>() as i32, Some(&mut info as *mut _ as *mut c_void));
        let (w, h) = (info.bmWidth, info.bmHeight.abs());
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let mut bi = header(w, h);
        let dc = CreateCompatibleDC(None);
        let to = Some(pixels.as_mut_ptr() as *mut c_void);
        let lines = GetDIBits(dc, hbmp, 0, h as u32, to, &mut bi, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(hbmp.into());
        (lines > 0).then_some((pixels, w, h))
    }
}

/// Lado real de un icono, en píxeles.
fn icon_size(icon: HICON) -> Option<i32> {
    unsafe {
        let mut parts = ICONINFO::default();
        GetIconInfo(icon, &mut parts).ok()?;
        let mut info = BITMAP::default();
        GetObjectW(parts.hbmMask.into(), size_of::<BITMAP>() as i32, Some(&mut info as *mut _ as *mut c_void));
        let _ = DeleteObject(parts.hbmMask.into());
        if !parts.hbmColor.is_invalid() {
            let _ = DeleteObject(parts.hbmColor.into());
        }
        (info.bmWidth > 0).then_some(info.bmWidth)
    }
}

fn icon_pixels(icon: HICON, size: i32) -> Option<Vec<u8>> {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(dc), &header(size, size), DIB_RGB_COLORS, &mut bits, None, 0);
        let mut result = None;
        if let Ok(bitmap) = bitmap {
            let previous = SelectObject(dc, bitmap.into());
            if DrawIconEx(dc, 0, 0, icon, size, size, 0, None, DI_NORMAL).is_ok() {
                let _ = GdiFlush();
                let len = (size * size * 4) as usize;
                result = Some(std::slice::from_raw_parts(bits as *const u8, len).to_vec());
            }
            SelectObject(dc, previous);
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(dc);
        result
    }
}

/// Reduce una imagen cuadrada promediando el área que cubre cada píxel nuevo.
fn shrink(pixels: &[u8], from: usize, to: usize) -> Vec<u8> {
    let step = from as f32 / to as f32;
    // Píxeles de origen que toca cada uno de destino, con su parte
    let cover = |i: usize| {
        let (a, b) = (i as f32 * step, (i + 1) as f32 * step);
        (a as usize..(b.ceil() as usize).min(from)).map(move |p| (p, b.min(p as f32 + 1.0) - a.max(p as f32)))
    };
    let mut out = Vec::with_capacity(to * to * 4);
    for y in 0..to {
        for x in 0..to {
            let mut sum = [0.0f32; 4];
            for (sy, wy) in cover(y) {
                for (sx, wx) in cover(x) {
                    let at = (sy * from + sx) * 4;
                    for c in 0..4 {
                        sum[c] += pixels[at + c] as f32 * wx * wy;
                    }
                }
            }
            out.extend(sum.map(|v| (v / (step * step)).round().min(255.0) as u8));
        }
    }
    out
}

/// Los iconos antiguos llegan sin canal alfa: se tratan como opacos donde hay color.
/// El resto se fuerza a alfa premultiplicado válido.
fn fix_alpha(pixels: &mut [u8]) {
    let no_alpha = pixels.chunks_exact(4).all(|p| p[3] == 0);
    for p in pixels.chunks_exact_mut(4) {
        if no_alpha {
            p[3] = if p[0] | p[1] | p[2] != 0 { 255 } else { 0 };
        } else {
            let a = p[3];
            for c in &mut p[..3] {
                *c = (*c).min(a);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{fix_alpha, shrink};

    #[test]
    fn shrinking_averages_and_keeps_flat_colour() {
        assert_eq!(shrink(&[0, 0, 0, 0, 200, 200, 200, 200, 200, 200, 200, 200, 0, 0, 0, 0], 2, 1), [100; 4]);
        for (from, to) in [(32, 16), (24, 16), (20, 16), (256, 24)] {
            assert!(shrink(&vec![255; from * from * 4], from, to).iter().all(|v| *v == 255));
        }
    }

    #[test]
    fn icons_without_alpha_become_opaque() {
        let mut px = [10, 20, 30, 0, 0, 0, 0, 0];
        fix_alpha(&mut px);
        assert_eq!(px, [10, 20, 30, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn colour_never_exceeds_alpha() {
        let mut px = [200, 50, 10, 100];
        fix_alpha(&mut px);
        assert_eq!(px, [100, 50, 10, 100]);
    }
}
