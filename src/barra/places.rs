//! Dónde está cada isla: sitio elegido al arrastrarla, imanes y huecos libres.
//! Sin llamadas a Windows, salvo leer y escribir el archivo.
//!
//! Cada sitio se guarda respecto al borde o al centro más cercano y en puntos, así vale
//! aunque cambien la resolución, la escala o el tamaño de la isla.

use crate::comun::paint::Rect;
use crate::comun::util::beside_exe;

const FILE: &str = "BetterTask.posiciones";
const LIMIT: usize = 100;

/// Trozo de la barra que se mueve por su cuenta.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    /// Reproductor y monitor de rendimiento.
    Left,
    /// Inicio y aplicaciones.
    Apps,
    /// Bandeja, red, ajustes y reloj.
    Status,
    /// La barra entera, sin separar.
    Whole,
}

const NAMES: [(Group, &str); 4] =
    [(Group::Left, "izquierda"), (Group::Apps, "centro"), (Group::Status, "derecha"), (Group::Whole, "entera")];

pub fn name(group: Group) -> &'static str {
    NAMES.iter().find(|n| n.0 == group).map_or("", |n| n.1)
}

pub fn named(name: &str) -> Option<Group> {
    NAMES.iter().find(|n| n.1 == name).map(|n| n.0)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Left,
    Top,
    Right,
    Bottom,
}

pub const SIDES: [Side; 4] = [Side::Left, Side::Top, Side::Right, Side::Bottom];

/// En cada eje, a qué se ancla (0: principio, 0,5: centro, 1: final) y a cuántos puntos.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Place {
    pub x: (f32, f32),
    pub y: (f32, f32),
}

/// Sitio de una isla en un monitor.
#[derive(Clone, PartialEq, Debug)]
pub struct Saved {
    pub monitor: String,
    pub group: Group,
    pub place: Place,
}

fn axis(from: f32, size: f32, room: f32, scale: f32) -> (f32, f32) {
    let free = room - size;
    [0.0, 1.0, 0.5]
        .map(|f| (f, (from - free * f) / scale))
        .into_iter()
        .min_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
        .unwrap_or_default()
}

impl Place {
    pub fn of(r: &Rect, room: (f32, f32), scale: f32) -> Self {
        Self { x: axis(r.left, r.right - r.left, room.0, scale), y: axis(r.top, r.bottom - r.top, room.1, scale) }
    }

    /// Zona que le toca con ese tamaño, siempre dentro de la pantalla.
    pub fn rect(&self, size: (f32, f32), room: (f32, f32), scale: f32) -> Rect {
        let at = |a: (f32, f32), size: f32, room: f32| (room - size) * a.0 + a.1 * scale;
        inside((at(self.x, size.0, room.0), at(self.y, size.1, room.1)), size, room)
    }
}

/// Lleva una zona dentro de la pantalla.
pub fn inside(at: (f32, f32), size: (f32, f32), room: (f32, f32)) -> Rect {
    let fit = |v: f32, size: f32, room: f32| v.min(room - size).max(0.0).round();
    let (left, top) = (fit(at.0, size.0, room.0), fit(at.1, size.1, room.1));
    Rect { left, top, right: left + size.0, bottom: top + size.1 }
}

/// Si dos islas quedan a menos de `gap`.
pub fn touch(a: &Rect, b: &Rect, gap: f32) -> bool {
    a.right + gap > b.left + 0.5 && b.right + gap > a.left + 0.5 && a.bottom + gap > b.top + 0.5 && b.bottom + gap > a.top + 0.5
}

/// El sitio libre más cercano al que se pide.
pub fn free(want: &Rect, others: &[Rect], gap: f32, room: (f32, f32)) -> Rect {
    let size = (want.right - want.left, want.bottom - want.top);
    let (mut xs, mut ys) = (vec![want.left], vec![want.top]);
    for o in others {
        xs.extend([o.left - gap - size.0, o.right + gap]);
        ys.extend([o.top - gap - size.1, o.bottom + gap]);
    }
    let far = |r: &Rect| (r.left - want.left).powi(2) + (r.top - want.top).powi(2);
    xs.iter()
        .flat_map(|x| ys.iter().map(|y| inside((*x, *y), size, room)))
        .filter(|r| !others.iter().any(|o| touch(r, o, gap)))
        .min_by(|a, b| far(a).total_cmp(&far(b)))
        .unwrap_or(*want)
}

/// El sitio libre más cercano al que se pide, siempre pegado a uno de los cuatro bordes.
pub fn docked(want: &Rect, others: &[Rect], margin: f32, gap: f32, room: (f32, f32)) -> Rect {
    let size = (want.right - want.left, want.bottom - want.top);
    let far = (room.0 - margin - size.0, room.1 - margin - size.1);
    let (mut xs, mut ys) = (vec![want.left], vec![want.top]);
    for o in others {
        xs.extend([o.left - gap - size.0, o.right + gap]);
        ys.extend([o.top - gap - size.1, o.bottom + gap]);
    }
    let flat = xs.iter().flat_map(|x| [margin, far.1].map(|y| (x.min(far.0).max(margin), y)));
    let upright = ys.iter().flat_map(|y| [margin, far.0].map(|x| (x, y.min(far.1).max(margin))));
    let away = |r: &Rect| (r.left - want.left).powi(2) + (r.top - want.top).powi(2);
    flat.chain(upright)
        .map(|at| inside(at, size, room))
        .filter(|r| !others.iter().any(|o| touch(r, o, gap)))
        .min_by(|a, b| away(a).total_cmp(&away(b)))
        .unwrap_or_else(|| free(want, others, gap, room))
}

/// Reúne los tramos de un borde que se tocan o quedan a menos de `near`: para cada uno, el
/// primero de su grupo.
pub fn chains(spans: &[(f32, f32)], near: f32) -> Vec<usize> {
    let mut lead: Vec<usize> = (0..spans.len()).collect();
    loop {
        let before = lead.clone();
        for i in 0..spans.len() {
            for j in 0..i {
                let (a, b) = (spans[i], spans[j]);
                if a.0 <= b.1 + near && b.0 <= a.1 + near {
                    let first = lead[i].min(lead[j]);
                    (lead[i], lead[j]) = (first, first);
                }
            }
        }
        if lead == before {
            return lead;
        }
    }
}

/// Imán: bordes con su margen, centro de la pantalla, y alineada o pegada a otras islas.
pub fn magnet(r: &Rect, others: &[Rect], margin: f32, gap: f32, reach: f32, room: (f32, f32)) -> (f32, f32) {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let mut xs = vec![margin, room.0 - margin - w, ((room.0 - w) / 2.0).round()];
    let mut ys = vec![margin, room.1 - margin - h, ((room.1 - h) / 2.0).round()];
    for o in others {
        xs.extend([o.left, o.right - w]);
        ys.extend([o.top, o.bottom - h]);
        // Pegarse a otra solo tiene sentido si están una junto a la otra
        if r.top < o.bottom + reach && o.top < r.bottom + reach {
            xs.extend([o.right + gap, o.left - gap - w]);
        }
        if r.left < o.right + reach && o.left < r.right + reach {
            ys.extend([o.bottom + gap, o.top - gap - h]);
        }
    }
    let near = |v: f32, list: Vec<f32>| {
        list.into_iter()
            .filter(|c| (c - v).abs() <= reach)
            .min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs()))
            .unwrap_or(v)
    };
    (near(r.left, xs), near(r.top, ys))
}

/// Distancia a cada borde, en el orden de `SIDES`.
pub fn gaps(r: &Rect, room: (f32, f32)) -> [f32; 4] {
    [r.left, r.top, room.0 - r.right, room.1 - r.bottom]
}

/// Borde por el que se esconde: el más cercano, evitando los que dan a otro monitor, que se
/// cruzan sin querer, salvo que esté pegada a uno de ellos. Los empates son del de abajo.
pub fn side(r: &Rect, room: (f32, f32), stuck: f32, shared: [bool; 4]) -> Side {
    let gaps = gaps(r, room);
    let cost = |i: usize| if shared[i] && gaps[i] > stuck { f32::MAX } else { gaps[i] };
    let best = [3, 1, 0, 2].into_iter().reduce(|a, b| if cost(b) < cost(a) { b } else { a });
    SIDES[best.unwrap_or(3)]
}

pub fn load() -> Vec<Saved> {
    parse(&beside_exe(FILE).and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default())
}

fn parse(text: &str) -> Vec<Saved> {
    let line = |l: &str| {
        let (key, value) = l.rsplit_once('=')?;
        let (monitor, name) = key.rsplit_once('|')?;
        let group = named(name)?;
        let n: Vec<f32> = value.split(';').map(|v| v.trim().parse().ok()).collect::<Option<_>>()?;
        let [fx, x, fy, y] = n[..] else { return None };
        let good = [fx, fy].iter().all(|f| [0.0, 0.5, 1.0].contains(f)) && [x, y].iter().all(|v| v.abs() < 20_000.0);
        good.then(|| Saved { monitor: monitor.into(), group, place: Place { x: (fx, x), y: (fy, y) } })
    };
    text.lines().filter_map(line).take(LIMIT).collect()
}

fn text(list: &[Saved]) -> String {
    list.iter()
        .rev()
        .take(LIMIT)
        .rev()
        .map(|s| {
            let (x, y) = (s.place.x, s.place.y);
            format!("{}|{}={};{:.2};{};{:.2}\n", s.monitor, name(s.group), x.0, x.1, y.0, y.1)
        })
        .collect()
}

pub fn save(list: &[Saved]) {
    if let Some(path) = beside_exe(FILE) {
        if list.is_empty() {
            let _ = std::fs::remove_file(path);
        } else {
            let _ = std::fs::write(path, text(list));
        }
    }
}

/// Si alguna isla está guardada arriba: puede haber espacio reservado en ese borde.
pub fn any_at_top() -> bool {
    load().iter().any(|s| s.place.y.0 == 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: (f32, f32) = (1920.0, 1080.0);

    fn at(left: f32, top: f32, w: f32) -> Rect {
        Rect { left, top, right: left + w, bottom: top + 44.0 }
    }

    fn corner(r: &Rect) -> (f32, f32) {
        (r.left, r.top)
    }

    #[test]
    fn a_place_survives_size_and_resolution_changes() {
        // Pegada abajo a la derecha sigue ahí aunque cambie todo
        let p = Place::of(&at(1712.0, 1028.0, 200.0), ROOM, 1.0);
        assert_eq!(p, Place { x: (1.0, -8.0), y: (1.0, -8.0) });
        assert_eq!(corner(&p.rect((300.0, 88.0), (2560.0, 1440.0), 2.0)), (2244.0, 1336.0));
        // La centrada crece hacia los dos lados
        let p = Place::of(&at(860.0, 518.0, 200.0), ROOM, 1.0);
        assert_eq!(p.x, (0.5, 0.0));
        assert_eq!(corner(&p.rect((300.0, 44.0), ROOM, 1.0)), (810.0, 518.0));
        // En una pantalla más pequeña no se sale
        let r = Place::of(&at(700.0, 300.0, 200.0), ROOM, 1.0).rect((200.0, 44.0), (640.0, 320.0), 1.0);
        assert!(r.left >= 0.0 && r.right <= 640.0 && r.top >= 0.0 && r.bottom <= 320.0);
    }

    #[test]
    fn a_dropped_island_never_covers_another() {
        let others = [at(8.0, 1028.0, 330.0), at(700.0, 1028.0, 500.0), at(1700.0, 1028.0, 212.0)];
        for x in (0..1900).step_by(37) {
            for y in (0..1080).step_by(23) {
                let r = free(&inside((x as f32, y as f32), (260.0, 44.0), ROOM), &others, 10.0, ROOM);
                assert!(!others.iter().any(|o| touch(&r, o, 10.0)), "{x} {y}: {r:?}");
                assert!(r.left >= 0.0 && r.top >= 0.0 && r.right <= 1920.0 && r.bottom <= 1080.0);
            }
        }
        // Sin estorbos se queda donde se suelta
        let r = free(&at(400.0, 500.0, 260.0), &others, 10.0, ROOM);
        assert_eq!(corner(&r), (400.0, 500.0));
        // Encima de otra, al hueco de al lado
        let r = free(&at(390.0, 1028.0, 260.0), &[at(8.0, 1028.0, 400.0)], 10.0, ROOM);
        assert_eq!(corner(&r), (418.0, 1028.0));
    }

    #[test]
    fn a_docked_island_goes_to_the_nearest_edge() {
        let dock = |l, t, o: &[Rect]| corner(&docked(&at(l, t, 200.0), o, 8.0, 10.0, ROOM));
        assert_eq!(dock(700.0, 100.0, &[]), (700.0, 8.0));
        assert_eq!(dock(700.0, 900.0, &[]), (700.0, 1028.0));
        assert_eq!(dock(60.0, 500.0, &[]), (8.0, 500.0));
        assert_eq!(dock(1650.0, 500.0, &[]), (1712.0, 500.0));
        // Una que ya estaba en su borde, o en una esquina, no se mueve
        assert_eq!(dock(400.0, 1028.0, &[]), (400.0, 1028.0));
        assert_eq!(dock(8.0, 8.0, &[]), (8.0, 8.0));
        // Ocupado: al lado de la que ya está
        assert_eq!(dock(420.0, 1000.0, &[at(400.0, 1028.0, 300.0)]), (190.0, 1028.0));
    }

    #[test]
    fn docked_islands_never_overlap_nor_leave_the_edges() {
        for room in [ROOM, (1080.0, 1920.0)] {
            let mut others: Vec<Rect> = Vec::new();
            for (x, y, w) in [(500.0, 500.0, 330.0), (480.0, 520.0, 500.0), (510.0, 510.0, 212.0), (500.0, 505.0, 260.0)] {
                let r = docked(&at(x, y, w), &others, 8.0, 10.0, room);
                assert!(!others.iter().any(|o| touch(&r, o, 10.0)), "{r:?}");
                assert!(gaps(&r, room).contains(&8.0), "{r:?}");
                others.push(r);
            }
        }
    }

    #[test]
    fn only_neighbours_share_a_line() {
        // Las tres de siempre, repartidas por el borde: cada una la suya
        assert_eq!(chains(&[(8.0, 338.0), (700.0, 1200.0), (1700.0, 1912.0)], 20.0), [0, 1, 2]);
        // Pegadas, una para todas aunque lleguen desordenadas
        assert_eq!(chains(&[(8.0, 100.0), (220.0, 300.0), (110.0, 210.0)], 20.0), [0, 0, 0]);
        assert_eq!(chains(&[(8.0, 100.0), (900.0, 950.0), (110.0, 210.0)], 20.0), [0, 1, 0]);
        assert!(chains(&[], 20.0).is_empty());
    }

    #[test]
    fn magnets_only_pull_when_close() {
        let pull = |l, t, o: &[Rect]| magnet(&at(l, t, 200.0), o, 8.0, 10.0, 14.0, ROOM);
        assert_eq!(pull(15.0, 1020.0, &[]), (8.0, 1028.0));
        assert_eq!(pull(866.0, 510.0, &[]), (860.0, 518.0));
        assert_eq!(pull(400.0, 300.0, &[]), (400.0, 300.0));
        // A continuación de otra, y a su altura
        assert_eq!(pull(616.0, 295.0, &[at(300.0, 300.0, 300.0)]), (610.0, 300.0));
        // De lejos no se pega a su lado
        assert_eq!(pull(616.0, 800.0, &[at(300.0, 300.0, 300.0)]), (616.0, 800.0));
    }

    #[test]
    fn it_hides_through_the_nearest_edge_that_ends_the_desktop() {
        let none = [false; 4];
        assert_eq!(side(&at(8.0, 1028.0, 300.0), ROOM, 10.0, none), Side::Bottom);
        assert_eq!(side(&at(8.0, 8.0, 300.0), ROOM, 10.0, none), Side::Top);
        assert_eq!(side(&at(8.0, 500.0, 300.0), ROOM, 10.0, none), Side::Left);
        let right = [false, false, true, false];
        assert_eq!(side(&at(1500.0, 600.0, 300.0), ROOM, 10.0, right), Side::Bottom);
        assert_eq!(side(&at(1612.0, 600.0, 300.0), ROOM, 10.0, right), Side::Right);
        assert_eq!(side(&at(500.0, 300.0, 300.0), ROOM, 10.0, [true; 4]), Side::Bottom);
    }

    #[test]
    fn the_file_survives_a_round_trip_and_ignores_rubbish() {
        let one = |group, x, y| Saved { monitor: r"\\?\DISPLAY#AB=C#5&1|2".into(), group, place: Place { x, y } };
        let list = vec![one(Group::Left, (0.0, 8.0), (0.0, 12.5)), one(Group::Whole, (0.5, -3.25), (1.0, -8.0))];
        assert_eq!(parse(&text(&list)), list);
        assert!(parse("hola\nx|centro=1;2\nx|nada=0;0;0;0\nx|centro=0.3;0;0;0\nx|centro=0;NaN;0;0\nx|centro=0;inf;0;0").is_empty());
    }
}
