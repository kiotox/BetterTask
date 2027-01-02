//! Aspecto: paletas de color, estilos de las superficies y los colores que salen de juntarlos.
//!
//! Los estilos translúcidos no desenfocan lo que hay detrás: las ventanas de la barra son
//! ventanas en capas y Windows no les pone su material. Es una imitación con transparencia,
//! degradado, brillo en el borde y grano, y nunca baja de la opacidad que hace falta para leer.

use windows::Win32::Graphics::Gdi::{
    GetSysColor, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT, SYS_COLOR_INDEX,
};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

use crate::comun::paint::{premultiply, Color, Skin};
use crate::comun::util::reg_dword;

const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

/// Contraste mínimo del texto y del texto secundario, sea lo que sea lo que haya detrás.
const TEXT_CONTRAST: f32 = 4.5;
const MUTED_CONTRAST: f32 = 3.0;
const ACCENT_CONTRAST: f32 = 4.5;
/// Lo que se pide de más a lo translúcido, por los redondeos de Windows al componerlo.
const SPARE: f32 = 1.01;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PaletteId {
    #[default]
    Current,
    Graphite,
    Arctic,
    Ocean,
    Aurora,
    Amber,
    Custom,
}

impl PaletteId {
    pub const ALL: [Self; 7] =
        [Self::Current, Self::Graphite, Self::Arctic, Self::Ocean, Self::Aurora, Self::Amber, Self::Custom];

    /// Como se escribe en el .ini.
    pub fn key(self) -> &'static str {
        ["actual", "graphite", "arctic", "ocean", "aurora", "amber", "personalizada"][self as usize]
    }

    pub fn name(self) -> &'static str {
        ["Actual", "Graphite", "Arctic", "Ocean", "Aurora", "Amber", "Personalizada"][self as usize]
    }

    pub fn named(key: &str) -> Self {
        Self::ALL.into_iter().find(|p| p.key() == key).unwrap_or_default()
    }

    /// Fondo y acento en oscuro y en claro; `None` en las que no son fijas.
    fn fixed(self) -> Option<[(u32, u32); 2]> {
        match self {
            Self::Graphite => Some([(0x1C1E21, 0xB8C0CC), (0xECEDEF, 0x454E5C)]),
            Self::Arctic => Some([(0x17212C, 0x8FD3FF), (0xEDF6FC, 0x0A628E)]),
            Self::Ocean => Some([(0x0B2330, 0x34D1C6), (0xE2F4F5, 0x00656E)]),
            Self::Aurora => Some([(0x1B1535, 0xAD9FFF), (0xF0ECFB, 0x5440BD)]),
            Self::Amber => Some([(0x241B0F, 0xF2B83D), (0xFBF2E0, 0x805200)]),
            Self::Current | Self::Custom => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Style {
    #[default]
    Classic,
    Acrylic,
    Glass,
}

impl Style {
    pub fn key(self) -> &'static str {
        ["clasico", "acrilico", "liquid"][self as usize]
    }

    pub fn named(key: &str) -> Self {
        [Self::Classic, Self::Acrylic, Self::Glass].into_iter().find(|s| s.key() == key).unwrap_or_default()
    }
}

/// Intensidades y opacidades que se pueden elegir, en tanto por ciento.
pub const INTENSITIES: [u8; 3] = [40, 70, 100];
pub const OPACITIES: [u8; 3] = [70, 85, 100];

/// Lo elegido en Aspecto, aparte del tema claro u oscuro.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Appearance {
    pub palette: PaletteId,
    pub style: Style,
    /// Solo para la paleta personalizada.
    pub back: u32,
    pub accent: u32,
    pub intensity: u8,
    pub opacity: u8,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            palette: PaletteId::Current,
            style: Style::Classic,
            back: 0x2B3A67,
            accent: 0x4CC2FF,
            intensity: 70,
            opacity: 100,
        }
    }
}

/// `#RRGGBB`; nada si no lo es.
pub fn hex(value: &str) -> Option<u32> {
    let digits = value.strip_prefix('#')?;
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
}

/// El valor permitido más cercano; si no es un número, el de fábrica.
pub fn snap(value: &str, allowed: [u8; 3], fallback: u8) -> u8 {
    let Ok(n) = value.parse::<i64>() else { return fallback };
    allowed.into_iter().min_by_key(|a| n.saturating_sub(*a as i64).saturating_abs()).unwrap_or(fallback)
}

/// Lo que Windows tiene puesto y manda sobre lo elegido.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct System {
    /// «Efectos de transparencia» de Windows.
    pub transparency: bool,
    /// Con alto contraste: fondo, texto, resaltado y texto sobre el resaltado de Windows.
    pub contrast: Option<[u32; 4]>,
}

impl Default for System {
    fn default() -> Self {
        Self { transparency: true, contrast: None }
    }
}

impl System {
    pub fn read() -> Self {
        let mut high = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
        let on = unsafe {
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST, high.cbSize, Some(&mut high as *mut _ as *mut _),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .is_ok()
            && high.dwFlags.0 & HCF_HIGHCONTRASTON.0 != 0;
        // Windows los da como 0x00BBGGRR
        let color = |i: SYS_COLOR_INDEX| {
            let c = unsafe { GetSysColor(i) };
            ((c & 0xff) << 16) | (c & 0xff00) | ((c >> 16) & 0xff)
        };
        Self {
            transparency: reg_dword(PERSONALIZE, "EnableTransparency") != Some(0),
            contrast: on.then(|| {
                [COLOR_WINDOW, COLOR_WINDOWTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT].map(color)
            }),
        }
    }
}

pub fn rgba(hex: u32, a: f32) -> Color {
    Color {
        r: ((hex >> 16) & 0xff) as f32 / 255.0,
        g: ((hex >> 8) & 0xff) as f32 / 255.0,
        b: (hex & 0xff) as f32 / 255.0,
        a,
    }
}

pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let l = |x: f32, y: f32| x + (y - x) * t;
    Color { r: l(a.r, b.r), g: l(a.g, b.g), b: l(a.b, b.b), a: l(a.a, b.a) }
}

const WHITE: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
const BLACK: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };

/// Luminancia relativa, como la define WCAG.
fn luminance(c: Color) -> f32 {
    let l = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * l(c.r) + 0.7152 * l(c.g) + 0.0722 * l(c.b)
}

pub fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Lleva `color` hacia `to` lo justo para que cumpla `good`.
fn push(color: Color, to: Color, good: impl Fn(Color) -> bool) -> Color {
    (0..=50).map(|i| mix(color, to, i as f32 / 50.0)).find(|c| good(*c)).unwrap_or(to)
}

/// El color elegido como fondo, tan oscuro o tan claro como pida el tema, con esa intensidad.
fn tint(chosen: Color, base: Color, light: bool, intensity: u8) -> Color {
    let fit = if light {
        push(chosen, WHITE, |c| luminance(c) >= 0.80)
    } else {
        push(chosen, BLACK, |c| luminance(c) <= 0.022)
    };
    mix(base, fit, intensity as f32 / 100.0)
}

/// Cómo se pinta una superficie que no es lisa.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Material {
    pub alpha: f32,
    pub top: Color,
    pub bottom: Color,
    pub rim_top: Color,
    pub rim_bottom: Color,
    /// Reflejo en la parte de arriba.
    pub shine: f32,
    pub grain: f32,
}

impl Material {
    /// Para pintar con este material; `opaque`, en las ventanas que no dejan ver lo de detrás.
    pub fn skin(&self, edge: f32, opaque: bool) -> Skin {
        let a = if opaque { 1.0 } else { self.alpha };
        Skin {
            top: Color { a, ..self.top },
            bottom: Color { a, ..self.bottom },
            rim_top: self.rim_top,
            rim_bottom: self.rim_bottom,
            shine: self.shine,
            grain: self.grain,
            edge,
            over: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Palette {
    pub back: Color,
    pub line: Color,
    pub text: Color,
    pub muted: Color,
    pub hover: Color,
    pub accent: Color,
    /// Lo que se escribe encima del acento.
    pub on_accent: Color,
    /// Opacidad de la sombra de la barra flotante.
    pub shadow: f32,
    /// Nada en el estilo clásico y opaco.
    pub material: Option<Material>,
}

impl Palette {
    /// `t` va de 0 (oscuro) a 1 (claro); los valores intermedios son la transición.
    /// `accent` es el de Windows.
    pub fn new(t: f32, accent: Color, floating: bool, look: &Appearance, system: &System) -> Self {
        if let Some(colors) = system.contrast {
            return Self::high_contrast(colors);
        }
        // Los extremos cumplen el contraste; entre ellos solo se mezcla
        let dark = Self::end(false, accent, floating, look, system);
        if t <= 0.0 {
            return dark;
        }
        let light = Self::end(true, accent, floating, look, system);
        if t >= 1.0 {
            return light;
        }
        let m = |a: Color, b: Color| mix(a, b, t);
        let material = dark.material.zip(light.material).map(|(d, l)| Material {
            alpha: d.alpha + (l.alpha - d.alpha) * t,
            top: m(d.top, l.top),
            bottom: m(d.bottom, l.bottom),
            rim_top: m(d.rim_top, l.rim_top),
            rim_bottom: m(d.rim_bottom, l.rim_bottom),
            shine: d.shine + (l.shine - d.shine) * t,
            grain: d.grain + (l.grain - d.grain) * t,
        });
        Self {
            back: m(dark.back, light.back),
            line: m(dark.line, light.line),
            text: m(dark.text, light.text),
            muted: m(dark.muted, light.muted),
            hover: m(dark.hover, light.hover),
            accent: m(dark.accent, light.accent),
            on_accent: m(dark.on_accent, light.on_accent),
            shadow: dark.shadow + (light.shadow - dark.shadow) * t,
            material,
        }
    }

    /// Uno de los dos temas.
    fn end(light: bool, system_accent: Color, floating: bool, look: &Appearance, system: &System) -> Self {
        let pick = |dark: Color, lit: Color| if light { lit } else { dark };
        let base = pick(rgba(0x18181B, 1.0), rgba(0xF4F4F6, 1.0));
        let text = pick(rgba(0xF2F2F4, 1.0), rgba(0x1B1B1F, 1.0));
        let mut muted = pick(rgba(0xA0A0A8, 1.0), rgba(0x63636B, 1.0));
        let faint = pick(rgba(0xFFFFFF, 0.07), rgba(0x000000, 0.08));

        let (back, line, accent) = match look.palette {
            PaletteId::Current => {
                let (line, accent) = if floating {
                    (pick(rgba(0x2C2C31, 1.0), rgba(0xDCDCE0, 1.0)), pick(rgba(0x4CC2FF, 1.0), rgba(0x0067C0, 1.0)))
                } else {
                    (faint, system_accent)
                };
                (base, line, accent)
            }
            id => {
                let (back, accent) = match id.fixed() {
                    Some(c) => {
                        let (back, accent) = c[light as usize];
                        (rgba(back, 1.0), rgba(accent, 1.0))
                    }
                    None => {
                        let back = tint(rgba(look.back, 1.0), base, light, look.intensity);
                        let accent = push(rgba(look.accent, 1.0), pick(WHITE, BLACK), |c| {
                            contrast(c, back) >= ACCENT_CONTRAST
                        });
                        (back, accent)
                    }
                };
                muted = push(muted, text, |c| contrast(c, back) >= TEXT_CONTRAST);
                (back, if floating { mix(back, text, 0.11) } else { faint }, accent)
            }
        };
        Self {
            back,
            line,
            text,
            muted,
            hover: pick(rgba(0xFFFFFF, 0.09), rgba(0x000000, 0.07)),
            accent,
            on_accent: back,
            // Con cristal, más sombra: parece que está más alto
            shadow: if light { 0.16 } else { 0.34 } * if look.style == Style::Glass { 1.3 } else { 1.0 },
            material: material(light, back, [text, muted, accent], look, system),
        }
    }

    fn high_contrast(colors: [u32; 4]) -> Self {
        let [back, text, mark, on_mark] = colors.map(|c| rgba(c, 1.0));
        Self {
            back,
            line: text,
            text,
            muted: text,
            hover: Color { a: 0.4, ..mark },
            accent: mark,
            on_accent: on_mark,
            shadow: 0.0,
            material: None,
        }
    }
}

fn material(light: bool, back: Color, inks: [Color; 3], look: &Appearance, system: &System) -> Option<Material> {
    // La opacidad solo se elige en la paleta personalizada
    let chosen = if look.palette == PaletteId::Custom { look.opacity as f32 / 100.0 } else { 1.0 };
    let (style_alpha, lift, sink, shine, grain) = match look.style {
        Style::Classic => (1.0, 0.0, 0.0, 0.0, 0.0),
        Style::Acrylic => (0.94, 0.035, 0.0, 0.0, if light { 0.014 } else { 0.022 }),
        Style::Glass => (0.84, 0.07, if light { 0.035 } else { 0.10 }, if light { 0.40 } else { 0.10 }, 0.0),
    };
    let solid = !system.transparency;
    let wanted = if solid { 1.0 } else { style_alpha * chosen };
    if look.style == Style::Classic && wanted >= 1.0 {
        return None;
    }
    let wanted_grain = if solid { 0.0 } else { grain };
    // El relieve se rebaja si con él no se leyera ni con la superficie opaca: sin ninguno queda
    // el fondo, sobre el que todos los colores ya cumplen
    let (top, bottom, shine, grain, alpha) = [1.0, 0.5, 0.0]
        .into_iter()
        .find_map(|k| {
            let (top, bottom) = (mix(back, WHITE, lift * k), mix(back, BLACK, sink * k));
            let (shine, grain) = (shine * k, wanted_grain * k);
            // El reflejo aclara arriba y el grano aclara y oscurece cada punto
            let fills = [top, mix(top, WHITE, shine), bottom].map(|fill| [grained(fill, -grain), grained(fill, grain)]);
            let alpha = readable_alpha(wanted, fills.as_flattened(), back, inks);
            alpha.map(|alpha| (top, bottom, shine, grain, alpha))
        })
        // No se llega: sobre el fondo liso y opaco cumplen todas las tintas que elegimos
        .unwrap_or((back, back, 0.0, 0.0, 1.0));
    let white = |a: f32| Color { a, ..WHITE };
    let black = |a: f32| Color { a, ..BLACK };
    let (rim_top, rim_bottom) = match (look.style, light) {
        (Style::Glass, false) => (white(0.38), white(0.12)),
        (Style::Glass, true) => (white(0.95), black(0.12)),
        (Style::Acrylic, false) => (white(0.13), white(0.07)),
        (Style::Acrylic, true) => (white(0.75), black(0.09)),
        (Style::Classic, false) => (white(0.07), white(0.07)),
        (Style::Classic, true) => (black(0.08), black(0.08)),
    };
    Some(Material { alpha, top, bottom, rim_top, rim_bottom, shine, grain })
}

/// El color de un punto al que el grano ha sumado o restado `by`.
pub fn grained(c: Color, by: f32) -> Color {
    let add = |v: f32| (v + by).clamp(0.0, 1.0);
    Color { r: add(c.r), g: add(c.g), b: add(c.b), a: c.a }
}

/// Lo que se ve de un color con esa opacidad sobre otro opaco, redondeado a ocho bits como lo
/// pintan el pintor y Windows.
fn composed(color: Color, a: f32, behind: Color) -> Color {
    let [b, g, r, alpha] = premultiply(Color { a, ..color }, 1.0);
    let keep = 255 - alpha as u32;
    let on = |front: u8, under: f32| (front as u32 + ((under * 255.0) as u32 * keep + 127) / 255).min(255) as f32 / 255.0;
    Color { r: on(r, behind.r), g: on(g, behind.g), b: on(b, behind.b), a: 1.0 }
}

/// La menor opacidad, a partir de la pedida, con la que se lee sobre blanco y sobre negro. Nada
/// si no se lee ni opaca.
fn readable_alpha(wanted: f32, fills: &[Color], back: Color, [text, muted, accent]: [Color; 3]) -> Option<f32> {
    // El de Windows, en la barra acoplada, puede no verse ni sobre el fondo opaco: no cuenta
    let mark = contrast(accent, back) >= MUTED_CONTRAST;
    let [text, muted, accent] = [text, muted, accent].map(|ink| composed(ink, 1.0, BLACK));
    // Opaco, el fondo liso es el de siempre: no hace falta margen
    let reads = |a: f32| {
        fills.iter().all(|fill| {
            let spare = if a >= 1.0 && *fill == back { 1.0 } else { SPARE };
            [BLACK, WHITE].into_iter().all(|behind| {
                let seen = composed(*fill, a, behind);
                contrast(text, seen) >= TEXT_CONTRAST * spare
                    && contrast(muted, seen) >= MUTED_CONTRAST * spare
                    && (!mark || contrast(accent, seen) >= MUTED_CONTRAST * spare)
            })
        })
    };
    let from = (wanted * 100.0).round() as u32;
    (from..=100).map(|a| a as f32 / 100.0).find(|a| reads(*a))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comun::paint::{Painter, Rect};
    use windows::Win32::Foundation::RECT;

    fn look(palette: PaletteId, style: Style) -> Appearance {
        Appearance { palette, style, ..Default::default() }
    }

    fn at(t: f32, floating: bool, look: &Appearance) -> Palette {
        Palette::new(t, rgba(0x0078D4, 1.0), floating, look, &System::default())
    }

    #[test]
    fn the_current_look_is_exactly_the_one_before() {
        for floating in [true, false] {
            for (t, back, text, muted, shadow) in
                [(0.0, 0x18181B, 0xF2F2F4, 0xA0A0A8, 0.34), (1.0, 0xF4F4F6, 0x1B1B1F, 0x63636B, 0.16)]
            {
                let p = at(t, floating, &Appearance::default());
                assert_eq!((p.back, p.text, p.muted, p.shadow), (rgba(back, 1.0), rgba(text, 1.0), rgba(muted, 1.0), shadow));
                assert_eq!(p.material, None);
                let accent = if !floating { 0x0078D4 } else if t == 0.0 { 0x4CC2FF } else { 0x0067C0 };
                assert_eq!(p.accent, rgba(accent, 1.0));
            }
        }
        assert_eq!(at(0.0, true, &Appearance::default()).line, rgba(0x2C2C31, 1.0));
        assert_eq!(at(1.0, false, &Appearance::default()).line, rgba(0x000000, 0.08));
    }

    /// Todas las paletas y estilos, y la personalizada con colores extremos.
    #[test]
    fn every_combination_can_be_read_over_anything() {
        let mut looks = Vec::new();
        for style in [Style::Classic, Style::Acrylic, Style::Glass] {
            for palette in PaletteId::ALL {
                looks.push(look(palette, style));
            }
            // Un gris que pasa justo sobre negro y se pierde al transparentar
            let grey = Appearance { back: 0, accent: 0x757575, intensity: 100, opacity: 70, ..look(PaletteId::Custom, style) };
            looks.push(grey);
            // Y otro que el reflejo del cristal dejaba sin contraste aun estando opaco
            looks.push(Appearance { back: 0x282828, accent: 0x8E8E8E, intensity: 100, ..look(PaletteId::Custom, style) });
            for back in [0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0x808080] {
                for intensity in INTENSITIES {
                    for opacity in OPACITIES {
                        looks.push(Appearance { back, accent: back, intensity, opacity, ..look(PaletteId::Custom, style) });
                    }
                }
            }
        }
        for l in &looks {
            for t in [0.0, 1.0] {
                for floating in [true, false] {
                    let p = at(t, floating, l);
                    let fills = p.material.map_or(vec![(p.back, 1.0)], |m| {
                        let both = |c: Color| [(grained(c, -m.grain), m.alpha), (grained(c, m.grain), m.alpha)];
                        [both(m.top), both(mix(m.top, WHITE, m.shine)), both(m.bottom)].concat()
                    });
                    for (fill, a) in fills {
                        for behind in [BLACK, WHITE] {
                            let seen = mix(behind, fill, a);
                            assert!(contrast(p.text, seen) >= TEXT_CONTRAST, "{l:?} {t} texto");
                            assert!(contrast(p.muted, seen) >= MUTED_CONTRAST, "{l:?} {t} secundario");
                            // Las flechas de la red y las marcas van en el color de acento
                            if l.palette != PaletteId::Current || floating {
                                assert!(contrast(p.accent, seen) >= MUTED_CONTRAST, "{l:?} {t} marca");
                            }
                        }
                    }
                    // El de siempre en la barra acoplada es el de Windows, que no elegimos
                    if l.palette != PaletteId::Current {
                        assert!(contrast(p.accent, p.back) >= ACCENT_CONTRAST - 0.01, "{l:?} {t} acento");
                    }
                }
            }
        }
    }

    /// Se pinta de verdad y se mide cada punto de dentro, ya en ocho bits, sobre blanco y negro.
    #[test]
    fn what_is_really_painted_can_be_read() {
        let painter = Painter::new().unwrap();
        let (w, h) = (24, 40);
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        // Lo encontrado en las revisiones: el reflejo y el redondeo dejaban el acento justo debajo
        let grey = Appearance { back: 0x282828, accent: 0x8E8E8E, intensity: 100, ..look(PaletteId::Custom, Style::Glass) };
        let mut cases = vec![(grey, true, 0x0078D4), (look(PaletteId::Current, Style::Glass), false, 0x666666)];
        for style in [Style::Acrylic, Style::Glass] {
            for palette in PaletteId::ALL {
                cases.push((look(palette, style), true, 0x0078D4));
                cases.push((look(palette, style), false, 0x0078D4));
            }
        }
        for (l, floating, windows) in cases {
            for t in [0.0, 1.0] {
                let p = Palette::new(t, rgba(windows, 1.0), floating, &l, &System::default());
                let m = p.material.unwrap();
                unsafe { painter.begin(pixels.as_mut_ptr(), w, h, RECT { left: 0, top: 0, right: w, bottom: h }) };
                painter.clear(Color::default());
                painter.panel(&Rect { left: 0.0, top: 0.0, right: w as f32, bottom: h as f32 }, 0.0, &m.skin(1.0, false));
                painter.end();
                let marked = contrast(p.accent, p.back) >= MUTED_CONTRAST;
                for y in 1..h - 1 {
                    for x in 1..w - 1 {
                        let px = &pixels[((y * w + x) * 4) as usize..][..4];
                        for behind in [0u32, 255] {
                            let on = |c: u8| (c as u32 + (behind * (255 - px[3] as u32) + 127) / 255).min(255) as f32 / 255.0;
                            let seen = Color { r: on(px[2]), g: on(px[1]), b: on(px[0]), a: 1.0 };
                            let enough = |ink: Color, least: f32| contrast(composed(ink, 1.0, BLACK), seen) >= least;
                            assert!(enough(p.text, TEXT_CONTRAST), "{l:?} {t} texto en {x},{y}");
                            assert!(enough(p.muted, MUTED_CONTRAST), "{l:?} {t} secundario en {x},{y}");
                            assert!(!marked || enough(p.accent, MUTED_CONTRAST), "{l:?} {floating} {t} marca en {x},{y}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn glass_is_see_through_unless_windows_says_no() {
        for style in [Style::Acrylic, Style::Glass] {
            for t in [0.0, 1.0] {
                let l = look(PaletteId::Current, style);
                let on = at(t, true, &l).material.unwrap();
                assert!(on.alpha < 1.0, "{style:?} {t}");
                let off = Palette::new(t, WHITE, true, &l, &System { transparency: false, contrast: None });
                let off = off.material.unwrap();
                assert_eq!((off.alpha, off.grain), (1.0, 0.0));
            }
        }
    }

    #[test]
    fn high_contrast_uses_windows_colours() {
        let system = System { transparency: true, contrast: Some([0x000000, 0xFFFFFF, 0x000080, 0xFFFFFF]) };
        let p = Palette::new(1.0, WHITE, true, &look(PaletteId::Amber, Style::Glass), &system);
        assert_eq!((p.back, p.text, p.accent, p.material), (rgba(0, 1.0), WHITE, rgba(0x000080, 1.0), None));
        // Sobre el resaltado, el texto que dice Windows, no el fondo
        assert_eq!(p.on_accent, WHITE);
    }

    #[test]
    fn the_transition_stays_between_both_themes() {
        let l = look(PaletteId::Ocean, Style::Glass);
        let (a, b, mid) = (at(0.0, true, &l), at(1.0, true, &l), at(0.5, true, &l));
        assert_eq!(mid.back, mix(a.back, b.back, 0.5));
        assert!(mid.material.is_some());
    }

    #[test]
    fn odd_values_in_the_ini_do_no_harm() {
        assert_eq!((hex("#1a2B3c"), hex("1a2b3c"), hex("#12"), hex("#zzzzzz"), hex("#+12345")), (Some(0x1A2B3C), None, None, None, None));
        assert_eq!((snap("63", INTENSITIES, 70), snap("-9", OPACITIES, 100), snap("x", OPACITIES, 100)), (70, 70, 100));
        assert_eq!(snap("-9223372036854775808", OPACITIES, 100), 70);
        assert_eq!((PaletteId::named("???"), Style::named("")), (PaletteId::Current, Style::Classic));
        for p in PaletteId::ALL {
            assert_eq!(PaletteId::named(p.key()), p);
        }
    }
}
