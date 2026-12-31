//! Iconos propios: carpetas con su dibujo, documentos con su tipo y los de los botones.
//! Se dibujan una vez a cada tamaño y se guardan; así salen nítidos en cualquier pantalla.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::comun::paint::{Bitmap, Color};

pub fn rgb(hex: u32) -> Color {
    let c = |n: u32| ((hex >> n) & 0xff) as f32 / 255.0;
    Color { r: c(16), g: c(8), b: c(0), a: 1.0 }
}

pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let l = |x: f32, y: f32| x + (y - x) * t;
    Color { r: l(a.r, b.r), g: l(a.g, b.g), b: l(a.b, b.b), a: l(a.a, b.a) }
}

/// Dibujos de trazo sobre una cuadrícula de 24 × 24.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Glyph {
    Home, Desk, Down, Docs, Pics, Music, Video, Folder, Disk, Cross, Plus, Left, Right, Up, Min, Max, Restore, Find, List,
    Grid, Sun, Pin, Bin, Pencil, Pc, Net, Reload, Scissors, Copy, Paste, Sort, Panel, Open, Shut, High, Undo,
}

impl Glyph {
    fn path(self) -> &'static str {
        match self {
            Self::Home => "M4 11 12 4 20 11V19A1 1 0 0 1 19 20H15V14H9V20H5A1 1 0 0 1 4 19Z",
            Self::Desk => "M4 5H20V16H4ZM9 20H15M12 16V20",
            Self::Down => "M12 4V15M7 10.5 12 15.5 17 10.5M5 20H19",
            Self::Docs => "M7 3.5H14L18 7.5V20.5H7ZM10 12H15M10 16H15",
            Self::Pics => "M4 5H20V19H4ZM4 16 9 11 13 15 15 13 20 17M15.5 9H15.6",
            Self::Music => "M9 18V6L19 4V16M9 18A2.5 2.5 0 1 1 4 18 2.5 2.5 0 0 1 9 18ZM19 16A2.5 2.5 0 1 1 14 16 2.5 2.5 0 0 1 19 16Z",
            Self::Video => "M4 6H15V18H4ZM15 10.5 20 7.5V16.5L15 13.5Z",
            Self::Folder => "M3.5 6.5H9.5L11.5 9H20.5V19H3.5Z",
            Self::Disk => "M4 7H20V17H4ZM7.5 13.5H7.6M11 13.5H16.5",
            Self::Cross => "M6 6 18 18M18 6 6 18",
            Self::Plus => "M12 5V19M5 12H19",
            Self::Left => "M19 12H5M11 6 5 12 11 18",
            Self::Right => "M5 12H19M13 6 19 12 13 18",
            Self::Up => "M12 19V5M6 11 12 5 18 11",
            Self::Min => "M6 12H18",
            Self::Max => "M6 6H18V18H6Z",
            Self::Restore => "M6 9H15V18H6ZM9 9V6H18V15H15",
            Self::Find => "M16 16 20.5 20.5M18 11A7 7 0 1 1 4 11 7 7 0 0 1 18 11Z",
            Self::List => "M4 7H20M4 12H20M4 17H20",
            Self::Grid => "M4 4H10.5V10.5H4ZM13.5 4H20V10.5H13.5ZM4 13.5H10.5V20H4ZM13.5 13.5H20V20H13.5Z",
            Self::Sun => "M16 12A4 4 0 1 1 8 12 4 4 0 0 1 16 12ZM12 3V4.5M12 19.5V21M3 12H4.5M19.5 12H21M5.6 5.6 6.6 6.6M17.4 17.4 18.4 18.4M5.6 18.4 6.6 17.4M17.4 6.6 18.4 5.6",
            Self::Pin => "M9 4H15L14 10 17 13H7L10 10ZM12 13V20",
            Self::Bin => "M5 7H19M10 7V4.5H14V7M7 7 8 20H16L17 7",
            Self::Pencil => "M4 20 5 15.5 16 4.5 19.5 8 8.5 19Z",
            Self::Pc => "M3.5 5H20.5V16H3.5ZM8 20H16M12 16V20M6.5 13H10",
            Self::Net => "M9 4H15V9H9ZM4 15H10V20H4ZM14 15H20V20H14ZM12 9V12M7 15V12H17V15",
            Self::Reload => "M19 12A7 7 0 1 1 16.5 6.6M17 3V7H13",
            Self::Scissors => "M8.5 17.5A2.5 2.5 0 1 1 3.5 17.5 2.5 2.5 0 0 1 8.5 17.5ZM20.5 17.5A2.5 2.5 0 1 1 15.5 17.5 2.5 2.5 0 0 1 20.5 17.5ZM7.5 15.5 16 4M16.5 15.5 8 4",
            Self::Copy => "M8 4H19V16H8ZM8 8H5V20H16V16",
            Self::Paste => "M9 5H6V20H18V5H15M9 3.5H15V7H9ZM9.5 12H14.5M9.5 15.5H14.5",
            Self::Sort => "M8 5V19M4.5 15.5 8 19 11.5 15.5M16 19V5M12.5 8.5 16 5 19.5 8.5",
            Self::Panel => "M4 5H20V19H4ZM14 5V19M16.5 9H17.5M16.5 12H17.5",
            Self::Open => "M7 10 12 15 17 10",
            Self::Shut => "M10 7 15 12 10 17",
            Self::High => "M7 14 12 9 17 14",
            Self::Undo => "M9 5 4.5 9.5 9 14M4.5 9.5H14A5 5 0 0 1 14 19.5H9",
        }
    }
}

type Line = Vec<(f32, f32)>;

/// Las letras M, L, H, V, A y Z de SVG, con coordenadas absolutas. Las curvas, en tramos rectos.
fn parse(path: &str) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut rest = path;
    let mut at = (0.0, 0.0);
    let mut command = 'M';
    fn number(rest: &mut &str) -> f32 {
        *rest = rest.trim_start_matches([' ', ',']);
        let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).unwrap_or(rest.len());
        let (n, left) = rest.split_at(end);
        *rest = left;
        n.parse().unwrap_or(0.0)
    }
    loop {
        rest = rest.trim_start_matches([' ', ',']);
        let Some(c) = rest.chars().next() else { break };
        if c.is_ascii_alphabetic() {
            command = c;
            rest = &rest[1..];
        }
        match command {
            'M' => {
                at = (number(&mut rest), number(&mut rest));
                out.push(vec![at]);
                command = 'L';
                continue;
            }
            'Z' => {
                if let Some(line) = out.last_mut() {
                    at = line[0];
                    line.push(at);
                }
                continue;
            }
            'H' => at.0 = number(&mut rest),
            'V' => at.1 = number(&mut rest),
            'A' => {
                let r = number(&mut rest);
                let _ = (number(&mut rest), number(&mut rest));
                let (large, sweep) = (number(&mut rest) != 0.0, number(&mut rest) != 0.0);
                let to = (number(&mut rest), number(&mut rest));
                let (dx, dy) = ((to.0 - at.0) / 2.0, (to.1 - at.1) / 2.0);
                let half = dx.hypot(dy);
                let r = r.max(half);
                let off = (r * r - half * half).max(0.0).sqrt() / half.max(1e-6) * if large == sweep { -1.0 } else { 1.0 };
                let center = (at.0 + dx - dy * off, at.1 + dy + dx * off);
                let from = (at.1 - center.1).atan2(at.0 - center.0);
                let mut turn = (to.1 - center.1).atan2(to.0 - center.0) - from;
                let full = std::f32::consts::TAU;
                if sweep && turn < 0.0 {
                    turn += full;
                } else if !sweep && turn > 0.0 {
                    turn -= full;
                }
                if let Some(line) = out.last_mut() {
                    line.extend((1..16).map(|i| {
                        let a = from + turn * i as f32 / 16.0;
                        (center.0 + r * a.cos(), center.1 + r * a.sin())
                    }));
                }
                at = to;
            }
            _ => at = (number(&mut rest), number(&mut rest)),
        }
        if let Some(line) = out.last_mut() {
            line.push(at);
        }
    }
    out
}

/// Lienzo pequeño en coma flotante y con alfa premultiplicado.
struct Canvas {
    px: Vec<[f32; 4]>,
    w: usize,
    h: usize,
    /// De las unidades del dibujo a píxeles.
    k: f32,
}

const SUB: usize = 4;

impl Canvas {
    fn new(w: usize, h: usize, k: f32) -> Self {
        Self { px: vec![[0.0; 4]; w * h], w, h, k }
    }

    fn put(&mut self, i: usize, c: Color, cover: f32) {
        let a = c.a * cover;
        let p = &mut self.px[i];
        *p = [c.b * a + p[0] * (1.0 - a), c.g * a + p[1] * (1.0 - a), c.r * a + p[2] * (1.0 - a), a + p[3] * (1.0 - a)];
    }

    /// Rellena un polígono, con 16 muestras por píxel.
    fn fill(&mut self, points: &[(f32, f32)], color: Color) {
        let k = self.k * SUB as f32;
        let mut cover = vec![0u8; self.w * self.h];
        for sy in 0..self.h * SUB {
            let y = (sy as f32 + 0.5) / k;
            let mut cuts: Vec<f32> = (0..points.len())
                .filter_map(|i| {
                    let (a, b) = (points[i], points[(i + 1) % points.len()]);
                    ((a.1 <= y) != (b.1 <= y)).then(|| (a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0)) * k)
                })
                .collect();
            cuts.sort_by(f32::total_cmp);
            for pair in cuts.chunks_exact(2) {
                let limit = (self.w * SUB) as f32;
                let (from, to) = ((pair[0] + 0.5).clamp(0.0, limit) as usize, (pair[1] + 0.5).clamp(0.0, limit) as usize);
                for sx in from..to {
                    cover[sy / SUB * self.w + sx / SUB] += 1;
                }
            }
        }
        for (i, n) in cover.into_iter().enumerate().filter(|c| c.1 > 0) {
            self.put(i, color, n as f32 / (SUB * SUB) as f32);
        }
    }

    /// Traza líneas con extremos redondos, movidas a `at` y a escala `zoom`.
    fn stroke(&mut self, lines: &[Line], at: (f32, f32), zoom: f32, thick: f32, color: Color) {
        let map = |p: &(f32, f32)| ((at.0 + p.0 * zoom) * self.k, (at.1 + p.1 * zoom) * self.k);
        let segments: Vec<_> = lines.iter().flat_map(|l| l.windows(2).map(|s| (map(&s[0]), map(&s[1])))).collect();
        let r = thick * zoom * self.k / 2.0;
        for y in 0..self.h {
            for x in 0..self.w {
                let p = (x as f32 + 0.5, y as f32 + 0.5);
                let d = segments.iter().map(|s| distance(p, s.0, s.1)).fold(f32::MAX, f32::min);
                let cover = (r - d + 0.5).clamp(0.0, 1.0);
                if cover > 0.0 {
                    self.put(y * self.w + x, color, cover);
                }
            }
        }
    }

    fn done(self) -> Option<Bitmap> {
        let data = self.px.iter().flatten().map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8).collect();
        Bitmap::new(data, self.w, self.h)
    }
}

fn distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx * dx + dy * dy;
    let t = if len > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len).clamp(0.0, 1.0) } else { 0.0 };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

/// Contorno de un rectángulo de esquinas redondas.
fn rounded(l: f32, t: f32, r: f32, b: f32, c: f32) -> Line {
    let corner = |x: f32, y: f32, from: f32| {
        (0..=8).map(move |i| {
            let a = (from + i as f32 / 8.0 * 90.0).to_radians();
            (x + c * a.cos(), y + c * a.sin())
        })
    };
    corner(r - c, b - c, 0.0).chain(corner(l + c, b - c, 90.0)).chain(corner(l + c, t + c, 180.0)).chain(corner(r - c, t + c, 270.0)).collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Glyph(Glyph, u32, u32),
    /// Color, dibujo, lo abierta que está y ancho.
    Folder(u32, Option<Glyph>, u8, u32),
    Page(u32, bool, u32),
}

/// Pasos en los que se abre una carpeta.
pub const OPEN: f32 = 12.0;
/// Tamaño de una carpeta en sus unidades.
pub const FOLDER: (f32, f32) = (64.0, 56.0);
pub const PAGE: (f32, f32) = (44.0, 52.0);

#[derive(Default)]
pub struct Icons(RefCell<HashMap<Key, Option<Bitmap>>>);

impl Icons {
    fn get(&self, key: Key, make: impl FnOnce() -> Option<Bitmap>) -> Option<Bitmap> {
        let mut kept = self.0.borrow_mut();
        // Al cambiar de tema o de pantalla quedan tamaños y colores que ya no se usan
        if kept.len() > 400 {
            kept.clear();
        }
        kept.entry(key).or_insert_with(make).clone()
    }

    pub fn glyph(&self, glyph: Glyph, color: Color, side: f32) -> Option<Bitmap> {
        let n = side.round().max(1.0) as u32;
        self.get(Key::Glyph(glyph, hex(color), n), || {
            let k = n as f32 / 24.0;
            let mut c = Canvas::new(n as usize, n as usize, k);
            c.stroke(&parse(glyph.path()), (0.0, 0.0), 1.0, 1.7, Color { a: 1.0, ..color });
            c.done()
        })
    }

    /// Carpeta del color `tint`; `open` va de 0, cerrada, a 1.
    pub fn folder(&self, tint: u32, glyph: Option<Glyph>, open: f32, width: f32) -> Option<Bitmap> {
        let step = (open * OPEN).round().clamp(0.0, OPEN * 1.3) as u8;
        let n = width.round().max(1.0) as u32;
        self.get(Key::Folder(tint, glyph, step, n), || {
            let k = n as f32 / FOLDER.0;
            let open = step as f32 / OPEN;
            let mut c = Canvas::new(n as usize, (FOLDER.1 * k).ceil() as usize, k);
            let (base, white) = (rgb(tint), rgb(0xffffff));
            // Todo baja un poco: por arriba asoma la hoja
            let d = 4.0;
            let mut back = rounded(3.0, 7.0 + d, 61.0, 47.0 + d, 5.0);
            // La pestaña de atrás, encima del borde
            c.fill(&rounded(3.0, 3.0 + d, 27.0, 20.0 + d, 5.0), mix(base, rgb(0), 0.28));
            back.iter_mut().for_each(|p| p.0 = p.0.max(3.0));
            c.fill(&back, mix(base, rgb(0), 0.28));
            let paper = 11.0 + d - 6.0 * open;
            c.fill(&rounded(8.0, paper, 56.0, 40.0 + d, 3.0), white);
            // La tapa se inclina hacia delante sin mover su base
            let floor = 50.0 + d;
            let lean = |p: (f32, f32)| {
                let up = floor - p.1;
                (p.0 + up * 0.12 * open, floor - up * (1.0 - 0.2 * open))
            };
            let front: Line = rounded(3.0, 16.0 + d, 58.0 + 3.0 * (1.0 - open), 50.0 + d, 6.0).into_iter().map(lean).collect();
            c.fill(&front, mix(base, white, 0.22));
            // El borde claro es la misma tapa asomando un poco por detrás
            let front: Line = front.into_iter().map(|p| (p.0, if p.1 < floor - 6.0 { p.1 + 1.2 } else { p.1 })).collect();
            c.fill(&front, base);
            if let Some(g) = glyph {
                let ink = if tint == PLAIN { rgb(0x5b3b00) } else { white };
                let lines: Vec<Line> = parse(g.path()).into_iter().map(|l| {
                    l.into_iter().map(|p| lean((20.5 + p.0 * 0.96, 21.5 + d + p.1 * 0.96))).collect()
                }).collect();
                c.stroke(&lines, (0.0, 0.0), 1.0, 2.0, ink);
            }
            c.done()
        })
    }

    /// Hoja con la esquina doblada y una etiqueta, donde va escrito el tipo.
    pub fn page(&self, tint: u32, light: bool, width: f32) -> Option<Bitmap> {
        let n = width.round().max(1.0) as u32;
        self.get(Key::Page(tint, light, n), || {
            let k = n as f32 / PAGE.0;
            let mut c = Canvas::new(n as usize, (PAGE.1 * k).ceil() as usize, k);
            let shape = |i: f32| -> Line {
                let mut p = rounded(5.0 + i, 1.0 + i, 39.0 - i, 51.0 - i, 4.0);
                p.retain(|p| !(p.0 > 28.0 && p.1 < 12.0));
                p.extend([(28.0, 1.0 + i), (39.0 - i, 12.0)]);
                // El contorno, en orden alrededor del centro
                p.sort_by(|a, b| (a.1 - 26.0).atan2(a.0 - 22.0).total_cmp(&(b.1 - 26.0).atan2(b.0 - 22.0)));
                p
            };
            if light {
                c.fill(&shape(0.0), rgb(0xb9c3d0));
            }
            c.fill(&shape(if light { 0.8 } else { 0.0 }), if light { rgb(0xffffff) } else { rgb(0xe9eef5) });
            c.fill(&[(28.0, 1.0), (39.0, 12.0), (28.0, 12.0)], rgb(0xaab6c5));
            c.fill(&rounded(0.0, 27.0, 34.0, 42.0, 4.0), rgb(tint));
            c.done()
        })
    }
}

/// Color de las carpetas sin dibujo propio.
pub const PLAIN: u32 = 0xf7b928;

fn hex(c: Color) -> u32 {
    let v = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u32;
    (v(c.r) << 16) | (v(c.g) << 8) | v(c.b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_glyph_stays_on_its_grid() {
        use Glyph::*;
        for g in [Home, Desk, Down, Docs, Pics, Music, Video, Folder, Disk, Cross, Plus, Left, Right, Up, Min, Max, Restore, Find, List, Grid, Sun, Pin, Bin, Pencil, Pc, Net, Reload, Scissors, Copy, Paste, Sort, Panel, Open, Shut, High, Undo] {
            let lines = parse(g.path());
            assert!(!lines.is_empty() && lines.iter().all(|l| l.len() > 1), "{g:?}");
            assert!(lines.iter().flatten().all(|p| (2.0..=22.0).contains(&p.0) && (2.0..=22.0).contains(&p.1)), "{g:?}: {lines:?}");
        }
    }

    #[test]
    fn a_square_fills_its_pixels() {
        let mut c = Canvas::new(4, 4, 1.0);
        c.fill(&[(1.0, 1.0), (3.0, 1.0), (3.0, 3.0), (1.0, 3.0)], rgb(0xffffff));
        assert_eq!(c.px.iter().filter(|p| p[3] == 1.0).count(), 4);
        assert_eq!(c.px.iter().filter(|p| p[3] > 0.0).count(), 4);
    }
}
