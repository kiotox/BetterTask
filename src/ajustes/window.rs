//! La ventana de configuración: apartados a la izquierda y sus opciones a la derecha.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;

use windows::core::{w, Result, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{ChooseColorW, CommDlgExtendedError, CC_ANYCOLOR, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::rows::{self, Kind, Row, SECTIONS};
use crate::barra::app::style_menus;
use crate::barra::screens;
use crate::comun::paint::{Brush, Color, Painter, Rect, Skin};
use crate::comun::settings::{accent, rgba, Config, Palette};
use crate::comun::theme::{Appearance, PaletteId, System};
use crate::comun::util;
use crate::sistema::wine;
use crate::sistema::{guard, startup};

// Medidas, en puntos
const SIZE: (f32, f32) = (780.0, 510.0);
const LEAST: (f32, f32) = (600.0, 300.0);
const SIDE: f32 = 196.0;
const PAD: f32 = 24.0;
const HEAD: f32 = 72.0;
const ROW: f32 = 60.0;
const GAP: f32 = 4.0;
const NAV: f32 = 36.0;
/// El aviso de que la barra está cerrada.
const NOTICE: f32 = 52.0;
const CONTROL: f32 = 30.0;

const T_STEP: usize = 1;
const T_LOOK: usize = 2;
/// Cada cuánto se mira si la barra se ha abierto o cerrado, solo con la ventana en uso.
const LOOK_MS: u32 = 2_000;
const SLIDE: f32 = 0.14;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Section(usize),
    Row(usize),
    /// Un valor de una fila con varios a la vista.
    Value(usize, usize),
    OpenBar,
}

struct Fonts {
    text: IDWriteTextFormat,
    strong: IDWriteTextFormat,
    small: IDWriteTextFormat,
    middle: IDWriteTextFormat,
    head: IDWriteTextFormat,
}

fn fonts(painter: &Painter, s: f32) -> Result<Fonts> {
    let make = |family: PCWSTR, size: f32, weight, align| unsafe {
        let f = painter.dwrite().CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size * s, w!(""))?;
        f.SetTextAlignment(align)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        let sign = painter.dwrite().CreateEllipsisTrimmingSign(&f)?;
        f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &sign)?;
        Result::Ok(f)
    };
    let (text, small, display) = (w!("Segoe UI Variable Text"), w!("Segoe UI Variable Small"), w!("Segoe UI Variable Display"));
    let (normal, strong) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
    let (left, center) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER);
    Ok(Fonts {
        text: make(text, 14.0, normal, left)?,
        strong: make(text, 14.0, strong, left)?,
        small: make(small, 12.0, normal, left)?,
        middle: make(text, 13.0, normal, center)?,
        head: make(display, 22.0, strong, left)?,
    })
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
            let header = crate::archivos::shell::header(w, h);
            let bitmap = CreateDIBSection(Some(dc), &header, DIB_RGB_COLORS, &mut bits, None, 0).inspect_err(|_| {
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

struct App {
    hwnd: HWND,
    s: f32,
    painter: Painter,
    fonts: Fonts,
    surface: Option<Surface>,
    config: Config,
    /// Transparencia, alto contraste y acento de Windows; se vuelven a mirar cuando avisa.
    system: System,
    accent: Color,
    startup: bool,
    /// Si la barra está abierta.
    bar: bool,
    /// El último cambio no se ha podido guardar.
    failed: bool,
    section: usize,
    scroll: f32,
    hits: Vec<(Rect, Hit)>,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    focus: Hit,
    /// El foco solo se enseña a quien usa el teclado.
    keys: bool,
    tracking: bool,
    /// Interruptores a medio camino, de 0 a 1.
    slides: HashMap<&'static str, f32>,
    ticked: Instant,
    calm: bool,
}

fn boxed(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { left: x, top: y, right: x + w, bottom: y + h }
}

fn inside(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn fade(c: Color, a: f32) -> Color {
    Color { a: c.a * a, ..c }
}

/// Un color encima de otro, ya mezclados.
fn blend(under: Color, over: Color) -> Color {
    let m = |u: f32, o: f32| u + (o - u) * over.a;
    Color { r: m(under.r, over.r), g: m(under.g, over.g), b: m(under.b, over.b), a: 1.0 }
}

impl App {
    fn rows(&self) -> Vec<&'static Row> {
        rows::shown(self.section, &self.config)
    }

    fn client(&self) -> (f32, f32) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        (r.right as f32, r.bottom as f32)
    }

    fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn noticed(&self) -> bool {
        !self.bar || self.failed
    }

    fn most_scroll(&self) -> f32 {
        let n = self.rows().len() as f32;
        let foot = if self.noticed() { NOTICE } else { 0.0 };
        ((HEAD + n * (ROW + GAP) + PAD + foot) * self.s - self.client().1).max(0.0)
    }

    fn scroll_to(&mut self, y: f32) {
        self.scroll = y.clamp(0.0, self.most_scroll()).round();
        self.redraw();
    }

    fn on(&self, row: &Row) -> bool {
        match row.kind {
            Kind::Startup => self.startup,
            Kind::Preview | Kind::Restore | Kind::Palettes | Kind::Color => false,
            // Lo que no sirve de nada ahora se ve apagado, pero recuerda cómo estaba
            _ => row.usable(&self.config) && self.config.value(row.key) != "no",
        }
    }

    // ---- Dibujo

    fn write(&self, text: &str, format: &IDWriteTextFormat, r: Rect, color: Color) {
        let r = boxed(r.left.round(), r.top.round(), (r.right - r.left).round(), (r.bottom - r.top).round());
        let _ = self.painter.write(&HSTRING::from(text), format, &r, &Brush::new(color));
    }

    fn pill(&self, r: Rect, radius: f32, color: Color) {
        self.painter.pill(&r, radius * self.s, &Brush::new(color));
    }

    /// Relleno con borde fino.
    fn card(&self, r: Rect, radius: f32, fill: Color, line: Color) {
        let hair = self.s.round().max(1.0);
        self.pill(r, radius, line);
        self.pill(Rect { left: r.left + hair, top: r.top + hair, right: r.right - hair, bottom: r.bottom - hair }, radius - 1.0, fill);
    }

    fn ring(&self, r: Rect, radius: f32, hit: Hit, color: Color) {
        if self.keys && self.focus == hit {
            let out = (2.0 * self.s).round();
            self.pill(Rect { left: r.left - out, top: r.top - out, right: r.right + out, bottom: r.bottom + out }, radius + 2.0, color);
        }
    }

    fn paint(&mut self, dc: HDC) -> Result<()> {
        let (w, h) = self.client();
        let size = ((w as i32).max(1), (h as i32).max(1));
        if self.surface.as_ref().is_none_or(|f| f.size != size) {
            self.surface = Some(Surface::new(size.0, size.1)?);
        }
        let Some(f) = &self.surface else { return Ok(()) };
        unsafe { self.painter.begin(f.bits, size.0, size.1, RECT { left: 0, top: 0, right: size.0, bottom: size.1 }) };
        let hits = self.draw(w, h);
        self.painter.end();
        unsafe {
            let _ = BitBlt(dc, 0, 0, size.0, size.1, Some(f.dc), 0, 0, SRCCOPY);
        }
        self.hits = hits;
        Ok(())
    }

    fn draw(&self, w: f32, h: f32) -> Vec<(Rect, Hit)> {
        let s = self.s;
        let light = self.config.theme.is_light();
        let p = self.sample(self.config.look.palette);
        let white = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
        // Con alto contraste no se aclara nada: mandan los colores de Windows, sea cual sea el tema
        let high = self.system.contrast.is_some();
        let card = if high { p.back } else { blend(p.back, fade(white, if light { 0.75 } else { 0.045 })) };
        // Sobre el color de énfasis, claro en el tema oscuro, se lee mejor el fondo
        let on_accent = if light && !high { white } else { p.on_accent };
        let mut hits = Vec::new();
        self.painter.clear(p.back);

        for (i, section) in SECTIONS.iter().enumerate() {
            let r = boxed(12.0 * s, (20.0 + i as f32 * (NAV + GAP)) * s, (SIDE - 24.0) * s, NAV * s);
            let hit = Hit::Section(i);
            self.ring(r, 8.0, hit, p.text);
            if self.keys && self.focus == hit {
                self.pill(r, 8.0, p.back);
            }
            if i == self.section || self.hover == Some(hit) {
                self.pill(r, 8.0, p.hover);
            }
            if i == self.section {
                self.pill(boxed(r.left, r.top + 10.0 * s, 3.0 * s, r.bottom - r.top - 20.0 * s), 1.5, p.accent);
            }
            let font = if i == self.section { &self.fonts.strong } else { &self.fonts.text };
            self.write(section.name, font, Rect { left: r.left + 14.0 * s, ..r }, p.text);
            hits.push((r, hit));
        }

        let (left, right) = ((SIDE + 4.0) * s, w - PAD * s);
        let foot = if self.noticed() { NOTICE * s } else { 0.0 };
        let view = Rect { left: 0.0, top: 0.0, right: w, bottom: h - foot };
        self.painter.within(&view, || {
            let top = -self.scroll;
            self.write(SECTIONS[self.section].name, &self.fonts.head, boxed(left, top + 18.0 * s, right - left, 36.0 * s), p.text);
            for (i, row) in self.rows().into_iter().enumerate() {
                let r = boxed(left, top + (HEAD + i as f32 * (ROW + GAP)) * s, right - left, ROW * s);
                let usable = row.usable(&self.config);
                let strength = if usable { 1.0 } else { 0.45 };
                let hit = Hit::Row(i);
                self.ring(r, 8.0, hit, p.text);
                let clicked = matches!(row.kind, Kind::Switch | Kind::Startup | Kind::Restore);
                let hot = usable && clicked && self.hover == Some(hit);
                self.card(r, 8.0, if hot { blend(card, p.hover) } else { card }, p.line);
                if row.kind == Kind::Preview {
                    self.preview(r);
                    continue;
                }
                let mut reached = Vec::new();
                let edge = self.draw_control(i, row, &r, strength, &p, card, on_accent, &mut reached);

                let text = Rect { left: r.left + 16.0 * s, right: edge - 12.0 * s, ..r };
                let missing = row.missing(&self.config, wine::direct(), self.startup);
                let need = missing.map(|key| format!("Necesita «{}»", rows::title(key)));
                let mut note = need.as_deref().unwrap_or(row.note);
                if row.kind == Kind::Palettes {
                    let pointed = match self.hover {
                        Some(Hit::Value(at, n)) if at == i => PaletteId::ALL.get(n).copied(),
                        _ => None,
                    };
                    note = pointed.unwrap_or(self.config.look.palette).name();
                }
                if note.is_empty() {
                    self.write(row.title, &self.fonts.text, text, fade(p.text, strength));
                } else {
                    self.write(row.title, &self.fonts.text, Rect { top: r.top + 9.0 * s, bottom: r.top + 31.0 * s, ..text }, fade(p.text, strength));
                    self.write(note, &self.fonts.small, Rect { top: r.top + 31.0 * s, bottom: r.top + 50.0 * s, ..text }, p.muted);
                }
                if usable {
                    if clicked {
                        reached.push((r, hit));
                    }
                    // Lo que queda debajo del aviso no se pulsa
                    hits.extend(reached.into_iter().filter(|(r, _)| r.top < view.bottom).map(|(r, hit)| {
                        (Rect { bottom: r.bottom.min(view.bottom), ..r }, hit)
                    }));
                }
            }
        });
        if self.noticed() {
            self.draw_notice(boxed(left, h - foot, right - left, foot - 12.0 * s), &p, on_accent, &mut hits);
        }
        hits
    }

    /// Lo que se toca, a la derecha de la fila. Devuelve dónde empieza.
    #[allow(clippy::too_many_arguments)]
    fn draw_control(
        &self, i: usize, row: &Row, r: &Rect, strength: f32, p: &Palette, card: Color, on_accent: Color, hits: &mut Vec<(Rect, Hit)>,
    ) -> f32 {
        let s = self.s;
        let (end, middle) = (r.right - 16.0 * s, (r.top + r.bottom) / 2.0);
        let area = |w: f32, h: f32| boxed((end - w).round(), (middle - h / 2.0).round(), w.round(), h.round());
        match row.kind {
            Kind::Switch | Kind::Startup => {
                let on = self.on(row);
                let t = self.slides.get(row.key).copied().unwrap_or(on as u8 as f32);
                let b = area(40.0 * s, 20.0 * s);
                self.card(b, 10.0, card, fade(p.muted, strength));
                if t > 0.0 {
                    self.pill(b, 10.0, fade(p.accent, strength * t));
                }
                let side = 12.0 * s;
                let knob = boxed(b.left + 4.0 * s + t * 20.0 * s, b.top + 4.0 * s, side, side);
                self.pill(knob, 6.0, fade(if on { on_accent } else { p.muted }, strength));
                b.left
            }
            Kind::Choice(list) => {
                let now = self.config.value(row.key);
                let wide: Vec<f32> = list.iter().map(|v| self.painter.width(&HSTRING::from(v.1), &self.fonts.middle).ceil() + 24.0 * s).collect();
                let b = area(wide.iter().sum::<f32>() + 6.0 * s, CONTROL * s);
                self.pill(b, 8.0, fade(p.hover, strength));
                let mut x = b.left + 3.0 * s;
                for (n, (value, wide)) in list.iter().zip(wide).enumerate() {
                    let part = boxed(x, b.top + 3.0 * s, wide, b.bottom - b.top - 6.0 * s);
                    let (chosen, hit) = (value.0 == now, Hit::Value(i, n));
                    if chosen {
                        self.pill(part, 6.0, fade(p.accent, strength));
                    } else if self.hover == Some(hit) {
                        self.pill(part, 6.0, p.hover);
                    }
                    self.write(value.1, &self.fonts.middle, part, fade(if chosen { on_accent } else { p.text }, strength));
                    hits.push((Rect { top: b.top, bottom: b.bottom, ..part }, hit));
                    x += wide;
                }
                b.left
            }
            Kind::Preview => end,
            Kind::Restore => {
                let b = area(96.0 * s, CONTROL * s);
                self.pill(b, 8.0, p.hover);
                self.write("Restaurar", &self.fonts.middle, b, p.text);
                b.left
            }
            Kind::Color => {
                let b = area(104.0 * s, CONTROL * s);
                let hit = Hit::Row(i);
                self.pill(b, 8.0, p.hover);
                if self.hover == Some(hit) {
                    self.pill(b, 8.0, p.hover);
                }
                let chip = boxed(b.left + 7.0 * s, b.top + 7.0 * s, 16.0 * s, 16.0 * s);
                self.card(chip, 5.0, rgba(self.chosen(row.key), 1.0), p.muted);
                self.write("Elegir…", &self.fonts.middle, Rect { left: chip.right, ..b }, p.text);
                hits.push((b, hit));
                b.left
            }
            Kind::Palettes => {
                let (dot, gap) = (20.0 * s, 8.0 * s);
                let n = PaletteId::ALL.len() as f32;
                let b = area(n * dot + (n - 1.0) * gap, dot);
                for (k, id) in PaletteId::ALL.into_iter().enumerate() {
                    let c = boxed(b.left + k as f32 * (dot + gap), b.top, dot, dot);
                    let hit = Hit::Value(i, k);
                    let ring = match () {
                        _ if id == self.config.look.palette => Some(p.text),
                        _ if self.hover == Some(hit) => Some(p.muted),
                        _ => None,
                    };
                    if let Some(color) = ring {
                        let out = 3.0 * s;
                        let around = Rect { left: c.left - out, top: c.top - out, right: c.right + out, bottom: c.bottom + out };
                        self.card(around, 13.0, card, color);
                    }
                    let shown = self.sample(id);
                    self.card(c, 10.0, shown.back, p.muted);
                    let core = boxed(c.left + 6.0 * s, c.top + 6.0 * s, dot - 12.0 * s, dot - 12.0 * s);
                    self.pill(core, 4.0, shown.accent);
                    let half = gap / 2.0;
                    hits.push((Rect { left: c.left - half, right: c.right + half, top: r.top, bottom: r.bottom }, hit));
                }
                b.left
            }
            Kind::Screen | Kind::Place => {
                let (list, at) = self.values(row);
                let text = at.and_then(|at| list.get(at)).map_or("La elegida está desconectada", |v| &v.1);
                let wide = self.painter.width(&HSTRING::from(text), &self.fonts.middle).ceil() + 44.0 * s;
                let b = area(wide.min((r.right - r.left) * 0.6), CONTROL * s);
                let hit = Hit::Row(i);
                self.pill(b, 8.0, p.hover);
                if self.hover == Some(hit) {
                    self.pill(b, 8.0, p.hover);
                }
                self.write(text, &self.fonts.middle, Rect { left: b.left + 10.0 * s, right: b.right - 28.0 * s, ..b }, p.text);
                let (x, y, k) = (b.right - 16.0 * s, middle - 1.5 * s, 4.0 * s);
                self.painter.line(&[(x - k, y), (x, y + k), (x + k, y)], 1.4 * s, &Brush::new(p.muted));
                hits.push((b, hit));
                b.left
            }
        }
    }

    /// Los colores que daría esa paleta con el tema de ahora.
    fn sample(&self, id: PaletteId) -> Palette {
        let t = if self.config.theme.is_light() { 1.0 } else { 0.0 };
        let look = Appearance { palette: id, ..self.config.look };
        Palette::new(t, self.accent, true, &look, &self.system)
    }

    fn chosen(&self, key: &str) -> u32 {
        if key == "paleta_fondo" { self.config.look.back } else { self.config.look.accent }
    }

    /// Una isla en pequeño sobre unas franjas de colores, que enseñan lo que se transparenta.
    fn preview(&self, r: Rect) {
        let s = self.s;
        let p = self.sample(self.config.look.palette);
        let stage = Rect { left: r.left + 4.0 * s, top: r.top + 4.0 * s, right: r.right - 4.0 * s, bottom: r.bottom - 4.0 * s };
        let stripes = [0x3B5BDB, 0xE8590C, 0x2F9E44, 0xF1F3F5, 0x862E9C, 0x212529];
        let wide = (stage.right - stage.left) / stripes.len() as f32;
        for (i, color) in stripes.into_iter().enumerate() {
            let left = (stage.left + i as f32 * wide).floor();
            self.painter.fill(&Rect { left, right: (left + wide).ceil().min(stage.right), ..stage }, &Brush::new(rgba(color, 1.0)));
        }
        let middle = (r.left + r.right) / 2.0;
        let bar = boxed((middle - 120.0 * s).round(), (r.top + 11.0 * s).round(), (240.0 * s).round(), (38.0 * s).round());
        match &p.material {
            // Aquí no hay ventana transparente debajo: las franjas se mezclan al pintar
            Some(m) => self.painter.panel(&bar, 13.0 * s, &Skin { over: true, ..m.skin(s.round().max(1.0), false) }),
            None => self.card(bar, 13.0, p.back, p.line),
        }
        for i in 0..4 {
            let dot = boxed(bar.left + (14.0 + i as f32 * 30.0) * s, bar.top + 9.0 * s, 20.0 * s, 20.0 * s);
            self.pill(dot, 6.0, if i == 0 { p.accent } else { p.hover });
        }
        let time = Rect { left: bar.right - 92.0 * s, right: bar.right - 12.0 * s, ..bar };
        self.write("12:00", &self.fonts.strong, time, p.text);
        self.write("mar 5", &self.fonts.small, Rect { left: time.left + 42.0 * s, ..time }, p.muted);
    }

    fn draw_notice(&self, r: Rect, p: &Palette, on_accent: Color, hits: &mut Vec<(Rect, Hit)>) {
        let s = self.s;
        let text = if self.failed { "No se ha podido hacer el cambio. Prueba otra vez." } else { "BetterTask está cerrada. Los cambios se verán al abrirla." };
        let b = boxed(r.right - 76.0 * s, r.top + 5.0 * s, 76.0 * s, CONTROL * s);
        self.write(text, &self.fonts.small, Rect { right: if self.bar { r.right } else { b.left - 12.0 * s }, ..r }, p.text);
        if !self.bar {
            self.ring(b, 8.0, Hit::OpenBar, p.text);
            self.pill(b, 8.0, p.accent);
            if self.hover == Some(Hit::OpenBar) {
                self.pill(b, 8.0, fade(on_accent, 0.12));
            }
            self.write("Abrir", &self.fonts.middle, b, on_accent);
            hits.push((b, Hit::OpenBar));
        }
    }

    // ---- Opciones

    /// Lo que se puede elegir en una fila con menú y cuál está elegido, si está.
    fn values(&self, row: &Row) -> (Vec<(String, String)>, Option<usize>) {
        let now = self.config.value(row.key);
        if row.kind == Kind::Place {
            let places = rows::places(row.key, &self.config);
            let at = rows::place_at(&places, &now);
            return (places, Some(at));
        }
        let every = screens::monitors();
        let names = screens::names(&every);
        let list: Vec<_> = std::iter::once(("todas".to_string(), "Todas las pantallas".to_string()))
            .chain(every.into_iter().map(|s| s.key).zip(names))
            .collect();
        let at = list.iter().position(|v| v.0.eq_ignore_ascii_case(&now));
        (list, at)
    }

    fn set(&mut self, key: &str, value: &str) {
        self.send(&format!("{key}={value}"));
    }

    /// Manda uno o varios cambios, escritos como en el .ini.
    fn send(&mut self, lines: &str) {
        let focused = self.focused_key();
        self.failed = !super::change(&mut self.config, lines);
        self.look();
        self.style();
        self.settle(focused);
    }

    /// La opción que tiene el foco, si lo tiene una fila.
    fn focused_key(&self) -> Option<&'static str> {
        match self.focus {
            Hit::Row(i) => self.rows().get(i).map(|r| r.key),
            _ => None,
        }
    }

    /// Tras cambiar los ajustes pueden verse otras filas: el foco sigue en su opción y lo que
    /// se señalaba antes deja de valer hasta que se pinte.
    fn settle(&mut self, focused: Option<&'static str>) {
        if let Hit::Row(i) = self.focus {
            let kept = rows::keep_focus(&self.rows(), &self.config, focused, i);
            self.focus = kept.map_or(Hit::Section(self.section), Hit::Row);
        }
        self.hits.clear();
        (self.hover, self.pressed) = (None, None);
        self.scroll_to(self.scroll);
    }

    fn flip(&mut self, row: &'static Row) {
        let was = self.on(row);
        if row.kind == Kind::Startup {
            // Antes de dejar de arrancar se devuelve Win+E; si no se puede, se sigue arrancando
            if !was || wine::release() {
                startup::set(!was);
            }
            // Win+E en 26H2 solo vale arrancando con Windows
            self.startup = startup::enabled();
            self.failed = self.startup == was;
            // Según lo que de verdad haya quedado
            let c = Config::load();
            if !self.startup {
                wine::release();
            } else if c.files && c.win_e && c.win_e26 {
                wine::claim();
            }
        } else {
            self.set(row.key, if was { "no" } else { "si" });
        }
        if self.on(row) != was && !self.calm {
            self.slides.insert(row.key, was as u8 as f32);
            self.ticked = Instant::now();
            unsafe {
                SetTimer(Some(self.hwnd), T_STEP, 10, None);
            }
        }
        self.redraw();
    }

    /// Un paso de los interruptores que se están moviendo.
    fn step(&mut self) {
        let by = self.ticked.elapsed().as_secs_f32() / SLIDE;
        self.ticked = Instant::now();
        let goals: HashMap<_, _> = self.rows().into_iter().map(|r| (r.key, self.on(r) as u8 as f32)).collect();
        self.slides.retain(|key, t| {
            let Some(goal) = goals.get(key) else { return false };
            *t += (goal - *t).clamp(-by, by);
            t != goal
        });
        if self.slides.is_empty() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), T_STEP);
            }
        }
        self.redraw();
    }

    /// Si la barra está abierta. Al cerrarse o abrirse cambia el aviso.
    fn look(&mut self) {
        let bar = super::bar().is_some();
        if bar != self.bar {
            self.bar = bar;
            if self.focus == Hit::OpenBar {
                self.focus = Hit::Section(self.section);
            }
            self.scroll_to(self.scroll);
        }
    }

    /// Lo que haya cambiado mientras la ventana no se usaba.
    fn reload(&mut self) {
        let focused = self.focused_key();
        let config = Config::load();
        // Activar la ventana con un clic no debe perder lo que se señala
        let changed = config != self.config;
        self.config = config;
        (self.system, self.accent) = (System::read(), accent());
        self.startup = startup::enabled();
        self.look();
        self.style();
        if changed {
            self.settle(focused);
        }
        self.redraw();
    }

    fn style(&self) {
        let light = self.config.theme.is_light();
        let dark = BOOL::from(!light);
        unsafe {
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const _, 4);
        }
        style_menus(light);
    }

    fn scale(&mut self, dpi: u32) {
        let s = dpi.max(96) as f32 / 96.0;
        self.painter.forget_text();
        if let Ok(f) = fonts(&self.painter, s) {
            (self.fonts, self.s) = (f, s);
        }
        self.redraw();
    }

    // ---- Ratón y teclado

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().find(|(r, _)| inside(r, x, y)).map(|h| h.1)
    }

    fn point(&mut self, hit: Option<Hit>) {
        if hit != self.hover {
            self.hover = hit;
            self.redraw();
        }
    }

    fn go(&mut self, section: usize) {
        self.section = section;
        self.slides.clear();
        // Las zonas son de las filas de antes: hasta que se pinte no hay nada que pulsar
        self.hits.clear();
        (self.hover, self.pressed) = (None, None);
        self.scroll_to(0.0);
    }

    /// Hace lo que toca al pulsar. Lo que abre un menú se devuelve: no puede abrirse desde aquí.
    fn act(&mut self, hit: Hit) -> Option<usize> {
        match hit {
            Hit::Section(i) => self.go(i),
            Hit::Value(i, n) => {
                let row = *self.rows().get(i)?;
                if row.kind == Kind::Palettes {
                    let id = *PaletteId::ALL.get(n)?;
                    if id != self.config.look.palette {
                        self.set(row.key, id.key());
                    }
                }
                if let Kind::Choice(list) = row.kind {
                    if list[n].0 != self.config.value(row.key) {
                        self.set(row.key, list[n].0);
                    }
                }
            }
            Hit::Row(i) => {
                // Lo apagado no se cambia, ni con el teclado
                let row = *self.rows().get(i).filter(|r| r.usable(&self.config))?;
                match row.kind {
                    Kind::Switch | Kind::Startup => self.flip(row),
                    Kind::Choice(_) | Kind::Palettes => self.turn(i, 1, true),
                    Kind::Screen | Kind::Place | Kind::Color => return Some(i),
                    Kind::Restore => self.send(rows::DEFAULT_LOOK),
                    Kind::Preview => {}
                }
            }
            Hit::OpenBar => {
                if let Ok(exe) = std::env::current_exe() {
                    guard::detached(&exe, &[]);
                }
            }
        }
        None
    }

    /// Pasa al valor de al lado; con `round`, del último al primero.
    fn turn(&mut self, i: usize, by: isize, round: bool) {
        // Lo apagado no se cambia, tampoco con las flechas
        let Some(&row) = self.rows().get(i).filter(|r| r.usable(&self.config)) else { return };
        let n = match row.kind {
            Kind::Choice(list) => list.len(),
            Kind::Palettes => PaletteId::ALL.len(),
            _ => return,
        } as isize;
        let value = |at: usize| match row.kind {
            Kind::Choice(list) => list[at].0,
            _ => PaletteId::ALL[at].key(),
        };
        let now = self.config.value(row.key);
        let at = (0..n as usize).position(|k| value(k) == now).unwrap_or(0) as isize + by;
        let at = if round { at.rem_euclid(n) } else { at.clamp(0, n - 1) };
        if value(at as usize) != now {
            self.set(row.key, value(at as usize));
        }
    }

    /// Lo que se recorre con Tab: el apartado, sus opciones y el aviso.
    fn stops(&self) -> Vec<Hit> {
        let usable = self.rows().into_iter().enumerate().filter(|(_, r)| r.usable(&self.config) && r.kind != Kind::Preview);
        let usable = usable.map(|(i, _)| Hit::Row(i));
        let open = (!self.bar).then_some(Hit::OpenBar);
        std::iter::once(Hit::Section(self.section)).chain(usable).chain(open).collect()
    }

    /// Devuelve si la tecla era para la ventana, y la fila de la que hay que abrir el menú.
    fn key(&mut self, key: VIRTUAL_KEY, shift: bool) -> (bool, Option<usize>) {
        let step: isize = match key {
            VK_TAB if shift => -1,
            VK_TAB => 1,
            VK_UP => -1,
            VK_DOWN => 1,
            _ => 0,
        };
        let mut menu = None;
        match (key, self.focus) {
            // En los apartados, las flechas cambian de apartado
            (VK_UP | VK_DOWN, Hit::Section(i)) => {
                let i = (i as isize + step).clamp(0, SECTIONS.len() as isize - 1) as usize;
                self.go(i);
                self.focus = Hit::Section(i);
            }
            (VK_RIGHT, Hit::Section(_)) => self.focus = self.stops().get(1).copied().unwrap_or(self.focus),
            (VK_TAB | VK_UP | VK_DOWN, _) => {
                let stops = self.stops();
                let at = stops.iter().position(|h| *h == self.focus).unwrap_or(0) as isize;
                // La primera tecla solo enseña dónde está el foco
                let by = if self.keys { step } else { 0 };
                self.focus = stops[(at + by).rem_euclid(stops.len() as isize) as usize];
            }
            (VK_LEFT | VK_RIGHT, Hit::Row(i)) => self.turn(i, if key == VK_LEFT { -1 } else { 1 }, false),
            (VK_SPACE | VK_RETURN, hit) => menu = self.act(hit),
            _ => return (false, None),
        }
        self.keys = true;
        if let Hit::Row(i) = self.focus {
            // Que se vea entera
            let (top, tall) = ((HEAD + i as f32 * (ROW + GAP)) * self.s, ROW * self.s);
            let foot = if self.noticed() { NOTICE * self.s } else { 0.0 };
            let room = self.client().1 - foot - 8.0 * self.s;
            let y = self.scroll.min(top - 8.0 * self.s).max(top + tall - room);
            self.scroll_to(y);
        }
        self.redraw();
        (true, menu)
    }
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Nada si ya se está usando: un mensaje ha llegado dentro de otro.
fn with<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

/// Abre el cuadro de colores de Windows para esa fila y guarda el elegido. Como el menú, sin
/// `App` cogida.
unsafe fn open_colors(hwnd: HWND, key: &'static str, now: u32) {
    // Windows los quiere como 0x00BBGGRR
    let swap = |c: u32| ((c & 0xff) << 16) | (c & 0xff00) | ((c >> 16) & 0xff);
    let mut custom = [COLORREF(0x00FF_FFFF); 16];
    let mut dialog = CHOOSECOLORW {
        lStructSize: size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: hwnd,
        rgbResult: COLORREF(swap(now)),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN | CC_ANYCOLOR,
        ..Default::default()
    };
    if ChooseColorW(&mut dialog).as_bool() {
        let chosen = swap(dialog.rgbResult.0);
        if chosen != now {
            with(|a| a.set(key, &format!("#{chosen:06x}")));
        }
        return;
    }
    // Cancelar no da error; no poder abrirlo, sí
    let error = CommDlgExtendedError();
    if error.0 != 0 {
        util::log(&format!("configuración, cuadro de colores: error 0x{:04x}", error.0));
        with(|a| {
            a.failed = true;
            a.redraw();
        });
    }
}

/// Abre el menú de una fila y guarda lo elegido. Va sin `App` cogida: mientras está abierto
/// siguen llegando mensajes.
unsafe fn open_menu(hwnd: HWND, i: usize) {
    let color = with(|a| {
        let row = a.rows().get(i).copied()?;
        (row.kind == Kind::Color).then(|| (row.key, a.chosen(row.key)))
    });
    if let Some((key, now)) = color.flatten() {
        return open_colors(hwnd, key, now);
    }
    let Some((list, at, place, key)) = with(|a| {
        let row = a.rows().get(i).copied()?;
        let place = a.hits.iter().find(|h| h.1 == Hit::Row(i)).map(|h| h.0);
        let (list, at) = a.values(row);
        Some((list, at, place, row.key))
    }).flatten() else {
        return;
    };
    let (Some(place), Ok(menu)) = (place, CreatePopupMenu()) else { return };
    for (n, (_, text)) in list.iter().enumerate() {
        let flags = if Some(n) == at { MF_STRING | MF_CHECKED } else { MF_STRING };
        let _ = AppendMenuW(menu, flags, n + 1, &HSTRING::from(text.replace('&', "&&")));
    }
    let mut corner = POINT { x: place.right as i32, y: place.bottom as i32 + 4 };
    let _ = ClientToScreen(hwnd, &mut corner);
    let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTALIGN, corner.x, corner.y, None, hwnd, None).0;
    let _ = DestroyMenu(menu);
    if let Some((value, _)) = (chosen > 0).then(|| &list[chosen as usize - 1]) {
        if at != Some(chosen as usize - 1) {
            with(|a| a.set(key, value));
        }
    }
}

extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let used = unsafe { handle(hwnd, msg, wp, lp) };
    used.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) })
}

/// Nada si el mensaje es para Windows.
unsafe fn handle(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let at = || ((lp.0 & 0xffff) as i16 as f32, (lp.0 >> 16 & 0xffff) as i16 as f32);
    match msg {
        WM_ERASEBKGND => return Some(LRESULT(1)),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            with(|a| a.paint(dc));
            let _ = EndPaint(hwnd, &ps);
        }
        WM_SIZE => {
            with(|a| a.scroll_to(a.scroll));
        }
        WM_DPICHANGED => {
            let r = *(lp.0 as *const RECT);
            with(|a| a.scale((wp.0 & 0xffff) as u32));
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        WM_GETMINMAXINFO => {
            let k = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
            (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: (LEAST.0 * k) as i32, y: (LEAST.1 * k) as i32 };
        }
        WM_ACTIVATE => {
            if wp.0 & 0xffff != WA_INACTIVE as usize {
                with(App::reload);
                SetTimer(Some(hwnd), T_LOOK, LOOK_MS, None);
            } else {
                let _ = KillTimer(Some(hwnd), T_LOOK);
            }
            return None;
        }
        WM_TIMER if wp.0 == T_STEP => {
            with(App::step);
        }
        WM_TIMER if wp.0 == T_LOOK => {
            with(App::look);
        }
        // Windows no siempre avisa de los colores con el mismo mensaje
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED => {
            with(|a| {
                (a.system, a.accent) = (System::read(), accent());
                a.style();
                a.redraw();
            });
            return None;
        }
        WM_MOUSEMOVE => {
            let (x, y) = at();
            with(|a| {
                a.point(a.hit(x, y));
                if !a.tracking {
                    let mut track =
                        TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    a.tracking = TrackMouseEvent(&mut track).is_ok();
                }
            });
        }
        WM_MOUSELEAVE => {
            with(|a| {
                a.tracking = false;
                a.point(None);
            });
        }
        WM_LBUTTONDOWN => {
            let (x, y) = at();
            with(|a| {
                a.pressed = a.hit(x, y);
                a.keys = false;
                a.redraw();
            });
            SetCapture(hwnd);
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            let (x, y) = at();
            let menu = with(|a| {
                let hit = a.pressed.take().filter(|h| a.hit(x, y) == Some(*h))?;
                a.focus = if let Hit::Value(i, _) = hit { Hit::Row(i) } else { hit };
                a.act(hit)
            });
            if let Some(i) = menu.flatten() {
                open_menu(hwnd, i);
            }
        }
        WM_MOUSEWHEEL => {
            let turns = (wp.0 >> 16) as u16 as i16 as f32 / WHEEL_DELTA as f32;
            with(|a| a.scroll_to(a.scroll - turns * ROW * a.s));
        }
        WM_KEYDOWN => {
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let (used, menu) = with(|a| a.key(VIRTUAL_KEY(wp.0 as u16), shift)).unwrap_or_default();
            if let Some(i) = menu {
                open_menu(hwnd, i);
            }
            if !used {
                return None;
            }
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return None,
    }
    Some(LRESULT(0))
}

/// Si Windows tiene quitadas las animaciones.
fn calm() -> bool {
    let mut on = BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    !on.as_bool()
}

/// Centrada en la pantalla del ratón, sin pasar de lo que cabe.
unsafe fn place(hwnd: HWND) {
    let mut mouse = POINT::default();
    let _ = GetCursorPos(&mut mouse);
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !GetMonitorInfoW(MonitorFromPoint(mouse, MONITOR_DEFAULTTOPRIMARY), &mut info).as_bool() {
        return;
    }
    let area = info.rcWork;
    // Primero a esa pantalla, que puede tener otra escala
    let _ = SetWindowPos(hwnd, None, area.left, area.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    let dpi = GetDpiForWindow(hwnd).max(96);
    let k = dpi as f32 / 96.0;
    let mut r = RECT { left: 0, top: 0, right: (SIZE.0 * k) as i32, bottom: (SIZE.1 * k) as i32 };
    let _ = AdjustWindowRectExForDpi(&mut r, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0), dpi);
    let (w, h) = ((r.right - r.left).min(area.right - area.left), (r.bottom - r.top).min(area.bottom - area.top));
    let (x, y) = ((area.left + area.right - w) / 2, (area.top + area.bottom - h) / 2);
    let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
}

pub fn run() -> Result<()> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class_name = HSTRING::from(super::CLASS_NAME);
        let icon = LoadIconW(Some(instance), PCWSTR(1 as *const u16)).unwrap_or_default();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: icon,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0), &class_name, &HSTRING::from(super::TITLE), WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, CW_USEDEFAULT, 800, 560, None, None,
            Some(instance), None,
        )?;
        place(hwnd);
        let s = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        let painter = Painter::new()?;
        let app = App {
            hwnd, s, fonts: fonts(&painter, s)?, painter, surface: None, config: Config::load(), system: System::read(), accent: accent(),
            startup: startup::enabled(),
            bar: super::bar().is_some(), failed: false, section: 0, scroll: 0.0, hits: Vec::new(), hover: None, pressed: None,
            focus: Hit::Section(0), keys: false, tracking: false, slides: HashMap::new(), ticked: Instant::now(), calm: calm(),
        };
        app.style();
        APP.set(Some(app));
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            DispatchMessageW(&msg);
        }
        APP.set(None);
    }
    Ok(())
}
