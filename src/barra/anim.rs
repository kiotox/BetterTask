//! Animación y colocación de los elementos de una barra. Sin llamadas a Windows.

use crate::barra::gfx::Icon;

pub const START: u32 = 0;
pub const QUICK: u32 = 1;
pub const CLOCK: u32 = 2;
pub const PERF: u32 = 3;
pub const TRAY: u32 = 4;
pub const NET: u32 = 5;
pub const MEDIA: u32 = 6;
pub const POWER: u32 = 7;
pub const SOUND: u32 = 8;
pub const FIRST_APP: u32 = 10;

/// Acerca `v` a `target` con suavizado exponencial, independiente de los FPS.
/// Devuelve `true` si ha cambiado algo.
pub fn approach(v: &mut f32, target: f32, dt: f32, tau: f32, eps: f32) -> bool {
    if *v == target {
        return false;
    }
    *v += (target - *v) * (1.0 - (-dt / tau).exp());
    if (*v - target).abs() < eps {
        *v = target;
    }
    true
}

/// Transición de duración fija con suavizado de salida.
#[derive(Clone, Copy)]
pub struct Tween {
    from: f32,
    to: f32,
    t: f32,
    dur: f32,
}

impl Tween {
    pub fn at(v: f32) -> Self {
        Self { from: v, to: v, t: 1.0, dur: 1.0 }
    }

    /// Va hacia `to` desde el punto en que esté, aunque quede a medias.
    pub fn go(&mut self, to: f32, dur: f32) {
        if to != self.to {
            *self = Self { from: self.value(), to, t: 0.0, dur };
        }
    }

    pub fn to(&self) -> f32 {
        self.to
    }

    pub fn value(&self) -> f32 {
        if self.done() {
            return self.to;
        }
        let left = 1.0 - self.t / self.dur;
        self.to + (self.from - self.to) * left * left * left
    }

    pub fn done(&self) -> bool {
        self.t >= self.dur
    }

    pub fn step(&mut self, dt: f32) {
        self.t = (self.t + dt).min(self.dur);
    }

    pub fn snap(&mut self) {
        self.t = self.dur;
    }

    /// Desplaza el recorrido entero sin que se note: cambia el origen de la medida.
    pub fn shift(&mut self, by: f32) {
        self.from += by;
        self.to += by;
    }
}

#[derive(Clone)]
pub struct Item {
    pub id: u32,
    pub icon: Option<Icon>,
    // Objetivos
    pub to_x: f32,
    pub to_w: f32,
    pub shown: bool,
    pub hovered: bool,
    pub pressed: bool,
    pub running: bool,
    pub active: bool,
    pub attention: bool,
    /// Se está arrastrando: va por encima de los demás.
    pub lifted: bool,
    pub to_zoom: f32,
    // Valores animados
    pub x: f32,
    pub w: f32,
    pub vis: f32,
    pub hover: f32,
    pub press: f32,
    pub run: f32,
    pub act: f32,
    pub zoom: f32,
}

impl Item {
    pub fn new(id: u32) -> Self {
        Self {
            id,
            icon: None,
            to_x: 0.0,
            to_w: 0.0,
            shown: true,
            hovered: false,
            pressed: false,
            running: false,
            active: false,
            attention: false,
            lifted: false,
            to_zoom: 1.0,
            x: 0.0,
            w: 0.0,
            vis: 0.0,
            hover: 0.0,
            press: 0.0,
            run: 0.0,
            act: 0.0,
            zoom: 1.0,
        }
    }

    fn b(v: bool) -> f32 {
        if v { 1.0 } else { 0.0 }
    }

    pub fn step(&mut self, dt: f32) -> bool {
        let mut moving = approach(&mut self.x, self.to_x, dt, 0.070, 0.2);
        moving |= approach(&mut self.w, self.to_w, dt, 0.070, 0.2);
        moving |= approach(&mut self.vis, Self::b(self.shown), dt, 0.070, 0.01);
        moving |= approach(&mut self.hover, Self::b(self.hovered), dt, 0.050, 0.01);
        moving |= approach(&mut self.press, Self::b(self.pressed), dt, 0.035, 0.01);
        moving |= approach(&mut self.run, Self::b(self.running), dt, 0.070, 0.01);
        moving |= approach(&mut self.act, Self::b(self.active), dt, 0.070, 0.01);
        // Con esta constante recorre el 97 % en unos 180 ms
        moving |= approach(&mut self.zoom, self.to_zoom, dt, 0.050, 0.004);
        moving
    }

    pub fn settled(&self) -> bool {
        self.x == self.to_x
            && self.w == self.to_w
            && self.vis == Self::b(self.shown)
            && self.hover == Self::b(self.hovered)
            && self.press == Self::b(self.pressed)
            && self.run == Self::b(self.running)
            && self.act == Self::b(self.active)
            && self.zoom == self.to_zoom
    }

    /// Salta al estado final, para la primera colocación o sin animaciones.
    pub fn snap(&mut self) {
        self.x = self.to_x;
        self.w = self.to_w;
        self.vis = Self::b(self.shown);
        self.hover = Self::b(self.hovered);
        self.press = Self::b(self.pressed);
        self.run = Self::b(self.running);
        self.act = Self::b(self.active);
        self.zoom = self.to_zoom;
    }

    /// Botones que crecen al pasar el ratón: Inicio y las aplicaciones.
    pub fn grows(&self) -> bool {
        self.id == START || self.id >= FIRST_APP
    }

    pub fn gone(&self) -> bool {
        !self.shown && self.vis == 0.0
    }
}

/// Lo que hay que repartir entre las tres islas, en píxeles.
pub struct Content {
    pub width: f32,
    /// Hasta el borde de la pantalla.
    pub margin: f32,
    /// Hueco mínimo entre islas.
    pub gap: f32,
    pub pad: f32,
    /// Ancho mayor y menor del reproductor; ceros si no hay.
    pub player: (f32, f32),
    /// Lo mismo del monitor de rendimiento.
    pub perf: (f32, f32),
    /// Lo que va siempre en la isla de la izquierda: los botones de encendido y de sonido.
    pub fixed: f32,
    pub right: f32,
    pub count: usize,
    pub slot: f32,
}

#[derive(Debug, PartialEq)]
pub struct Spread {
    pub player: f32,
    pub perf: f32,
    /// Principio de los botones.
    pub apps: f32,
    pub slot: f32,
}

/// Reparte un ancho entre el reproductor y el monitor, cada uno entre su mayor y su menor.
pub fn share(room: f32, player: (f32, f32), perf: (f32, f32)) -> (f32, f32) {
    let first = (room - player.1).min(perf.0).max(perf.1);
    ((room - first).min(player.0).max(player.1).floor(), first.floor())
}

/// Coloca las islas. Si no caben, cede el reproductor, después el monitor, después se
/// desplaza el centro y solo al final se estrechan las aplicaciones.
pub fn spread(c: &Content) -> Spread {
    let apps = c.slot * c.count as f32 + c.pad * 2.0;
    // Lo que puede ocupar el contenido de la izquierda con el centro donde le toca
    let centered = ((c.width - apps) / 2.0).round();
    let limit = c.width - c.margin - c.right - c.pad * 2.0 - c.gap;
    let start = centered.min((limit - apps).floor());
    let room = start - c.gap - c.margin - c.pad * 2.0 - c.fixed;
    let least = c.player.1 + c.perf.1;
    // Desplazando el centro hasta la isla de la derecha
    let shifted = (limit - apps).floor() - c.gap - c.margin - c.pad * 2.0 - c.fixed;
    let room = if least <= room { room } else { shifted };
    let (player, perf) = if least > room {
        // No cabe todo: antes el monitor que el reproductor
        if c.perf.1 > 0.0 && c.perf.1 <= room { (0.0, c.perf.0.min(room)) } else { (0.0, 0.0) }
    } else if c.player.1 + c.perf.0 <= room {
        (c.player.0.min(room - c.perf.0), c.perf.0)
    } else {
        (c.player.1, room - c.player.1)
    };
    let (player, perf) = (player.floor(), perf.floor());
    let content = player + perf + c.fixed;
    let used = if content > 0.0 { c.margin + content + c.pad * 2.0 + c.gap } else { c.margin };
    let x = start.max(used);
    let slot = c.slot.min(((limit - x - c.pad * 2.0) / c.count.max(1) as f32).max(1.0));
    Spread { player, perf, apps: x + c.pad, slot }
}

/// Posición inicial y ancho de cada hueco para `count` botones, dejando `right`
/// píxeles para la zona del reloj. Si no caben, los huecos se estrechan.
pub fn slots(width: f32, right: f32, count: usize, slot: f32, margin: f32, centered: bool) -> (f32, f32) {
    let room = (width - right - margin * 2.0).max(1.0);
    let slot = slot.min(room / count.max(1) as f32);
    let total = slot * count as f32;
    let x = if centered {
        ((width - total) / 2.0).min(width - right - margin - total).max(margin)
    } else {
        margin
    };
    (x.round(), slot)
}

/// Barra flotante: borde izquierdo y ancho de hueco para que quede centrada.
/// `fixed` es lo que ocupa todo lo que no son botones y `gap`, el margen lateral.
pub fn dock(width: f32, fixed: f32, count: usize, slot: f32, gap: f32) -> (f32, f32) {
    let room = (width - gap * 2.0 - fixed).max(1.0);
    let slot = slot.min(room / count.max(1) as f32);
    (((width - fixed - slot * count as f32) / 2.0).round().max(0.0), slot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approach_reaches_target_and_stops() {
        let mut v = 0.0;
        let mut frames = 0;
        while approach(&mut v, 1.0, 1.0 / 120.0, 0.05, 0.01) {
            frames += 1;
            assert!(frames < 200, "no termina");
        }
        assert_eq!(v, 1.0);
    }

    #[test]
    fn approach_does_not_depend_on_frame_rate() {
        let (mut a, mut b) = (0.0, 0.0);
        for _ in 0..6 {
            approach(&mut a, 1.0, 1.0 / 60.0, 0.1, 0.0001);
        }
        for _ in 0..36 {
            approach(&mut b, 1.0, 1.0 / 360.0, 0.1, 0.0001);
        }
        assert!((a - b).abs() < 0.001);
    }

    #[test]
    fn slots_are_centered_when_there_is_room() {
        assert_eq!(slots(1920.0, 140.0, 10, 44.0, 8.0, true), (740.0, 44.0));
        assert_eq!(slots(1920.0, 140.0, 10, 44.0, 8.0, false), (8.0, 44.0));
    }

    #[test]
    fn slots_never_overlap_the_clock() {
        for count in 1..80 {
            let (x, w) = slots(1080.0, 140.0, count, 44.0, 8.0, true);
            assert!(x >= 8.0);
            assert!(x + w * count as f32 <= 1080.0 - 140.0 + 0.5, "{count}");
        }
    }

    #[test]
    fn dock_is_centered_and_stays_inside() {
        assert_eq!(dock(1000.0, 200.0, 10, 48.0, 12.0), (160.0, 48.0));
        for count in 1..80 {
            let (x, w) = dock(1080.0, 330.0, count, 48.0, 12.0);
            assert!(x >= 11.0 && x + 330.0 + w * count as f32 <= 1069.0, "{count}");
        }
    }

    #[test]
    fn islands_never_touch_and_apps_give_way_last() {
        for width in [1080.0, 1366.0, 1920.0] {
            let mut last = f32::MAX;
            for count in 1..60 {
                for player in [(0.0, 0.0), (190.0, 66.0)] {
                    for (perf, fixed) in [((0.0, 0.0), 0.0), ((120.0, 102.0), 0.0), ((0.0, 0.0), 34.0), ((120.0, 102.0), 34.0)] {
                        let c = Content { width, margin: 8.0, gap: 10.0, pad: 6.0, player, perf, fixed, right: 200.0, count, slot: 38.0 };
                        let s = spread(&c);
                        let content = s.player + s.perf + fixed;
                        let left = if content > 0.0 { 8.0 + content + 12.0 + 10.0 } else { 8.0 };
                        let end = s.apps + s.slot * count as f32 + 6.0;
                        assert!(s.apps - 6.0 >= left - 0.5, "{width} {count}: {s:?}");
                        assert!(end + 10.0 <= width - 8.0 - 212.0 + 0.5, "{width} {count}: {s:?}");
                        assert!(s.player == 0.0 || s.player >= 66.0);
                        assert!(s.perf == 0.0 || s.perf >= 102.0);
                        // Los iconos solo se estrechan cuando ya no queda nada a la izquierda
                        assert!(s.slot == 38.0 || s.player + s.perf == 0.0, "{width} {count}: {s:?}");
                        if player.0 > 0.0 && perf.0 > 0.0 && fixed == 0.0 {
                            assert!(s.player <= last);
                            last = s.player;
                        }
                    }
                }
            }
        }
        // Lo normal: centro exacto y todo entero
        let c = Content { width: 1080.0, margin: 8.0, gap: 10.0, pad: 6.0, player: (190.0, 66.0), perf: (120.0, 102.0), fixed: 0.0, right: 200.0, count: 9, slot: 38.0 };
        assert_eq!(spread(&c), Spread { player: 190.0, perf: 120.0, apps: 369.0, slot: 38.0 });
    }

    #[test]
    fn a_tween_can_turn_back_halfway() {
        let mut t = Tween::at(0.0);
        t.go(1.0, 0.28);
        t.step(0.1);
        let half = t.value();
        assert!(half > 0.0 && half < 1.0);
        t.go(0.0, 0.28);
        assert!((t.value() - half).abs() < 0.001);
        t.step(0.3);
        assert!(t.done() && t.value() == 0.0);
    }

    #[test]
    fn hidden_items_end_up_gone() {
        let mut item = Item::new(FIRST_APP);
        item.snap();
        item.shown = false;
        while item.step(1.0 / 120.0) {}
        assert!(item.gone() && item.settled());
    }
}
