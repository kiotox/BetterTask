//! Dónde va cada cosa y cómo se pinta. Las medidas están en puntos; `s` las pasa a píxeles.
//!
//! Se pinta solo la zona que ha cambiado: el recorte del pintor descarta el resto, y aquí se
//! evita además preparar lo que no se va a ver.

use std::path::Path;

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Graphics::DirectWrite::*;

use super::app::{App, Field, Hit, Loc, Note, Row};
use super::files::{Want, What};
use super::icons::{mix, rgb, Glyph, FOLDER, PAGE, PLAIN};
use super::order::{kind_name, By, View};
use super::shell;
use crate::comun::paint::{Bitmap, Brush, Color, Painter, Rect};

pub const TABS: f32 = 44.0;
const ROAD: f32 = 48.0;
const TOOLS: f32 = 46.0;
const HEADS: f32 = 30.0;
const FOOT: f32 = 28.0;
const NAV: f32 = 36.0;
const PANE: f32 = 280.0;
/// Por debajo de este ancho, el lateral se queda en iconos.
const NARROW: f32 = 720.0;
/// Donde sale el aviso, por encima del pie.
const NOTE: f32 = 100.0;

pub struct Fonts {
    pub text: IDWriteTextFormat,
    pub strong: IDWriteTextFormat,
    pub small: IDWriteTextFormat,
    pub small_strong: IDWriteTextFormat,
    pub right: IDWriteTextFormat,
    pub head: IDWriteTextFormat,
    /// Nombres bajo los iconos, en dos líneas.
    pub name: IDWriteTextFormat,
    pub tag: IDWriteTextFormat,
    pub middle: IDWriteTextFormat,
    /// Varias líneas, desde arriba.
    pub wrap: IDWriteTextFormat,
    pub wrap_strong: IDWriteTextFormat,
}

pub fn fonts(painter: &Painter, s: f32) -> Result<Fonts> {
    let make = |family: PCWSTR, size: f32, weight, align| unsafe {
        let f = painter.dwrite().CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size * s, w!(""))?;
        f.SetTextAlignment(align)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        let sign = painter.dwrite().CreateEllipsisTrimmingSign(&f)?;
        f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &sign)?;
        Result::Ok(f)
    };
    let several = |f: IDWriteTextFormat, line: f32| unsafe {
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
        f.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, line * s, line * 0.8 * s)?;
        Result::Ok(f)
    };
    let (text, small, display) = (w!("Segoe UI Variable Text"), w!("Segoe UI Variable Small"), w!("Segoe UI Variable Display"));
    let (normal, strong) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
    let (left, center, right) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_TRAILING);
    Ok(Fonts {
        text: make(text, 14.0, normal, left)?,
        strong: make(text, 14.0, strong, left)?,
        small: make(small, 12.0, normal, left)?,
        small_strong: make(small, 12.0, strong, left)?,
        right: make(small, 12.0, normal, right)?,
        head: make(display, 18.0, strong, left)?,
        name: several(make(text, 13.0, normal, center)?, 17.0)?,
        tag: make(small, 9.0, DWRITE_FONT_WEIGHT_BOLD, center)?,
        middle: make(text, 14.0, normal, center)?,
        wrap: several(make(small, 12.0, normal, left)?, 16.0)?,
        wrap_strong: several(make(text, 14.0, strong, left)?, 19.0)?,
    })
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub side: Color,
    pub main: Color,
    pub ink: Color,
    pub dim: Color,
    pub line: Color,
    pub hover: Color,
    pub chosen: Color,
    pub accent: Color,
    pub float: Color,
    pub float_ink: Color,
    pub light: f32,
}

impl Palette {
    /// `t` va de 0, oscuro, a 1, claro.
    pub fn at(t: f32) -> Self {
        let c = |dark, light| mix(rgb(dark), rgb(light), t);
        Self {
            side: c(0x16191f, 0xf4f7fb),
            main: c(0x1d2129, 0xffffff),
            ink: c(0xf1f4f8, 0x141a22),
            dim: c(0xa3afbf, 0x566273),
            line: c(0x2c323d, 0xdfe5ed),
            hover: c(0x282e39, 0xe8eef6),
            chosen: c(0x1f3b60, 0xd8e9ff),
            accent: c(0x5fb2ff, 0x0a64d8),
            float: c(0xf1f4f8, 0x1b2430),
            float_ink: c(0x10151c, 0xffffff),
            light: t,
        }
    }
}

pub fn fade(c: Color, a: f32) -> Color {
    Color { a: c.a * a.clamp(0.0, 1.0), ..c }
}

pub fn rect(left: f32, top: f32, right: f32, bottom: f32) -> Rect {
    Rect { left, top, right, bottom }
}

pub fn boxed(x: f32, y: f32, w: f32, h: f32) -> Rect {
    rect(x, y, x + w, y + h)
}

pub fn cut(a: &Rect, b: &Rect) -> Rect {
    rect(a.left.max(b.left), a.top.max(b.top), a.right.min(b.right), a.bottom.min(b.bottom))
}

pub fn inside(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// Con un hueco invisible donde se puede partir el nombre: antes de un punto, tras un guion o
/// una barra y de minúscula a mayúscula. Solo se nota si no cabe en una línea.
fn breakable(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 8);
    let mut last = ' ';
    for c in name.chars() {
        let part = matches!(last, '-' | '_' | '\\') || c == '.' && last != '.' || last.is_lowercase() && c.is_uppercase();
        if part && !out.is_empty() {
            out.push('\u{200B}');
        }
        out.push(c);
        last = c;
    }
    out
}

/// Sale deprisa y se pasa un poco antes de asentarse.
pub fn spring(t: f32) -> f32 {
    let u = t.clamp(0.0, 1.0) - 1.0;
    1.0 + 2.1 * u * u * u + 1.1 * u * u
}

fn tag_tint(kind: &str) -> u32 {
    match kind {
        "pdf" => 0xd13b32,
        "doc" | "docx" | "odt" | "rtf" => 0x2b6cd4,
        "xls" | "xlsx" | "ods" | "csv" => 0x1c8a4d,
        "ppt" | "pptx" | "odp" => 0xc8501e,
        "zip" | "rar" | "7z" | "tar" | "gz" | "iso" => 0xb57a10,
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" => 0xea5f32,
        "mp4" | "mkv" | "avi" | "mov" | "webm" => 0x8757e6,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "psd" | "heic" => 0xdd4a86,
        "rs" | "js" | "ts" | "py" | "c" | "cpp" | "cs" | "java" | "html" | "css" | "json" | "lua" => 0x0f8a7c,
        _ => 0x5b6b80,
    }
}

fn has_thumb(kind: &str) -> bool {
    matches!(kind, "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "heic" | "tif" | "tiff" | "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" | "pdf")
}

/// Cada uno lleva su propio icono, no el de su tipo.
fn has_icon(kind: &str) -> bool {
    matches!(kind, "exe" | "lnk" | "ico" | "msi" | "url" | "appref-ms" | "cur" | "scr")
}

/// Lo que se explica al dejar el ratón encima de un botón sin texto.
pub fn tip(hit: Hit) -> Option<&'static str> {
    Some(match hit {
        Hit::Back => "Atrás (Alt+Izquierda)",
        Hit::Ahead => "Adelante (Alt+Derecha)",
        Hit::Up => "Subir un nivel (Alt+Arriba)",
        Hit::Reload => "Actualizar (F5)",
        Hit::New => "Nuevo (Ctrl+Mayús+N, carpeta)",
        Hit::Cut => "Cortar (Ctrl+X)",
        Hit::Copy => "Copiar (Ctrl+C)",
        Hit::Paste => "Pegar (Ctrl+V)",
        Hit::Rename => "Cambiar nombre (F2)",
        Hit::Delete => "Eliminar (Supr)",
        Hit::Pin => "Anclar o desanclar del lateral",
        Hit::Sort => "Ordenar y agrupar",
        Hit::Views => "Ver (Ctrl+rueda)",
        Hit::Details => "Panel de detalles (Alt+Mayús+P)",
        Hit::Theme => "Claro u oscuro",
        Hit::NewTab => "Pestaña nueva (Ctrl+T)",
        Hit::QuickDetails => "Detalles",
        Hit::QuickIcons => "Iconos grandes",
        _ => return None,
    })
}

fn count(n: usize) -> String {
    if n == 1 { "1 elemento".into() } else { format!("{n} elementos") }
}

impl App {
    pub fn wide(&self) -> f32 {
        self.size.0 as f32
    }

    pub fn tall(&self) -> f32 {
        self.size.1 as f32
    }

    pub fn narrow(&self) -> bool {
        self.wide() < NARROW * self.s
    }

    pub fn side_width(&self) -> f32 {
        (if self.narrow() { 58.0 } else { 220.0 } * self.s).round()
    }

    fn top(&self) -> f32 {
        ((TABS + ROAD + TOOLS) * self.s).round()
    }

    pub fn pane_width(&self) -> f32 {
        let room = self.wide() - self.side_width();
        if self.prefs.details && room > 560.0 * self.s { (PANE * self.s).round() } else { 0.0 }
    }

    /// Con cabeceras de columna fijas encima.
    pub fn headed(&self) -> bool {
        self.shape.view == View::Details && !self.at_home()
    }

    /// Zona que se desplaza.
    pub fn view(&self) -> Rect {
        let top = self.top() + if self.headed() { (HEADS * self.s).round() } else { 0.0 };
        rect(self.side_width(), top, self.wide() - self.pane_width(), (self.tall() - FOOT * self.s).round())
    }

    pub fn side_area(&self) -> Rect {
        rect(0.0, self.top(), self.side_width(), self.tall())
    }

    pub fn pane_area(&self) -> Rect {
        rect(self.wide() - self.pane_width(), self.top(), self.wide(), self.view().bottom)
    }

    pub fn road_area(&self) -> Rect {
        rect(0.0, TABS * self.s, self.wide(), (TABS + ROAD) * self.s)
    }

    pub fn tools_area(&self) -> Rect {
        rect(0.0, (TABS + ROAD) * self.s, self.wide(), self.top())
    }

    pub fn foot_area(&self) -> Rect {
        rect(self.side_width(), self.view().bottom, self.wide(), self.tall())
    }

    pub fn note_area(&self) -> Rect {
        let v = self.view();
        Rect { top: v.bottom - NOTE * self.s, ..v }
    }

    /// El pulgar y su carril.
    pub fn rail(&self) -> Rect {
        let v = self.view();
        Rect { left: v.right - 14.0 * self.s, ..v }
    }

    pub fn pad(&self) -> f32 {
        (if self.at_home() { 20.0 } else { 10.0 } * self.s).round()
    }

    /// Una tarjeta anclada, dentro de lo que se desplaza.
    fn card(&self, i: usize) -> Rect {
        let (s, v, pad) = (self.s, self.view(), self.pad());
        let room = v.right - v.left - pad * 2.0;
        let gap = 12.0 * s;
        let slim = room < 560.0 * s;
        let (cols, h) = if slim { (((room + gap) / (134.0 * s + gap)).max(1.0) as usize, 118.0 * s) } else { (3, 84.0 * s) };
        let w = (room - gap * (cols - 1) as f32) / cols as f32;
        boxed(pad + (i % cols) as f32 * (w + gap), 48.0 * s + (i / cols) as f32 * (h + gap), w, h)
    }

    /// Dónde empiezan los archivos.
    pub fn first_line(&self) -> f32 {
        let s = self.s;
        match self.pins.len() {
            _ if !self.at_home() => (if self.headed() { 2.0 } else { 10.0 }) * s,
            0 => 130.0 * s,
            n => self.card(n - 1).bottom + 58.0 * s,
        }
    }

    /// Hasta dónde se puede bajar.
    pub fn most_scroll(&self) -> f32 {
        let v = self.view();
        (self.grid.tall + 24.0 * self.s - (v.bottom - v.top)).max(0.0).round()
    }

    /// Columnas de la vista de detalles que caben: cuál, su sitio entre las cuatro, izquierda y
    /// ancho. Medidas desde el borde de un elemento.
    pub fn columns(&self) -> Vec<(By, usize, f32, f32)> {
        let s = self.s;
        let of = |i: usize| self.prefs.columns[i] as f32 * s;
        let mut shown = vec![1, 2, 3];
        for drop in [2, 3, 1] {
            if 180.0 * s + shown.iter().map(|i| of(*i)).sum::<f32>() > self.grid.w {
                shown.retain(|i| *i != drop);
            }
        }
        let room = self.grid.w - shown.iter().map(|i| of(*i)).sum::<f32>();
        let first = if self.prefs.columns[0] == 0 { room } else { of(0).clamp(100.0 * s, room.max(100.0 * s)) };
        let mut x = first;
        let mut out = vec![(By::Name, 0, 0.0, first)];
        for i in shown {
            out.push(([By::Name, By::Date, By::Kind, By::Size][i], i, x, of(i)));
            x += of(i);
        }
        out
    }

    /// Las filas del lateral: destino y altura.
    pub fn navs(&self) -> Vec<(Hit, f32)> {
        let s = self.s;
        let gap = if self.narrow() { 13.0 } else { 30.0 };
        let mut y = 8.0;
        let mut out = vec![(Hit::Nav(0), y * s)];
        y += NAV + if self.pins.is_empty() { 0.0 } else { gap };
        for i in 0..self.pins.len() {
            out.push((Hit::Nav(i + 1), y * s));
            y += NAV;
        }
        y += 13.0;
        out.push((Hit::Pc, y * s));
        y += NAV;
        if !self.prefs.folded {
            for i in 0..self.drives.len() {
                out.push((Hit::Drive(i), y * s));
                y += NAV + if self.drives[i].room.is_some() && !self.narrow() { 6.0 } else { 0.0 };
            }
        }
        out.push((Hit::Net, y * s));
        out
    }

    /// La fila del lateral que corresponde a donde se está.
    pub fn here(&self) -> Hit {
        let path = match &self.tab().loc {
            Loc::Home => return Hit::Nav(0),
            Loc::Pc => return Hit::Pc,
            Loc::Net => return Hit::Net,
            Loc::Folder(p) => p,
        };
        let pin = self.pins.iter().enumerate().filter(|p| path.starts_with(p.1)).max_by_key(|p| p.1.as_os_str().len());
        if let Some((i, _)) = pin {
            return Hit::Nav(i + 1);
        }
        if shell::server_of(path).is_some() {
            return Hit::Net;
        }
        let drive = self.drives.iter().position(|d| path.starts_with(&d.path));
        drive.filter(|_| !self.prefs.folded).map_or(Hit::Pc, Hit::Drive)
    }

    pub fn side_most(&self) -> f32 {
        let last = self.navs().last().map_or(0.0, |n| n.1);
        (last + (NAV + 10.0) * self.s - (self.tall() - self.top())).max(0.0)
    }

    pub fn width(&self, text: &str, format: &IDWriteTextFormat) -> f32 {
        use windows::core::Interface;
        let mut kept = self.widths.borrow_mut();
        if kept.len() > 400 {
            kept.clear();
        }
        let key = (format.as_raw() as usize, text.to_string());
        *kept.entry(key).or_insert_with(|| self.painter.width(&HSTRING::from(text), format))
    }

    fn write(&self, text: &str, format: &IDWriteTextFormat, r: Rect, color: Color) {
        // Con posiciones enteras se reaprovecha el texto ya formado
        let (x, y) = (r.left.round(), r.top.round());
        let r = boxed(x, y, (r.right - r.left).round(), (r.bottom - r.top).round());
        if !self.painter.touches(&r) {
            return;
        }
        if let Err(e) = self.painter.write(&HSTRING::from(text), format, &r, &Brush::new(color)) {
            if cfg!(feature = "prueba") {
                super::prefs::log(&format!("texto: {e}"));
            }
        }
    }

    fn pill(&self, r: Rect, radius: f32, color: Color) {
        self.painter.pill(&r, radius * self.s, &Brush::new(color));
    }

    fn fill(&self, r: Rect, color: Color) {
        self.painter.fill(&r, &Brush::new(color));
    }

    fn hair(&self) -> f32 {
        self.s.round().max(1.0)
    }

    /// Imagen centrada en `at`, a su tamaño si cabe en `most` y si no reducida.
    fn stamp(&self, image: Option<Bitmap>, at: (f32, f32), most: (f32, f32), a: f32) {
        let Some(b) = image else { return };
        let (w, h) = b.size();
        let k = (most.0 / w).min(most.1 / h);
        // Un píxel de más por el redondeo no merece emborronarla
        let (w, h) = if k > 0.97 { (w, h) } else { (w * k, h * k) };
        self.painter.image(&b, &boxed((at.0 - w / 2.0).round(), (at.1 - h / 2.0).round(), w, h), a);
    }

    fn glyph(&self, g: Glyph, cx: f32, cy: f32, side: f32, color: Color) {
        let n = (side * self.s).round();
        if self.painter.touches(&boxed(cx - n / 2.0 - 1.0, cy - n / 2.0 - 1.0, n + 2.0, n + 2.0)) {
            self.stamp(self.icons.glyph(g, color, n), (cx, cy), (n, n), color.a);
        }
    }

    fn heat(&self, h: Hit) -> f32 {
        if self.drop == Some(h) { 1.0 } else { self.heat.get(&h).copied().unwrap_or(0.0) }
    }

    pub fn look(&self, path: &Path) -> (Glyph, u32) {
        self.places.iter().find(|p| p.path == path).map_or((Glyph::Folder, PLAIN), |p| (p.glyph, p.tint))
    }

    fn badge(&self, loc: &Loc) -> (Glyph, u32) {
        match loc {
            Loc::Home => (Glyph::Home, 0x2f7df6),
            Loc::Pc => (Glyph::Pc, 0x2b8fd9),
            Loc::Net => (Glyph::Net, 0x1f9d8b),
            Loc::Folder(p) if shell::server(p) => (Glyph::Pc, 0x1f9d8b),
            Loc::Folder(p) if self.drives.iter().any(|d| &d.path == p) => (Glyph::Disk, 0x6f8096),
            Loc::Folder(p) => self.look(p),
        }
    }

    /// Botón de icono con su fondo al pasar.
    fn button(&self, hits: &mut Vec<(Rect, Hit)>, hit: Hit, r: Rect, g: Glyph, side: f32, on: bool) {
        let p = &self.palette;
        let heat = if on { self.heat(hit) } else { 0.0 };
        if heat > 0.0 {
            self.pill(r, 7.0, fade(p.hover, heat));
        }
        let press = if self.down == Some(hit) { 0.88 } else { 1.0 };
        self.glyph(g, (r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, side * press, fade(p.ink, if on { 1.0 } else { 0.3 }));
        // También apagado: su explicación sigue valiendo
        hits.push((r, if on || tip(hit).is_some() { hit } else { Hit::Nothing }));
    }

    /// Pinta lo que cae en el recorte y devuelve dónde está cada cosa de la ventana entera, lo
    /// de encima al final.
    pub fn draw(&self) -> Vec<(Rect, Hit)> {
        let p = &self.palette;
        let mut hits = Vec::new();
        self.painter.clear(p.side);
        self.fill(rect(0.0, TABS * self.s, self.wide(), self.top()), p.main);
        self.fill(rect(self.side_width(), self.top(), self.wide(), self.tall()), p.main);
        self.draw_side(&mut hits);
        self.draw_view(&mut hits);
        if self.headed() {
            self.draw_heads(&mut hits);
        }
        if self.pane_width() > 0.0 {
            self.draw_pane(&mut hits);
        }
        self.draw_foot(&mut hits);
        self.draw_note(&mut hits);
        self.draw_road(&mut hits);
        self.draw_tools(&mut hits);
        self.draw_tabs(&mut hits);
        self.draw_tip(&hits);
        hits
    }

    fn draw_tabs(&self, hits: &mut Vec<(Rect, Hit)>) {
        let (s, p) = (self.s, &self.palette);
        let controls = 46.0 * s;
        let right = self.wide() - controls * 4.0;
        let (top, bottom) = (8.0 * s, TABS * s);
        let n = self.tabs.len() as f32;
        let w = ((right - 52.0 * s) / n).clamp(40.0 * s, 210.0 * s);
        let mut x = 8.0 * s;
        for (i, tab) in self.tabs.iter().enumerate() {
            let grow = spring(tab.age / 0.2);
            let (on, lift) = (i == self.cur, (1.0 - grow) * 24.0 * s);
            let r = rect(x, top + lift, x + w - 2.0 * s, bottom);
            let back = if on { p.main } else { fade(p.hover, self.heat(Hit::Tab(i))) };
            // Más larga por abajo para que ahí no se vean las esquinas
            self.painter.within(&rect(r.left, 0.0, r.right, bottom), || self.pill(Rect { bottom: bottom + 12.0 * s, ..r }, 9.0, back));
            hits.push((r, Hit::Tab(i)));
            let cy = (r.top + bottom) / 2.0;
            let (g, tint) = self.badge(&tab.loc);
            self.glyph(g, r.left + 20.0 * s, cy, 17.0, self.tone(tint));
            let close = self.tabs.len() > 1 && w > 70.0 * s;
            let end = r.right - if close { 30.0 * s } else { 8.0 * s };
            self.write(&self.title(&tab.loc), &self.fonts.text, rect(r.left + 36.0 * s, r.top, end, bottom), if on { p.ink } else { p.dim });
            if close {
                self.button(hits, Hit::Shut(i), boxed(r.right - 29.0 * s, cy - 12.0 * s, 24.0 * s, 24.0 * s), Glyph::Cross, 13.0, true);
            }
            x += w;
        }
        self.button(hits, Hit::NewTab, boxed(x + 2.0 * s, 9.0 * s, 32.0 * s, 32.0 * s), Glyph::Plus, 17.0, true);
        let full = if self.maximized { Glyph::Restore } else { Glyph::Max };
        for (i, (hit, g)) in [(Hit::Theme, Glyph::Sun), (Hit::Min, Glyph::Min), (Hit::Max, full), (Hit::Close, Glyph::Cross)].into_iter().enumerate() {
            let r = boxed(right + controls * i as f32, 0.0, controls, 36.0 * s);
            let heat = self.heat(hit);
            let close = hit == Hit::Close;
            self.fill(r, fade(if close { rgb(0xc42b1c) } else { p.hover }, heat));
            let ink = if close { mix(p.ink, rgb(0xffffff), heat) } else { p.ink };
            self.glyph(g, (r.left + r.right) / 2.0, r.bottom / 2.0, 17.0, ink);
            hits.push((r, hit));
        }
    }

    /// Color de un icono de trazo, más claro sobre fondo oscuro.
    fn tone(&self, tint: u32) -> Color {
        let tint = if tint == PLAIN { mix(rgb(0xf2b73a), rgb(0xb97c00), self.palette.light) } else { rgb(tint) };
        mix(mix(tint, rgb(0xffffff), 0.3), tint, self.palette.light)
    }

    /// Texto que se está escribiendo, con su cursor y su selección.
    fn draw_edit(&self, field: Field, r: Rect, format: &IDWriteTextFormat, ink: Color) {
        if !self.painter.touches(&r) {
            return;
        }
        let s = self.s;
        let edit = self.edit(field);
        let at = |i: usize| self.width(&edit.before(i), format);
        let room = r.right - r.left - 2.0 * s;
        // Si no cabe, se ve la parte del cursor
        let shift = if self.focus == field { (at(edit.caret) - room).max(0.0) } else { 0.0 };
        let mid = (r.top + r.bottom) / 2.0;
        self.painter.within(&r, || {
            if self.focus == field {
                let (a, b) = edit.range();
                if a != b {
                    let r = rect(r.left + at(a) - shift, mid - 10.0 * s, r.left + at(b) - shift, mid + 10.0 * s);
                    self.pill(r, 2.0, fade(self.palette.accent, 0.35));
                }
            }
            self.write(&edit.text(), format, rect(r.left - shift, r.top, r.left - shift + at(edit.len()) + 40.0 * s, r.bottom), ink);
            if self.focus == field && self.blink {
                let x = (r.left + at(edit.caret) - shift).round();
                self.fill(rect(x, mid - 9.0 * s, x + self.hair(), mid + 9.0 * s), ink);
            }
        });
    }

    /// Letra que hay en `x` de un campo.
    pub fn letter(&self, field: Field, r: &Rect, x: f32) -> usize {
        let edit = self.edit(field);
        let at = |i: usize| self.width(&edit.before(i), &self.fonts.text);
        let shift = (at(edit.caret) - (r.right - r.left - 2.0 * self.s)).max(0.0);
        (0..=edit.len()).min_by(|a, b| (at(*a) - shift - (x - r.left)).abs().total_cmp(&(at(*b) - shift - (x - r.left)).abs())).unwrap_or(0)
    }

    /// Ir y venir, la dirección y la búsqueda.
    fn draw_road(&self, hits: &mut Vec<(Rect, Hit)>) {
        let (s, p) = (self.s, &self.palette);
        let top = TABS * s;
        let tab = self.tab();
        let mut x = 8.0 * s;
        let mut buttons = vec![(Hit::Back, Glyph::Left, !tab.back.is_empty())];
        if !self.narrow() {
            buttons.push((Hit::Ahead, Glyph::Right, !tab.ahead.is_empty()));
        }
        buttons.push((Hit::Up, Glyph::Up, tab.loc != Loc::Home));
        buttons.push((Hit::Reload, Glyph::Reload, true));
        for (hit, g, on) in buttons {
            self.button(hits, hit, boxed(x, top + 6.0 * s, 36.0 * s, 36.0 * s), g, 18.0, on);
            x += 38.0 * s;
        }
        let right = self.wide() - 10.0 * s;
        let find = rect(right - self.find_width, top + 7.0 * s, right, top + 41.0 * s);
        if self.focus == Field::Find {
            self.pill(find, 7.0, p.accent);
        }
        let edge = if self.focus == Field::Find { 2.0 * s } else { 0.0 };
        self.pill(rect(find.left + edge, find.top + edge, find.right - edge, find.bottom - edge), 7.0 - edge / s, p.side);
        self.glyph(Glyph::Find, find.left + 18.0 * s, top + 24.0 * s, 16.0, p.dim);
        let area = rect(find.left + 34.0 * s, find.top, find.right - 10.0 * s, find.bottom);
        if area.right - area.left > 20.0 * s {
            if self.find.is_empty() {
                self.write(&format!("Buscar en {}", self.title(&tab.loc)), &self.fonts.text, area, p.dim);
            }
            self.draw_edit(Field::Find, area, &self.fonts.text, p.ink);
        }
        hits.push((find, Hit::Find));

        let path = rect(x + 6.0 * s, top + 7.0 * s, find.left - 8.0 * s, top + 41.0 * s);
        hits.push((path, Hit::Path));
        if self.focus == Field::Path {
            self.pill(path, 7.0, p.accent);
            self.pill(rect(path.left + 2.0 * s, path.top + 2.0 * s, path.right - 2.0 * s, path.bottom - 2.0 * s), 5.0, p.side);
            self.draw_edit(Field::Path, rect(path.left + 10.0 * s, path.top, path.right - 10.0 * s, path.bottom), &self.fonts.text, p.ink);
            return;
        }
        self.pill(path, 7.0, p.side);
        let (g, tint) = self.badge(&tab.loc);
        self.glyph(g, path.left + 18.0 * s, top + 24.0 * s, 17.0, self.tone(tint));
        // De la carpeta hacia atrás, las que quepan
        let trail = self.trail();
        let width = |t: &str, last: bool| self.width(t, if last { &self.fonts.strong } else { &self.fonts.text }) + 14.0 * s;
        let last = trail.len() - 1;
        let start = path.left + 34.0 * s;
        let mut room = path.right - start;
        let mut first = last;
        for (i, t) in trail.iter().enumerate().rev() {
            room -= width(&t.0, i == last) + 14.0 * s;
            if room < 0.0 && i < last {
                break;
            }
            first = i;
        }
        let mut x = start;
        self.painter.within(&path, || {
            for (i, t) in trail.iter().enumerate().skip(first) {
                if i > first {
                    self.glyph(Glyph::Shut, x + 7.0 * s, (path.top + path.bottom) / 2.0, 14.0, p.dim);
                    x += 14.0 * s;
                }
                let r = rect(x, path.top + 3.0 * s, (x + width(&t.0, i == last)).min(path.right), path.bottom - 3.0 * s);
                self.pill(r, 5.0, fade(p.hover, self.heat(Hit::Crumb(i))));
                self.write(&t.0, if i == last { &self.fonts.strong } else { &self.fonts.text }, rect(r.left + 7.0 * s, r.top, r.right + 2.0 * s, r.bottom), p.ink);
                hits.push((r, Hit::Crumb(i)));
                x = r.right;
            }
        });
    }

    /// La barra de órdenes.
    fn draw_tools(&self, hits: &mut Vec<(Rect, Hit)>) {
        let (s, p) = (self.s, &self.palette);
        let area = self.tools_area();
        self.fill(Rect { bottom: area.top + self.hair(), ..area }, p.line);
        self.fill(Rect { top: area.bottom - self.hair(), ..area }, p.line);
        if !self.painter.touches(&area) && !hits.is_empty() && self.tools_kept(hits) {
            return;
        }
        let words = self.wide() > 860.0 * s;
        let (top, side) = (area.top + 5.0 * s, 36.0 * s);
        let named = |hits: &mut Vec<(Rect, Hit)>, x: f32, hit: Hit, g: Glyph, text: &str, more: bool, lit: bool| {
            let on = self.can(hit);
            let w = if words { self.width(text, &self.fonts.text) + if more { 62.0 } else { 46.0 } * s } else { side + if more { 14.0 * s } else { 0.0 } };
            let r = boxed(x, top, w, side);
            let ink = fade(p.ink, if on { 1.0 } else { 0.35 });
            if lit {
                self.pill(r, 7.0, p.hover);
            }
            if on {
                self.pill(r, 7.0, fade(p.hover, self.heat(hit)));
            }
            self.glyph(g, r.left + 18.0 * s, r.top + side / 2.0, 18.0, ink);
            if words {
                self.write(text, &self.fonts.text, rect(r.left + 34.0 * s, r.top, r.right, r.bottom), ink);
            }
            if more {
                self.glyph(Glyph::Open, r.right - 13.0 * s, r.top + side / 2.0 + s, 13.0, fade(p.dim, if on { 1.0 } else { 0.35 }));
            }
            hits.push((r, hit));
            r.right + 4.0 * s
        };
        let line = |x: f32| {
            self.fill(boxed((x + 4.0 * s).round(), top + 6.0 * s, self.hair(), side - 12.0 * s), p.line);
            x + 12.0 * s
        };
        let mut x = named(hits, 8.0 * s, Hit::New, Glyph::Plus, "Nuevo", true, false);
        x = line(x);
        for (hit, g) in [
            (Hit::Cut, Glyph::Scissors), (Hit::Copy, Glyph::Copy), (Hit::Paste, Glyph::Paste), (Hit::Rename, Glyph::Pencil), (Hit::Delete, Glyph::Bin), (Hit::Pin, Glyph::Pin),
        ] {
            self.button(hits, hit, boxed(x, top, side, side), g, 18.0, self.can(hit));
            x += if self.narrow() { 36.0 } else { 40.0 } * s;
        }
        x = line(x);
        x = named(hits, x, Hit::Sort, Glyph::Sort, "Ordenar", true, false);
        named(hits, x, Hit::Views, Glyph::Grid, "Ver", true, false);
        let w = if words { self.width("Detalles", &self.fonts.text) + 46.0 * s } else { side };
        named(hits, self.wide() - 10.0 * s - w, Hit::Details, Glyph::Panel, "Detalles", false, self.prefs.details);
    }

    /// Si esta zona no se pinta, sus botones siguen donde estaban.
    fn tools_kept(&self, hits: &mut Vec<(Rect, Hit)>) -> bool {
        let area = self.tools_area();
        let before = hits.len();
        hits.extend(self.hits.iter().filter(|h| h.0.top >= area.top && h.0.bottom <= area.bottom && h.0.top < area.bottom).copied());
        hits.len() > before
    }

    fn draw_side(&self, hits: &mut Vec<(Rect, Hit)>) {
        let (s, p) = (self.s, &self.palette);
        let area = self.side_area();
        let (l, r) = (6.0 * s, area.right - 6.0 * s);
        let narrow = self.narrow();
        let off = area.top - self.side_scroll.round();
        self.painter.within(&area, || {
            let y = off + self.mark;
            self.pill(rect(l, y, r, y + NAV * s), 7.0, p.chosen);
            self.pill(rect(l, y + 10.0 * s, l + 3.0 * s, y + (NAV - 10.0) * s), 1.5, p.accent);
            let here = self.here();
            let navs = self.navs();
            for (hit, y) in &navs {
                let y = off + y + self.nav_from.get(hit).copied().unwrap_or(0.0);
                let tall = matches!(hit, Hit::Drive(i) if self.drives[*i].room.is_some()) && !narrow;
                let row = rect(l, y, r, y + if tall { NAV + 6.0 } else { NAV } * s);
                hits.push((cut(&row, &area), *hit));
                let fold = matches!(hit, Hit::Pc) && !narrow;
                let arrow = boxed(row.right - 30.0 * s, y + 4.0 * s, 28.0 * s, NAV * s - 8.0 * s);
                if fold {
                    hits.push((cut(&arrow, &area), Hit::Fold));
                }
                if !self.painter.touches(&row) {
                    continue;
                }
                let on = here == *hit;
                let heat = self.heat(*hit);
                if !on || self.drop == Some(*hit) {
                    self.pill(row, 7.0, fade(if self.drop == Some(*hit) { p.chosen } else { p.hover }, heat));
                }
                let deep = if matches!(hit, Hit::Drive(_)) && !narrow { 16.0 * s } else { 0.0 };
                let (cx, cy) = (l + deep + if narrow { (r - l) / 2.0 } else { 22.0 * s }, (row.top + row.bottom) / 2.0);
                let label = rect(l + deep + 42.0 * s, row.top, row.right - 6.0 * s, row.bottom);
                let (g, tint, name) = match hit {
                    Hit::Pc => (Glyph::Pc, 0x2b8fd9, "Este equipo".into()),
                    Hit::Net => (Glyph::Net, 0x1f9d8b, "Red".into()),
                    Hit::Drive(i) => (Glyph::Disk, 0x6f8096, self.drives[*i].name.clone()),
                    Hit::Nav(0) => (Glyph::Home, 0x2f7df6, "Inicio".into()),
                    Hit::Nav(i) => {
                        let (g, tint) = self.look(&self.pins[*i - 1]);
                        (g, tint, self.title(&Loc::Folder(self.pins[*i - 1].clone())))
                    }
                    _ => continue,
                };
                self.glyph(g, cx, cy, 20.0, self.tone(tint));
                match hit {
                    Hit::Drive(i) if narrow => {
                        // Sin sitio para el nombre, al menos la letra
                        let letter: String = self.drives[*i].path.to_string_lossy().chars().take(1).collect();
                        self.write(&letter, &self.fonts.tag, rect(cx - 10.0 * s, cy + 7.0 * s, cx + 10.0 * s, cy + 18.0 * s), p.dim);
                    }
                    Hit::Drive(i) if tall => {
                        self.write(&name, &self.fonts.text, rect(label.left, row.top + 4.0 * s, label.right, row.bottom - 13.0 * s), p.ink);
                        let bar = boxed(label.left, row.bottom - 11.0 * s, label.right - label.left - 6.0 * s, 4.0 * s);
                        self.gauge(bar, self.drives[*i].used().unwrap_or(0.0));
                    }
                    _ if !narrow => self.write(&name, &self.fonts.text, if fold { Rect { right: arrow.left, ..label } } else { label }, p.ink),
                    _ => {}
                }
                if fold {
                    self.pill(arrow, 6.0, fade(p.line, self.heat(Hit::Fold)));
                    self.glyph(if self.prefs.folded { Glyph::Shut } else { Glyph::Open }, (arrow.left + arrow.right) / 2.0, cy, 15.0, p.dim);
                }
            }
            if let Some((_, y)) = navs.get(1).filter(|_| !self.pins.is_empty()) {
                let y = off + y;
                if !narrow {
                    self.write("Anclado", &self.fonts.small_strong, rect(l + 12.0 * s, y - 24.0 * s, r, y - 4.0 * s), p.dim);
                }
            }
            if let Some((_, y)) = navs.iter().find(|n| n.0 == Hit::Pc) {
                self.fill(boxed(l + 8.0 * s, (off + y - 7.0 * s).round(), r - l - 16.0 * s, self.hair()), p.line);
            }
        });
    }

    fn gauge(&self, bar: Rect, used: f32) {
        self.pill(bar, 2.0, self.palette.line);
        let full = if used > 0.9 { rgb(0xd9483b) } else { self.palette.accent };
        self.pill(Rect { right: bar.left + (bar.right - bar.left) * used, ..bar }, 2.0, full);
    }

    fn draw_heads(&self, hits: &mut Vec<(Rect, Hit)>) {
        let (s, p) = (self.s, &self.palette);
        let v = self.view();
        let area = Rect { top: self.top(), bottom: v.top, ..v };
        let left = v.left + self.grid.left;
        let columns = self.columns();
        self.painter.within(&area, || {
            self.fill(Rect { top: area.bottom - self.hair(), ..area }, p.line);
            for (by, i, x, w) in &columns {
                let r = boxed(left + x, area.top, *w, area.bottom - area.top - self.hair());
                self.fill(r, fade(p.hover, self.heat(Hit::Column(*i))));
                let label = if *by == By::Date { "Fecha de modificación" } else { by.label() };
                self.write(label, &self.fonts.small, rect(r.left + 10.0 * s, r.top, r.right - 10.0 * s, r.bottom), p.dim);
                if self.shape.by == *by {
                    self.glyph(if self.shape.down { Glyph::Open } else { Glyph::High }, (r.left + r.right) / 2.0, r.top + 5.0 * s, 12.0, p.dim);
                }
                self.fill(boxed((r.right - s).round(), r.top + 6.0 * s, self.hair(), r.bottom - r.top - 12.0 * s), p.line);
                hits.push((r, Hit::Column(*i)));
            }
        });
        for (_, i, x, w) in columns {
            hits.push((boxed(left + x + w - 5.0 * s, area.top, 10.0 * s, area.bottom - area.top), Hit::Edge(i)));
        }
    }

    fn draw_view(&self, hits: &mut Vec<(Rect, Hit)>) {
        let (s, p) = (self.s, &self.palette);
        let v = self.view();
        hits.push((v, Hit::View));
        // Lo nuevo entra subiendo un poco, en un momento
        let t = 1.0 - (1.0 - (self.view_age / super::app::ENTER).min(1.0)).powi(3);
        let off = (v.left, (v.top - self.scroll.round() + (1.0 - t) * 10.0 * s).round());
        let shift = |r: Rect| rect(r.left + off.0, r.top + off.1, r.right + off.0, r.bottom + off.1);
        let pad = self.pad();
        self.painter.within(&v, || {
            if self.drop == Some(Hit::View) {
                self.pill(rect(v.left + 2.0 * s, v.top + 2.0 * s, v.right - 2.0 * s, v.bottom - 2.0 * s), 8.0, fade(p.chosen, 0.5));
            }
            let head = |text: &str, y: f32| self.write(text, &self.fonts.head, shift(rect(pad, y, v.right - v.left - pad, y + 26.0 * s)), fade(p.ink, t));
            let note = |text: &str, y: f32| self.write(text, &self.fonts.middle, shift(rect(pad, y, v.right - v.left - pad, y + 24.0 * s)), fade(p.dim, t));
            if self.at_home() {
                head("Carpetas ancladas", 12.0 * s);
                if self.pins.is_empty() {
                    note("Elige una carpeta y pulsa el botón de anclar para tenerla aquí.", 56.0 * s);
                }
                for (i, path) in self.pins.iter().enumerate() {
                    let r = shift(self.card(i));
                    hits.push((cut(&r, &v), Hit::Card(i)));
                    if self.painter.touches(&r) {
                        self.draw_card(i, path, r, t);
                    }
                }
                head("Recientes", self.first_line() - 38.0 * s);
            }
            if self.rows.is_empty() {
                let text = match &self.trouble {
                    Some(t) => t.as_str(),
                    None if self.loading && self.tab().loc == Loc::Net => "Buscando equipos en la red…",
                    None if self.loading && !self.find.is_empty() => "Buscando…",
                    None if self.loading => "",
                    None if !self.find.is_empty() => "No hay nada con ese nombre.",
                    None if self.tab().loc == Loc::Net => "No se ha encontrado ningún equipo. Puede que Windows tenga apagada la detección de redes.",
                    None if self.at_home() => "Los archivos que abras aparecerán aquí.",
                    None => "Esta carpeta está vacía.",
                };
                note(text, self.first_line() + 24.0 * s);
            }
            let (top, bottom) = (self.scroll, self.scroll + v.bottom - v.top);
            for (i, b) in self.grid.bands.iter().enumerate().filter(|b| !b.1.name.is_empty()) {
                let r = shift(boxed(self.grid.left, b.y, v.right - v.left - pad * 2.0, super::grid::HEAD * s));
                if r.bottom < v.top || r.top > v.bottom {
                    continue;
                }
                hits.push((cut(&r, &v), Hit::Band(i)));
                self.pill(r, 6.0, fade(p.hover, self.heat(Hit::Band(i)) * t));
                let mid = (r.top + r.bottom) / 2.0;
                self.glyph(if b.shut { Glyph::Shut } else { Glyph::Open }, r.left + 12.0 * s, mid, 14.0, fade(p.dim, t));
                let w = self.width(&b.name, &self.fonts.strong);
                self.write(&b.name, &self.fonts.strong, rect(r.left + 26.0 * s, r.top, r.right, r.bottom), fade(p.accent, t));
                self.write(&format!("({})", b.end - b.start), &self.fonts.small, rect(r.left + 34.0 * s + w, r.top, r.right, r.bottom), fade(p.dim, t));
            }
            for i in self.grid.seen(top, bottom) {
                let (Some(row), Some(r)) = (self.rows.get(i), self.grid.at(i)) else { continue };
                let (dx, dy, a) = self.moves.get(&i).copied().unwrap_or((0.0, 0.0, 1.0));
                let r = shift(rect(r.left + dx, r.top + dy, r.right + dx, r.bottom + dy));
                hits.push((cut(&r, &v), Hit::Row(i)));
                if self.painter.touches(&r) {
                    self.draw_row(i, row, r, a * t);
                }
            }
            if let Some((a, b)) = self.lasso {
                let r = shift(rect(a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)));
                self.fill(r, fade(p.accent, 0.16));
                let n = self.hair();
                for edge in [
                    Rect { bottom: r.top + n, ..r },
                    Rect { top: r.bottom - n, ..r },
                    rect(r.left, r.top + n, r.left + n, r.bottom - n),
                    rect(r.right - n, r.top + n, r.right, r.bottom - n),
                ] {
                    self.fill(edge, fade(p.accent, 0.8));
                }
            }
        });
        let most = self.most_scroll();
        if most > 0.0 {
            let tall = v.bottom - v.top;
            let part = (tall * tall / (tall + most)).max(36.0 * s);
            let y = v.top + (tall - part) * (self.scroll / most).clamp(0.0, 1.0);
            let heat = self.heat(Hit::Thumb);
            let w = (3.0 + 4.0 * heat) * s;
            self.pill(rect(v.right - 3.0 * s - w, y + 3.0 * s, v.right - 3.0 * s, y + part - 3.0 * s), 4.0, fade(p.dim, 0.45 + 0.3 * heat));
            hits.push((rect(v.right - 12.0 * s, y, v.right, y + part), Hit::Thumb));
        }
    }

    fn draw_card(&self, i: usize, path: &Path, r: Rect, a: f32) {
        let (s, p, hit) = (self.s, &self.palette, Hit::Card(i));
        let heat = self.heat(hit);
        let (g, tint) = self.look(path);
        self.pill(r, 12.0, fade(mix(p.main, rgb(tint), 0.15 + 0.09 * heat + if self.drop == Some(hit) { 0.15 } else { 0.0 }), a));
        let w = (62.0 * s).round();
        let h = w * FOLDER.1 / FOLDER.0;
        let folder = |x: f32, y: f32| self.stamp(self.icons.folder(tint, (g != Glyph::Folder).then_some(g), heat, w), (x, y), (w, h + 1.0), a);
        let text = match self.counts.get(i) {
            Some(Some(n)) => count(*n),
            Some(None) => "No disponible".into(),
            None => String::new(),
        };
        let (tx, ty) = if r.bottom - r.top > 100.0 * s {
            folder(r.left + 45.0 * s, r.top + 36.0 * s);
            (r.left + 14.0 * s, r.bottom - 48.0 * s)
        } else {
            let mid = (r.top + r.bottom) / 2.0;
            folder(r.left + 47.0 * s, mid);
            (r.left + 92.0 * s, mid - 20.0 * s)
        };
        self.write(&self.title(&Loc::Folder(path.into())), &self.fonts.strong, rect(tx, ty, r.right - 10.0 * s, ty + 21.0 * s), fade(p.ink, a));
        self.write(&text, &self.fonts.small, rect(tx, ty + 20.0 * s, r.right - 10.0 * s, ty + 38.0 * s), fade(p.dim, a));
    }

    /// Imagen que le toca a un archivo a ese tamaño: su miniatura, su icono o el de su tipo.
    pub fn wants(&self, row: &Row, side: f32) -> Option<Want> {
        let e = &row.entry;
        if e.what != What::File {
            return None;
        }
        let kind = e.kind();
        let px = side.round() as i32;
        let own = |thumb| Want { key: e.path.clone(), path: e.path.clone(), when: e.when, side: px, thumb };
        if has_thumb(&kind) && side >= 30.0 * self.s {
            let w = own(true);
            // Si no se ha podido leer, el icono de su tipo
            if !matches!(self.pictures.get(&(w.key.clone(), px, true)), Some(k) if k.when == w.when && k.image.is_none()) {
                return Some(w);
            }
        }
        if has_icon(&kind) {
            return Some(own(false));
        }
        Some(Want { key: format!("*.{kind}").into(), path: e.path.clone(), when: 0, side: px, thumb: false })
    }

    fn draw_icon(&self, i: usize, row: &Row, at: (f32, f32), side: f32, a: f32) {
        let (s, p, e) = (self.s, &self.palette, &row.entry);
        let n = side.round();
        match e.what {
            What::Dir => {
                let (g, tint) = self.look(&e.path);
                let small = n < 40.0 * s;
                // Abrirse, solo a los tamaños en que se nota y sale barato
                let open = if small || n > 80.0 * s { 0.0 } else { self.heat(Hit::Row(i)).max(if row.sel { 1.0 } else { 0.0 }) };
                self.stamp(self.icons.folder(tint, (g != Glyph::Folder && !small).then_some(g), open, n), at, (n, n), a);
            }
            What::Drive => self.glyph(Glyph::Disk, at.0, at.1, n / s, fade(self.tone(0x6f8096), a)),
            What::Far if e.dir => self.glyph(if shell::server(&e.path) { Glyph::Pc } else { Glyph::Folder }, at.0, at.1, n / s, fade(self.tone(0x1f9d8b), a)),
            What::Far => self.glyph(Glyph::Net, at.0, at.1, n / s, fade(p.dim, a)),
            What::File => {
                let image = self.wants(row, side).and_then(|w| self.pictures.get(&(w.key, w.side, w.thumb)).filter(|k| k.when == w.when)).and_then(|k| k.image.clone());
                if image.is_some() {
                    return self.stamp(image, at, (n, n), a);
                }
                let w = (n * PAGE.0 / PAGE.1).round();
                self.stamp(self.icons.page(tag_tint(&e.kind()), p.light > 0.5, w), at, (n, n), a);
            }
        }
    }

    fn draw_row(&self, i: usize, row: &Row, r: Rect, a: f32) {
        let (s, p) = (self.s, &self.palette);
        let e = &row.entry;
        let view = self.shape.view;
        let heat = self.heat(Hit::Row(i));
        let radius = if view.stacked() || view == View::Tiles { 8.0 } else { 5.0 };
        if row.sel || self.drop == Some(Hit::Row(i)) {
            self.pill(r, radius, fade(mix(p.chosen, p.accent, 0.08 * heat), a));
        } else if heat > 0.0 {
            self.pill(r, radius, fade(p.hover, a * heat));
        }
        let faint = a * if self.clip.cut && self.cut.contains(&e.path) { 0.5 } else { 1.0 };
        let (ink, dim) = (fade(p.ink, faint), fade(p.dim, faint));
        let side = view.icon() * s;
        let mid = (r.top + r.bottom) / 2.0;
        let at = if view.stacked() { ((r.left + r.right) / 2.0, r.top + 8.0 * s + side / 2.0) } else { (r.left + 10.0 * s + side / 2.0, mid) };
        self.draw_icon(i, row, at, side, faint);
        let place = self.name_area(&r);
        if self.focus == Field::Name && self.naming.as_ref() == Some(&e.path) {
            let m = if view.stacked() { place.top + 10.0 * s } else { (place.top + place.bottom) / 2.0 };
            let b = rect(place.left - 5.0 * s, m - 13.0 * s, place.right + 5.0 * s, m + 13.0 * s);
            self.pill(b, 5.0, p.accent);
            self.pill(rect(b.left + 1.5 * s, b.top + 1.5 * s, b.right - 1.5 * s, b.bottom - 1.5 * s), 4.0, p.main);
            self.draw_edit(Field::Name, rect(place.left, m - 11.0 * s, place.right, m + 11.0 * s), &self.fonts.text, p.ink);
        } else if view.stacked() {
            self.write(&breakable(&e.name), &self.fonts.name, place, ink);
        } else {
            self.write(&e.name, &self.fonts.text, place, ink);
        }
        let size = |e: &super::files::Entry| match e.what {
            What::File => shell::size(e.size),
            What::Drive if e.size > 0 => shell::size(e.size),
            _ => String::new(),
        };
        let room = (e.what == What::Drive).then(|| self.drives.iter().find(|d| d.path == e.path)).flatten().and_then(|d| Some((d.room?, d.used()?)));
        match view {
            View::Details => {
                for (by, _, x, w) in self.columns().into_iter().skip(1) {
                    let r = rect(r.left + x + 10.0 * s, r.top, r.left + x + w - 10.0 * s, r.bottom);
                    match by {
                        By::Date => self.write(&shell::date(e.when), &self.fonts.small, r, dim),
                        By::Kind => self.write(&kind_name(e), &self.fonts.small, r, dim),
                        _ => self.write(&size(e), &self.fonts.right, r, dim),
                    }
                }
            }
            View::Tiles => {
                let line = |y: f32| rect(place.left, y, place.right, y + 17.0 * s);
                if let Some(((_, free), used)) = room {
                    self.gauge(boxed(place.left, mid - 2.0 * s, place.right - place.left, 6.0 * s), used);
                    self.write(&format!("{} libres", shell::size(free)), &self.fonts.small, line(mid + 8.0 * s), dim);
                } else {
                    self.write(&kind_name(e), &self.fonts.small, line(mid - 6.0 * s), dim);
                    self.write(&size(e), &self.fonts.small, line(mid + 10.0 * s), dim);
                }
            }
            View::Content => {
                self.write(&kind_name(e), &self.fonts.small, rect(place.left, mid + 1.0 * s, place.right, mid + 19.0 * s), dim);
                let r = rect(place.right + 10.0 * s, r.top, r.right - 12.0 * s, r.bottom);
                self.write(&shell::date(e.when), &self.fonts.right, rect(r.left, mid - 19.0 * s, r.right, mid - s), dim);
                self.write(&size(e), &self.fonts.right, rect(r.left, mid + s, r.right, mid + 19.0 * s), dim);
            }
            _ => {}
        }
    }

    /// Dónde va el nombre dentro de un elemento.
    pub fn name_area(&self, r: &Rect) -> Rect {
        let (s, view) = (self.s, self.shape.view);
        let icon = view.icon() * s;
        let mid = (r.top + r.bottom) / 2.0;
        let left = r.left + 18.0 * s + icon;
        match view {
            _ if view.stacked() => rect(r.left + 5.0 * s, r.top + 14.0 * s + icon, r.right - 5.0 * s, r.top + 48.0 * s + icon),
            View::Details => rect(left, r.top, r.left + self.columns()[0].3 - 8.0 * s, r.bottom),
            View::Tiles => rect(left, mid - 25.0 * s, r.right - 8.0 * s, mid - 6.0 * s),
            View::Content => rect(left, mid - 20.0 * s, r.right - 150.0 * s, mid),
            _ => rect(left, r.top, r.right - 6.0 * s, r.bottom),
        }
    }

    /// Panel con lo que se sabe de lo elegido.
    fn draw_pane(&self, hits: &mut Vec<(Rect, Hit)>) {
        let (s, p) = (self.s, &self.palette);
        let area = self.pane_area();
        hits.push((area, Hit::Nothing));
        if !self.painter.touches(&area) {
            return;
        }
        self.fill(Rect { right: area.left + self.hair(), ..area }, p.line);
        let (l, r) = (area.left + 18.0 * s, area.right - 18.0 * s);
        let one = self.rows.iter().enumerate().find(|r| r.1.sel).filter(|_| self.sum.count == 1);
        let shot = boxed(l, area.top + 16.0 * s, r - l, 170.0 * s);
        self.pill(shot, 8.0, p.side);
        let middle = ((shot.left + shot.right) / 2.0, (shot.top + shot.bottom) / 2.0);
        let mut lines: Vec<(&str, String)> = Vec::new();
        let total = self.info.total;
        let weight = |t: super::files::Total| {
            let mut text = shell::size(t.bytes);
            if !t.whole {
                text = format!("Más de {text}");
            }
            text
        };
        let name = match one {
            Some((i, row)) => {
                let e = &row.entry;
                match &self.preview {
                    Some(b) => self.stamp(Some(b.clone()), middle, (shot.right - shot.left - 12.0 * s, shot.bottom - shot.top - 12.0 * s), 1.0),
                    None => self.draw_icon(i, row, middle, 96.0 * s, 1.0),
                }
                lines.push(("Tipo", kind_name(e).to_string()));
                match (e.what, total) {
                    (What::File, _) => lines.push(("Tamaño", shell::size(e.size))),
                    (What::Dir, Some(t)) => {
                        lines.push(("Tamaño", weight(t)));
                        lines.push(("Contiene", format!("{} archivos, {} carpetas", t.files, t.dirs)));
                    }
                    (What::Dir, None) => lines.push(("Tamaño", "Calculando…".into())),
                    _ => {}
                }
                if let Some((total, free)) = self.drives.iter().find(|d| e.what == What::Drive && d.path == e.path).and_then(|d| d.room) {
                    lines.push(("Capacidad", shell::size(total)));
                    lines.push(("Libre", shell::size(free)));
                }
                lines.extend(self.info.lines.iter().map(|l| (l.0, l.1.clone())));
                if e.when > 0 {
                    lines.push(("Modificado", shell::date(e.when)));
                }
                if e.what != What::Far || e.dir {
                    lines.push(("Ubicación", e.path.parent().unwrap_or(&e.path).display().to_string()));
                }
                e.name.clone()
            }
            None if self.sum.count > 1 => {
                self.glyph(Glyph::Copy, middle.0, middle.1, 72.0, p.dim);
                match total {
                    Some(t) => {
                        lines.push(("Tamaño total", weight(t)));
                        lines.push(("Contiene", format!("{} archivos, {} carpetas", t.files, t.dirs)));
                    }
                    None => lines.push(("Tamaño total", if self.sum.dirs == 0 { shell::size(self.sum.bytes) } else { "Calculando…".into() })),
                }
                format!("{} elementos seleccionados", self.sum.count)
            }
            None => {
                let (g, tint) = self.badge(&self.tab().loc);
                self.glyph(g, middle.0, middle.1, 72.0, self.tone(tint));
                lines.push(("Contenido", count(self.rows.len())));
                self.title(&self.tab().loc)
            }
        };
        let mut y = shot.bottom + 14.0 * s;
        let label = 86.0 * s;
        self.painter.within(&area, || {
            let shown = breakable(&name);
            let tall = (self.width(&name, &self.fonts.strong) / (r - l) * 1.1).ceil().clamp(1.0, 3.0) * 19.0 * s;
            self.write(&shown, &self.fonts.wrap_strong, boxed(l, y, r - l, tall + 2.0 * s), p.ink);
            y += tall + 12.0 * s;
            for (what, value) in lines {
                let room = r - l - label;
                let n = (self.width(&value, &self.fonts.small) / room * 1.15).ceil().clamp(1.0, 5.0);
                self.write(what, &self.fonts.wrap, boxed(l, y, label, 18.0 * s), p.dim);
                self.write(&breakable(&value), &self.fonts.wrap, boxed(l + label, y, room, n * 16.0 * s + 2.0 * s), p.ink);
                y += n * 16.0 * s + 8.0 * s;
            }
        });
    }

    fn draw_foot(&self, hits: &mut Vec<(Rect, Hit)>) {
        let (s, p) = (self.s, &self.palette);
        let r = self.foot_area();
        self.fill(Rect { bottom: r.top + self.hair(), ..r }, p.line);
        let mut text = if self.at_home() { format!("{} carpetas ancladas", self.pins.len()) } else { count(self.rows.len()) };
        if self.sum.count > 0 {
            text += &format!("   ·   {} seleccionado{}", self.sum.count, if self.sum.count == 1 { "" } else { "s" });
            if self.sum.dirs == 0 {
                text += &format!(", {}", shell::size(self.sum.bytes));
            }
        }
        if self.loading && !self.rows.is_empty() {
            text += "   ·   Buscando…";
        }
        let end = r.right - 68.0 * s;
        self.write(&text, &self.fonts.small, rect(r.left + 16.0 * s, r.top, end, r.bottom), p.dim);
        for (i, (hit, g, view)) in [(Hit::QuickDetails, Glyph::List, View::Details), (Hit::QuickIcons, Glyph::Grid, View::Large)].into_iter().enumerate() {
            let b = boxed(end + 6.0 * s + 28.0 * s * i as f32, r.top + 3.0 * s, 26.0 * s, FOOT * s - 5.0 * s);
            if self.shape.view == view {
                self.pill(b, 5.0, p.hover);
            }
            self.button(hits, hit, b, g, 15.0, true);
        }
    }

    /// Aviso flotante de lo que acaba de pasar, con lo que se puede hacer.
    fn draw_note(&self, hits: &mut Vec<(Rect, Hit)>) {
        if self.note_up <= 0.0 {
            return;
        }
        let (s, p) = (self.s, &self.palette);
        let v = self.view();
        let Note { text, bin, undo } = &self.note;
        let mut buttons = Vec::new();
        if *undo {
            buttons.push((Hit::Undo, Glyph::Undo, "Deshacer"));
        }
        if *bin {
            buttons.push((Hit::Bin, Glyph::Bin, "Abrir papelera"));
        }
        let widths: Vec<f32> = buttons.iter().map(|b| self.width(b.2, &self.fonts.text) + 52.0 * s).collect();
        let note_w = self.width(text, &self.fonts.text) + 30.0 * s;
        let total = (note_w + widths.iter().sum::<f32>() + 10.0 * s).min(v.right - v.left - 16.0 * s);
        let a = self.note_up.min(1.0);
        let x = ((v.left + v.right - total) / 2.0).round();
        let y = (v.bottom - 62.0 * s + (1.0 - self.note_up) * 40.0 * s).round();
        let r = boxed(x, y, total, 46.0 * s);
        self.painter.within(&v, || {
            self.painter.shadow(&rect(r.left, r.top + 4.0 * s, r.right, r.bottom + 4.0 * s), 11.0 * s, 5.0 * s, 16.0 * s, 0.3 * a);
            self.pill(r, 11.0, fade(p.float, a));
            hits.push((r, Hit::Nothing));
            let ink = fade(p.float_ink, a);
            self.write(text, &self.fonts.text, rect(x + 19.0 * s, y, (x + 5.0 * s + note_w).min(r.right - 6.0 * s), r.bottom), ink);
            let mut x = x + 5.0 * s + note_w;
            for ((hit, g, text), w) in buttons.into_iter().zip(widths) {
                let b = boxed(x, y + 5.0 * s, w, 36.0 * s);
                self.pill(b, 7.0, fade(ink, 0.14 * self.heat(hit)));
                self.glyph(g, x + 21.0 * s, y + 23.0 * s, 18.0, ink);
                self.write(text, &self.fonts.text, rect(x + 38.0 * s, b.top, b.right, b.bottom), ink);
                hits.push((b, hit));
                x += w;
            }
        });
    }

    /// Dónde cae la explicación de un botón.
    pub fn tip_area(&self, button: &Rect, text: &str) -> Rect {
        let s = self.s;
        let w = self.width(text, &self.fonts.small) + 22.0 * s;
        let x = ((button.left + button.right - w) / 2.0).clamp(4.0 * s, (self.wide() - w - 4.0 * s).max(4.0 * s)).round();
        let below = button.bottom + 6.0 * s;
        let y = if below + 28.0 * s > self.tall() { button.top - 34.0 * s } else { below };
        boxed(x, y.round(), w, 28.0 * s)
    }

    fn draw_tip(&self, hits: &[(Rect, Hit)]) {
        let Some(hit) = self.tip else { return };
        let (Some(text), Some((b, _))) = (tip(hit), hits.iter().find(|h| h.1 == hit)) else { return };
        let (s, p) = (self.s, &self.palette);
        let r = self.tip_area(b, text);
        self.pill(rect(r.left - 1.0, r.top - 1.0, r.right + 1.0, r.bottom + 1.0), 6.0, p.dim);
        self.pill(r, 5.0, p.side);
        self.write(text, &self.fonts.small, rect(r.left + 11.0 * s, r.top, r.right, r.bottom), p.ink);
    }

    /// Lo que se lleva el ratón al arrastrar: el icono del primero y cuántos son.
    pub fn drag_image(&self, i: usize) -> Option<super::drag::Image> {
        let (s, p) = (self.s, &self.palette);
        let n = (80.0 * s).round() as i32;
        let mut pixels = vec![0u8; (n * n * 4) as usize];
        let side = n as f32;
        let row = self.rows.get(i)?;
        unsafe {
            self.painter.begin(pixels.as_mut_ptr(), n, n, windows::Win32::Foundation::RECT { left: 0, top: 0, right: n, bottom: n });
        }
        if self.sum.count > 1 {
            self.pill(rect(side * 0.2, side * 0.12, side * 0.88, side * 0.8), 8.0, fade(p.hover, 0.9));
        }
        self.pill(rect(side * 0.1, side * 0.2, side * 0.8, side * 0.9), 8.0, fade(p.main, 0.85));
        self.draw_icon(i, row, (side * 0.45, side * 0.55), 48.0 * s, 1.0);
        if self.sum.count > 1 {
            let text = self.sum.count.to_string();
            let w = (self.width(&text, &self.fonts.middle) + 14.0 * s).max(24.0 * s);
            let r = boxed(side - w - s, side - 25.0 * s, w, 24.0 * s);
            self.pill(r, 12.0, p.accent);
            self.write(&text, &self.fonts.middle, r, if p.light > 0.5 { rgb(0xffffff) } else { rgb(0x10151c) });
        }
        self.painter.end();
        Some(super::drag::Image { pixels, size: (n, n), grip: (n * 45 / 100, n * 8 / 10) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_break_between_words() {
        let parts = |n| breakable(n).split('\u{200B}').map(String::from).collect::<Vec<_>>();
        assert_eq!(parts("GameBarPresenceWriter"), ["Game", "Bar", "Presence", "Writer"]);
        assert_eq!(parts("mi-foto_ñÁ.tar.gz"), ["mi-", "foto_", "ñ", "Á", ".tar", ".gz"]);
        assert_eq!(parts(".gitignore"), [".gitignore"]);
        assert_eq!(parts("con espacios"), ["con espacios"]);
    }
}
