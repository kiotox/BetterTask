//! El calendario que abre el reloj: siete días o el mes entero, con la semana desde el lunes.
//!
//! Las fechas se llevan como días contados desde el 1 de enero de 1970, así sumar una semana
//! o cambiar de año no necesita casos aparte. No consulta citas ni cuentas.

use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::barra::anim::Tween;
use crate::barra::gfx::{Fonts, Gfx};
use crate::comun::paint::{Brush, Color, Rect};
use crate::comun::settings::Palette;

/// Medidas en puntos.
pub const WIDTH: f32 = 316.0;
pub const EDGE: f32 = 14.0;
/// Títulos de los días y principio de la cuadrícula.
pub const NAMES_TOP: f32 = 130.0;
pub const GRID: f32 = 150.0;
pub const DAY: f32 = 32.0;
pub const WEEK_DAY: f32 = 56.0;
const TURN: f32 = 0.240;

/// Zonas sensibles, en este orden.
pub const BELL: usize = 0;
pub const WEEK: usize = 1;
pub const MONTH: usize = 2;
pub const TODAY: usize = 3;
pub const BACK: usize = 4;
pub const NEXT: usize = 5;
pub const AREAS: [[f32; 4]; 6] = [
    [WIDTH - EDGE - 32.0, 12.0, 32.0, 32.0],
    [EDGE, 56.0, (WIDTH - EDGE * 2.0) / 2.0, 30.0],
    [WIDTH / 2.0, 56.0, (WIDTH - EDGE * 2.0) / 2.0, 30.0],
    [WIDTH - EDGE - 110.0, 95.0, 46.0, 28.0],
    [WIDTH - EDGE - 60.0, 95.0, 30.0, 28.0],
    [WIDTH - EDGE - 30.0, 95.0, 30.0, 28.0],
];

const MONTHS: [&str; 12] = [
    "enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre",
    "diciembre",
];
const DAYS: [&str; 7] = ["lunes", "martes", "miércoles", "jueves", "viernes", "sábado", "domingo"];
pub const LETTERS: [&str; 7] = ["L", "M", "X", "J", "V", "S", "D"];

/// Un día, contado desde el 1 de enero de 1970.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Date(i32);

impl Date {
    pub fn new(year: i32, month: u32, day: u32) -> Self {
        // Se cuenta desde marzo: el día que sobra en los bisiestos queda al final
        let y = if month <= 2 { year - 1 } else { year };
        let era = y.div_euclid(400);
        let in_era = y.rem_euclid(400);
        let of_year = (153 * ((month as i32 + 9) % 12) + 2) / 5 + day as i32 - 1;
        Self(era * 146_097 + in_era * 365 + in_era / 4 - in_era / 100 + of_year - 719_468)
    }

    pub fn now() -> Self {
        let t = unsafe { GetLocalTime() };
        // La versión de prueba puede fingir otro día
        if cfg!(feature = "prueba") {
            if let Some(date) = std::env::var("BETTERTASK_HOY").ok().and_then(|t| Self::parse(&t)) {
                return date;
            }
        }
        Self::new(t.wYear as i32, t.wMonth as u32, t.wDay as u32)
    }

    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('-').map(|p| p.parse::<u32>().ok());
        let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
        ((1..=12).contains(&m) && (1..=31).contains(&d)).then(|| Self::new(y as i32, m, d))
    }

    /// Año, mes y día.
    pub fn parts(self) -> (i32, u32, u32) {
        let z = self.0 + 719_468;
        let (era, day) = (z.div_euclid(146_097), z.rem_euclid(146_097));
        let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
        let left = day - (365 * year + year / 4 - year / 100);
        let m = (5 * left + 2) / 153;
        let month = if m < 10 { m + 3 } else { m - 9 };
        (year + era * 400 + (month <= 2) as i32, month as u32, (left - (153 * m + 2) / 5 + 1) as u32)
    }

    pub fn plus(self, days: i32) -> Self {
        Self(self.0 + days)
    }

    /// 0 es lunes.
    pub fn weekday(self) -> usize {
        (self.0 + 3).rem_euclid(7) as usize
    }

    pub fn monday(self) -> Self {
        self.plus(-(self.weekday() as i32))
    }

    fn first(self) -> Self {
        self.plus(1 - self.parts().2 as i32)
    }

    /// Número de semana del año: manda el año de su jueves.
    pub fn week(self) -> i32 {
        let thursday = self.monday().plus(3);
        (thursday.0 - Self::new(thursday.parts().0, 1, 1).0) / 7 + 1
    }

    /// El mismo día de otro mes, o el último si no lo tiene.
    fn months(self, by: i32) -> Self {
        let (y, m, d) = self.parts();
        let count = y * 12 + m as i32 - 1 + by;
        let first = Self::new(count.div_euclid(12), count.rem_euclid(12) as u32 + 1, 1);
        let last = first.plus(31).first().plus(-1).parts().2;
        first.plus(d.min(last) as i32 - 1)
    }

    /// «mar 29 dic», para el reloj de la barra.
    pub fn short(self) -> String {
        let (_, m, d) = self.parts();
        format!("{} {d} {}", cut(DAYS[self.weekday()]), cut(MONTHS[m as usize - 1]))
    }

    pub fn long(self) -> String {
        let (_, m, d) = self.parts();
        capital(&format!("{}, {d} de {}", DAYS[self.weekday()], MONTHS[m as usize - 1]))
    }
}

fn cut(name: &str) -> String {
    name.chars().take(3).collect()
}

fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect()
}

/// Lo que se enseña: una semana o un mes, el que contiene ese día.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Page {
    pub month: bool,
    pub at: Date,
}

impl Page {
    /// Primer día de la cuadrícula y cuántos lleva.
    pub fn days(self) -> impl Iterator<Item = Date> {
        let (from, count) = if self.month { (self.at.first().monday(), 42) } else { (self.at.monday(), 7) };
        (0..count).map(move |i| from.plus(i))
    }

    /// Si es de otro mes: se pinta apagado.
    pub fn outside(self, day: Date) -> bool {
        self.month && day.first() != self.at.first()
    }

    pub fn has(self, day: Date) -> bool {
        if self.month { day.first() == self.at.first() } else { day.monday() == self.at.monday() }
    }

    pub fn title(self) -> String {
        let (y, m, _) = self.at.parts();
        if self.month {
            return format!("{} de {y}", capital(MONTHS[m as usize - 1]));
        }
        let (from, to) = (self.at.monday(), self.at.monday().plus(6));
        let ((y1, m1, d1), (y2, m2, d2)) = (from.parts(), to.parts());
        let name = |m: u32| cut(MONTHS[m as usize - 1]);
        if m1 == m2 {
            format!("{d1} – {d2} {} {y2}", name(m2))
        } else if y1 == y2 {
            format!("{d1} {} – {d2} {} {y2}", name(m1), name(m2))
        } else {
            // A caballo entre dos años no cabe el año dos veces: los meses ya lo dicen
            format!("{d1} {} – {d2} {}", name(m1), name(m2))
        }
    }

    fn turned(self, by: i32) -> Self {
        Self { at: if self.month { self.at.months(by) } else { self.at.plus(7 * by) }, ..self }
    }
}

pub struct Calendar {
    pub today: Date,
    pub page: Page,
    /// La que se va, y hacia dónde: 1 si la nueva entra por la derecha, 0 si solo se funde.
    pub before: Option<(Page, f32)>,
    pub turn: Tween,
}

impl Calendar {
    pub fn new() -> Self {
        let today = Date::now();
        Self { today, page: Page { month: false, at: today }, before: None, turn: Tween::at(1.0) }
    }

    /// Al abrirse, siempre en hoy.
    pub fn open(&mut self, month: bool) {
        self.today = Date::now();
        self.page = Page { month, at: self.today };
        (self.before, self.turn) = (None, Tween::at(1.0));
    }

    pub fn size(&self) -> (f32, f32) {
        (WIDTH, GRID + if self.page.month { DAY * 6.0 } else { WEEK_DAY } + EDGE)
    }

    fn show(&mut self, page: Page, side: f32) {
        if page != self.page {
            self.before = Some((std::mem::replace(&mut self.page, page), side));
            self.turn = Tween::at(0.0);
            self.turn.go(1.0, TURN);
        }
    }

    pub fn turn_by(&mut self, by: i32) {
        // Lejos de cualquier uso, pero sin dejar que la cuenta se desborde
        let page = self.page.turned(by);
        if (1601..=9999).contains(&page.at.parts().0) {
            self.show(page, by.signum() as f32);
        }
    }

    pub fn go_today(&mut self) {
        let side = if self.at_today() { 0.0 } else if self.page.at < self.today { 1.0 } else { -1.0 };
        self.show(Page { at: self.today, ..self.page }, side);
    }

    pub fn at_today(&self) -> bool {
        self.page.has(self.today)
    }

    /// Cambia de vista sin perder la fecha: desde el mes en curso, a la semana de hoy.
    pub fn set_month(&mut self, month: bool) {
        let at = if self.at_today() { self.today } else if month { self.page.at } else { self.page.at.first() };
        if month != self.page.month {
            self.show(Page { month, at }, 0.0);
        }
    }

    pub fn turning(&self) -> bool {
        self.before.is_some()
    }

    /// Avanza la transición. Devuelve si ha cambiado algo.
    pub fn step(&mut self, dt: f32, animate: bool) -> bool {
        if self.before.is_none() {
            return false;
        }
        if animate {
            self.turn.step(dt);
        } else {
            self.turn.snap();
        }
        if self.turn.done() {
            self.before = None;
        }
        true
    }

    /// `hover` es la zona señalada con el ratón o con el teclado.
    pub fn draw(&self, gfx: &Gfx, hover: Option<usize>, s: f32, p: &Palette, f: &Fonts) {
        let brush = Brush::new(p.text);
        // Sobre píxeles enteros: los mismos números sirven en todas las columnas y al moverse
        let r = |x: f32, y: f32, w: f32, h: f32| {
            let (left, top) = ((x * s).round(), (y * s).round());
            Rect { left, top, right: left + (w * s).round(), bottom: top + (h * s).round() }
        };
        let pill = |a: Rect, radius: f32, c: Color| {
            brush.set(c);
            gfx.round(&a, radius * s, &brush);
        };
        let text = |t: &str, font: &IDWriteTextFormat, a: Rect, c: Color| {
            brush.set(c);
            gfx.text(&t.into(), font, &a, &brush);
        };
        let area = |i: usize| {
            let [x, y, w, h] = AREAS[i];
            r(x, y, w, h)
        };
        let dim = |c: Color, a: f32| Color { a: c.a * a, ..c };

        text(&self.today.long(), &f.heading, r(EDGE + 2.0, 11.0, 230.0, 20.0), p.text);
        let week = format!("{} · Semana {}", self.today.parts().0, self.today.week());
        text(&week, &f.title, r(EDGE + 2.0, 30.0, 230.0, 16.0), p.muted);
        if hover == Some(BELL) {
            pill(area(BELL), 8.0, p.hover);
        }
        text("\u{EA8F}", &f.glyph, area(BELL), p.muted);

        // Selector: la marca se desliza de una vista a la otra
        let t = self.turn.value();
        let place = |page: Page| if page.month { 1.0 } else { 0.0 };
        let goal = place(self.page);
        let mark = self.before.map_or(goal, |(b, _)| place(b) + (goal - place(b)) * t);
        let [x, y, w, h] = AREAS[WEEK];
        pill(r(x, y, w * 2.0, h), 9.0, dim(p.hover, 0.7));
        pill(r(x + 2.0 + w * mark, y + 2.0, w - 4.0, h - 4.0), 7.0, p.back);
        pill(r(x + 2.0 + w * mark, y + 2.0, w - 4.0, h - 4.0), 7.0, p.hover);
        for (i, name, month) in [(WEEK, "7 días", false), (MONTH, "Mes", true)] {
            let on = self.page.month == month;
            text(name, &f.value, area(i), if on || hover == Some(i) { p.text } else { p.muted });
            if hover == Some(i) {
                pill(r(AREAS[i][0] + w / 2.0 - 10.0, y + h - 5.0, 20.0, 2.0), 1.0, p.accent);
            }
        }

        text(&self.page.title(), &f.heading, r(EDGE + 2.0, 95.0, WIDTH - EDGE * 2.0 - 112.0, 28.0), p.text);
        for i in [TODAY, BACK, NEXT] {
            let on = i != TODAY || !self.at_today();
            if on && hover == Some(i) {
                pill(area(i), 7.0, p.hover);
            }
            match i {
                TODAY => text("Hoy", &f.value, area(i), if on { p.accent } else { dim(p.muted, 0.6) }),
                BACK => text("\u{E76B}", &f.small_glyph, area(i), p.text),
                _ => text("\u{E76C}", &f.small_glyph, area(i), p.text),
            }
        }

        let column = (WIDTH - EDGE * 2.0) / 7.0;
        for (i, letter) in LETTERS.iter().enumerate() {
            text(letter, &f.value, r(EDGE + column * i as f32, NAMES_TOP, column, 18.0), if i > 4 { dim(p.muted, 0.7) } else { p.muted });
        }
        let page = |page: Page, x0: f32, y0: f32, a: f32| {
            for (n, day) in page.days().enumerate() {
                let tall = if page.month { DAY } else { WEEK_DAY };
                let (x, y) = (EDGE + x0 + column * (n % 7) as f32, GRID + y0 + tall * (n / 7) as f32);
                let today = day == self.today;
                let (_, m, d) = day.parts();
                let color = match () {
                    _ if today => p.on_accent,
                    _ if page.outside(day) => dim(p.muted, 0.5),
                    _ if n % 7 > 4 => p.muted,
                    _ => p.text,
                };
                if page.month {
                    if today {
                        pill(r(x + column / 2.0 - 14.0, y + 2.0, 28.0, 28.0), 14.0, dim(p.accent, a));
                    }
                    text(&d.to_string(), &f.value, r(x, y, column, tall), dim(color, a));
                } else {
                    pill(r(x + 2.0, y, column - 4.0, tall - 2.0), 9.0, dim(if today { p.accent } else { p.hover }, if today { a } else { a * 0.6 }));
                    text(&d.to_string(), &f.day, r(x, y + 7.0, column, 22.0), dim(color, a));
                    text(&cut(MONTHS[m as usize - 1]), &f.label,r(x, y + 30.0, column, 14.0), dim(if today { p.on_accent } else { p.muted }, a));
                }
            }
        };
        gfx.within(&r(EDGE - 2.0, GRID - 2.0, WIDTH - EDGE * 2.0 + 4.0, DAY * 6.0 + 4.0), || match self.before {
            // Al pasar de periodo una sale por un lado y la otra entra por el contrario
            Some((old, side)) if side != 0.0 => {
                page(old, -side * WIDTH * t, 0.0, 1.0 - t);
                page(self.page, side * WIDTH * (1.0 - t), 0.0, t);
            }
            // Al cambiar de vista, la semana se queda en su fila mientras aparece o se va el mes
            Some((old, _)) => {
                let row = |month: Page| month.days().position(|d| d.monday() == self.page.at.monday()).unwrap_or(0) as f32 / 7.0 * DAY;
                let (from, to) = if self.page.month { (row(self.page) * t, 0.0) } else { (0.0, row(old) * (1.0 - t)) };
                page(old, 0.0, from, (1.0 - t * 1.6).max(0.0));
                page(self.page, 0.0, to, ((t - 0.3) / 0.7).max(0.0));
            }
            None => page(self.page, 0.0, 0.0, 1.0),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, d: u32) -> Date {
        Date::new(y, m, d)
    }

    #[test]
    fn dates_go_there_and_back() {
        assert_eq!((d(1970, 1, 1).0, d(2000, 3, 1).0, d(1969, 12, 31).0), (0, 11_017, -1));
        for n in -200_000..400_000 {
            let (y, m, day) = Date(n).parts();
            assert_eq!(d(y, m, day).0, n);
        }
    }

    #[test]
    fn leap_years() {
        assert_eq!(d(2028, 2, 28).plus(1), d(2028, 2, 29));
        assert_eq!(d(2027, 2, 28).plus(1), d(2027, 3, 1));
        assert_eq!((d(2100, 2, 28).plus(1), d(2000, 2, 28).plus(1)), (d(2100, 3, 1), d(2000, 2, 29)));
        assert_eq!(d(2028, 1, 31).months(1), d(2028, 2, 29));
        assert_eq!(d(2028, 2, 29).months(12), d(2029, 2, 28));
        assert_eq!((d(2026, 12, 31).months(1), d(2027, 1, 31).months(-1)), (d(2027, 1, 31), d(2026, 12, 31)));
    }

    #[test]
    fn weeks_start_on_monday_and_cross_the_year() {
        assert_eq!((d(2026, 12, 29).weekday(), d(2027, 1, 3).weekday()), (1, 6));
        assert_eq!(d(2027, 1, 3).monday(), d(2026, 12, 28));
        let week = Page { month: false, at: d(2026, 12, 29) };
        assert_eq!((week.title().as_str(), week.days().count()), ("28 dic – 3 ene", 7));
        assert_eq!(week.turned(1).title(), "4 – 10 ene 2027");
        assert_eq!(week.turned(-4).title(), "30 nov – 6 dic 2026");
        // 2026 tiene 53 semanas; el 1 de enero de 2027 aún es de la última
        assert_eq!([d(2026, 12, 29), d(2027, 1, 1), d(2027, 1, 4), d(2024, 12, 30), d(2026, 1, 1)].map(Date::week), [53, 53, 1, 1, 1]);
    }

    #[test]
    fn a_month_always_fits_the_grid() {
        for n in 0..600 {
            let page = Page { month: true, at: d(2000, 1, 15).months(n) };
            let days: Vec<Date> = page.days().collect();
            assert_eq!(days[0].weekday(), 0);
            let mine: Vec<u32> = days.iter().filter(|x| !page.outside(**x)).map(|x| x.parts().2).collect();
            let last = page.at.first().plus(31).first().plus(-1).parts().2;
            assert_eq!(mine, (1..=last).collect::<Vec<_>>());
        }
    }

    #[test]
    fn views_keep_the_date() {
        let mut c = Calendar::new();
        c.today = d(2026, 12, 29);
        c.page = Page { month: false, at: c.today };
        c.set_month(true);
        assert_eq!((c.page.title().as_str(), c.at_today()), ("Diciembre de 2026", true));
        c.turn_by(1);
        assert_eq!((c.page.title().as_str(), c.at_today()), ("Enero de 2027", false));
        c.set_month(false);
        assert!(c.page.has(d(2027, 1, 1)));
        c.go_today();
        assert!(c.at_today() && c.before.is_some());
        assert!(c.step(1.0, true) && c.before.is_none() && !c.step(1.0, true));
        assert_eq!((c.today.short(), c.today.long()), ("mar 29 dic".into(), "Martes, 29 de diciembre".into()));
    }
}
