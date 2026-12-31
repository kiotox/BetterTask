//! Dónde cae cada archivo dentro de lo que se desplaza. No guarda nada por archivo: con una
//! carpeta de miles solo se calcula lo que se ve.

use std::sync::Arc;

use super::order::View;
use crate::comun::paint::Rect;

pub struct Band {
    pub name: Arc<str>,
    pub start: usize,
    pub end: usize,
    pub shut: bool,
    /// Alto de su cabecera y de su primer elemento.
    pub y: f32,
    body: f32,
    lines: usize,
}

pub struct Grid {
    pub left: f32,
    pub w: f32,
    pub h: f32,
    gap: f32,
    pub cols: usize,
    /// Se llena por columnas, como la vista de lista.
    down: bool,
    pub bands: Vec<Band>,
    /// Final de lo último.
    pub tall: f32,
}

pub const HEAD: f32 = 36.0;

#[derive(Clone, Copy, PartialEq)]
pub enum Way {
    Left,
    Right,
    Up,
    Down,
}

impl Grid {
    /// `heads` son los grupos: nombre, principio, final y si está plegado.
    pub fn new(view: View, heads: Vec<(Arc<str>, usize, usize, bool)>, left: f32, top: f32, room: f32, s: f32) -> Self {
        let (least, h, gap) = match view {
            View::Huge => (272.0, 308.0, 6.0),
            View::Large => (116.0, 146.0, 4.0),
            View::Medium => (96.0, 100.0, 4.0),
            View::Small | View::List => (230.0, 28.0, 2.0),
            View::Details => (f32::MAX, 30.0, 0.0),
            View::Tiles => (250.0, 64.0, 6.0),
            View::Content => (f32::MAX, 56.0, 0.0),
        };
        let (h, gap) = ((h * s).round(), gap * s);
        let cols = if least == f32::MAX { 1 } else { ((room + gap) / (least * s + gap)).max(1.0) as usize };
        let w = ((room - gap * (cols - 1) as f32) / cols as f32).max(1.0);
        let mut y = top;
        let bands = heads
            .into_iter()
            .map(|(name, start, end, shut)| {
                let at = y;
                let body = if name.is_empty() { y } else { y + HEAD * s };
                let lines = (end - start).div_ceil(cols);
                y = if shut { body } else { body + lines as f32 * (h + gap) };
                if !name.is_empty() {
                    y += 6.0 * s;
                }
                Band { name, start, end, shut, y: at, body, lines }
            })
            .collect();
        Self { left, w, h, gap, cols, down: view == View::List, bands, tall: y }
    }

    fn band(&self, i: usize) -> usize {
        self.bands.partition_point(|b| b.end <= i)
    }

    fn place(&self, b: &Band, k: usize) -> (usize, usize) {
        if self.down { (k / b.lines.max(1), k % b.lines.max(1)) } else { (k % self.cols, k / self.cols) }
    }

    /// Nada si su grupo está plegado.
    pub fn at(&self, i: usize) -> Option<Rect> {
        let b = self.bands.get(self.band(i)).filter(|b| !b.shut && i >= b.start)?;
        let (col, line) = self.place(b, i - b.start);
        let (left, top) = (self.left + col as f32 * (self.w + self.gap), b.body + line as f32 * (self.h + self.gap));
        Some(Rect { left, top, right: left + self.w, bottom: top + self.h })
    }

    /// Los que asoman entre esas dos alturas.
    pub fn seen(&self, top: f32, bottom: f32) -> Vec<usize> {
        let mut out = Vec::new();
        let line = self.h + self.gap;
        for b in self.bands.iter().filter(|b| !b.shut) {
            let end = b.body + b.lines as f32 * line;
            if end <= top || b.body >= bottom {
                continue;
            }
            let from = ((top - b.body) / line).floor().max(0.0) as usize;
            let to = (((bottom - b.body) / line).ceil().max(0.0) as usize).min(b.lines);
            for l in from..to {
                for c in 0..self.cols {
                    let k = if self.down { c * b.lines + l } else { l * self.cols + c };
                    if b.start + k < b.end {
                        out.push(b.start + k);
                    }
                }
            }
        }
        out
    }

    /// El vecino en esa dirección, o el mismo si no hay más.
    pub fn next(&self, i: usize, way: Way) -> usize {
        let Some(b) = self.bands.get(self.band(i)) else { return i };
        let k = (i - b.start) as isize;
        let by = match (way, self.down) {
            (Way::Left, false) | (Way::Up, true) => -1,
            (Way::Right, false) | (Way::Down, true) => 1,
            (Way::Up, false) => -(self.cols as isize),
            (Way::Down, false) => self.cols as isize,
            (Way::Left, true) => -(b.lines as isize),
            (Way::Right, true) => b.lines as isize,
        };
        let to = k + by;
        let count = (b.end - b.start) as isize;
        if to >= 0 && to < count {
            return b.start + to as usize;
        }
        // En la última línea incompleta se baja a su final antes de cambiar de grupo
        if by > 1 && !self.down && k / (self.cols as isize) < (count - 1) / self.cols as isize {
            return b.end - 1;
        }
        let me = self.band(i);
        if by > 0 {
            self.bands[me + 1..].iter().find(|b| !b.shut).map_or(i, |b| b.start)
        } else {
            self.bands[..me].iter().rfind(|b| !b.shut).map_or(i, |b| b.end - 1)
        }
    }

    /// El primero o el último que no está plegado.
    pub fn edge(&self, last: bool) -> usize {
        let open = |b: &&Band| !b.shut;
        if last { self.bands.iter().rfind(open).map_or(0, |b| b.end.saturating_sub(1)) } else { self.bands.iter().find(open).map_or(0, |b| b.start) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heads(shut: bool) -> Vec<(Arc<str>, usize, usize, bool)> {
        vec![("a".into(), 0, 5, false), ("b".into(), 5, 7, shut), ("c".into(), 7, 9, false)]
    }

    #[test]
    fn only_what_shows_is_listed() {
        let g = Grid::new(View::Details, vec![("".into(), 0, 5000, false)], 0.0, 0.0, 500.0, 1.0);
        assert_eq!(g.seen(3000.0, 3090.0), [100, 101, 102]);
        assert_eq!(g.tall, 150_000.0);
        for view in [View::Large, View::Small, View::List, View::Tiles] {
            let g = Grid::new(view, heads(false), 4.0, 9.0, 700.0, 1.25);
            let mut all = g.seen(0.0, g.tall);
            all.sort();
            assert_eq!(all, (0..9).collect::<Vec<_>>(), "{view:?}");
            for i in 0..9 {
                let r = g.at(i).unwrap();
                assert!(g.seen(r.top + 1.0, r.bottom - 1.0).contains(&i) && r.right <= 705.0, "{view:?} {i}");
            }
        }
    }

    #[test]
    fn a_folded_group_is_skipped() {
        let g = Grid::new(View::Medium, heads(true), 0.0, 0.0, 300.0, 1.0);
        assert_eq!(g.cols, 3);
        assert!(g.at(5).is_none() && g.at(7).is_some());
        assert_eq!(g.next(4, Way::Right), 7);
        assert_eq!(g.next(7, Way::Up), 4);
        assert_eq!((g.next(2, Way::Down), g.next(4, Way::Down), g.next(8, Way::Down)), (4, 7, 8));
        assert_eq!((g.edge(false), g.edge(true)), (0, 8));
        let g = Grid::new(View::List, heads(false), 0.0, 0.0, 700.0, 1.0);
        assert_eq!((g.next(0, Way::Down), g.next(0, Way::Right), g.next(0, Way::Left)), (1, 2, 0));
    }
}
