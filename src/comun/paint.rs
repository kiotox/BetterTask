//! Pintor propio: rectángulos, esquinas redondeadas, sombras, imágenes, líneas y texto
//! sobre un búfer de píxeles.
//!
//! Sustituye a Direct2D, que aun por software carga Direct3D y un emulador de tarjeta
//! gráfica con un hilo por núcleo. El texto lo sigue formando DirectWrite, que da la
//! opacidad de cada letra; aquí solo se mezcla con el color.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::rc::Rc;

use windows::core::{implement, IUnknown, Interface, Ref, Result, BOOL, HSTRING};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::DirectWrite::*;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// Superficie con degradado, borde y reflejo. Los colores, sin premultiplicar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Skin {
    pub top: Color,
    pub bottom: Color,
    pub rim_top: Color,
    pub rim_bottom: Color,
    /// Reflejo blanco en la parte de arriba, de 0 a 1.
    pub shine: f32,
    /// Grano fijo, de 0 a 1.
    pub grain: f32,
    /// Grosor del borde.
    pub edge: f32,
    /// Se compone sobre lo que haya debajo en vez de sustituirlo: para quien no tiene detrás
    /// una ventana transparente, como la muestra de la configuración.
    pub over: bool,
}

/// Imagen con alfa premultiplicado, BGRA.
#[derive(Clone)]
pub struct Bitmap(Rc<Pixels>);

struct Pixels {
    data: Box<[u8]>,
    w: usize,
    h: usize,
}

impl Bitmap {
    pub fn new(data: Vec<u8>, w: usize, h: usize) -> Option<Self> {
        (w > 0 && h > 0 && data.len() == w * h * 4)
            .then(|| Self(Rc::new(Pixels { data: data.into_boxed_slice(), w, h })))
    }

    pub fn size(&self) -> (f32, f32) {
        (self.0.w as f32, self.0.h as f32)
    }

    pub fn data(&self) -> &[u8] {
        &self.0.data
    }
}

pub struct Brush(Cell<Color>);

impl Brush {
    pub fn new(color: Color) -> Self {
        Self(Cell::new(color))
    }

    pub fn set(&self, color: Color) {
        self.0.set(color);
    }
}

/// Textos ya formados que se guardan: todos los que caben en dos barras y una tarjeta. El menú
/// de inicio pide más mientras está abierto.
const KEPT: usize = 64;

#[derive(PartialEq)]
struct Key {
    // Lo barato de comparar, primero
    format: usize,
    /// Ancho, alto y parte decimal de la posición.
    at: [u32; 4],
    text: HSTRING,
}

/// Opacidad de un texto dentro de su zona.
struct Mask {
    data: Vec<u8>,
    w: i32,
    h: i32,
}

struct Text {
    factory: IDWriteFactory2,
    renderer: IDWriteTextRenderer,
    /// Los más usados al final.
    cache: RefCell<Vec<(Key, Rc<Mask>)>>,
    kept: Cell<usize>,
    contrast: f32,
    gamma: [f32; 4],
}

pub struct Painter {
    /// Búfer en uso: primer píxel, ancho y alto.
    target: Cell<(*mut u8, i32, i32)>,
    clip: Cell<RECT>,
    text: Text,
}

impl Painter {
    pub fn new() -> Result<Self> {
        unsafe {
            let factory: IDWriteFactory2 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let params = factory.CreateRenderingParams()?;
            let contrast = params.cast::<IDWriteRenderingParams1>().map_or(1.0, |p| p.GetGrayscaleEnhancedContrast());
            let gamma = gamma_ratios(params.GetGamma());
            let renderer = Glyphs { factory: factory.clone(), params }.into();
            let text = Text { factory, renderer, cache: RefCell::default(), kept: Cell::new(KEPT), contrast, gamma };
            Ok(Self { target: Cell::new((std::ptr::null_mut(), 0, 0)), clip: Cell::default(), text })
        }
    }

    pub fn dwrite(&self) -> &IDWriteFactory2 {
        &self.text.factory
    }

    /// Las fuentes han cambiado: lo guardado ya no vale.
    pub fn forget_text(&self) {
        self.text.cache.borrow_mut().clear();
    }

    /// Cuántos textos guardar, si son más de los normales. Al volver a los normales se olvidan todos.
    pub fn keep_text(&self, count: usize) {
        self.text.kept.set(count.max(KEPT));
        if count <= KEPT {
            self.text.cache.take();
        }
    }

    /// Ancho de una línea de texto, con los espacios del final.
    pub fn width(&self, text: &HSTRING, format: &IDWriteTextFormat) -> f32 {
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let layout = self.text.factory.CreateTextLayout(text, format, 10_000.0, 100.0);
            layout.and_then(|l| l.GetMetrics(&mut m)).map_or(0.0, |_| m.widthIncludingTrailingWhitespace)
        }
    }

    /// Pinta sin salirse de esa zona.
    pub fn within(&self, r: &Rect, paint: impl FnOnce()) {
        let before = self.clip.replace(self.bounds(r));
        paint();
        self.clip.set(before);
    }

    /// # Safety
    /// `bits` debe tener `w * h` píxeles de 4 bytes y seguir vivo mientras se pinta.
    pub unsafe fn begin(&self, bits: *mut u8, w: i32, h: i32, clip: RECT) {
        self.target.set((bits, w, h));
        self.clip.set(RECT {
            left: clip.left.clamp(0, w),
            top: clip.top.clamp(0, h),
            right: clip.right.clamp(0, w),
            bottom: clip.bottom.clamp(0, h),
        });
    }

    pub fn end(&self) {
        self.target.set((std::ptr::null_mut(), 0, 0));
        self.clip.set(RECT::default());
    }

    /// Píxeles de la fila `y` entre `x0` y `x1`, que ya deben estar dentro del recorte.
    #[allow(clippy::mut_from_ref)]
    fn row(&self, y: i32, x0: i32, x1: i32) -> &mut [u8] {
        let (bits, w, _) = self.target.get();
        if x1 <= x0 {
            return &mut [];
        }
        // El recorte nunca sale del búfer y cada fila se suelta antes de pedir otra
        unsafe { std::slice::from_raw_parts_mut(bits.add((y * w + x0) as usize * 4), (x1 - x0) as usize * 4) }
    }

    /// Zona de píxeles que toca `r`, dentro del recorte.
    fn bounds(&self, r: &Rect) -> RECT {
        let c = self.clip.get();
        RECT {
            left: (r.left.floor() as i32).clamp(c.left, c.right),
            top: (r.top.floor() as i32).clamp(c.top, c.bottom),
            right: (r.right.ceil() as i32).clamp(c.left, c.right),
            bottom: (r.bottom.ceil() as i32).clamp(c.top, c.bottom),
        }
    }

    /// Si algo de `r` se va a ver: lo demás no hace falta ni prepararlo.
    pub fn touches(&self, r: &Rect) -> bool {
        let b = self.bounds(r);
        b.right > b.left && b.bottom > b.top
    }

    pub fn clear(&self, color: Color) {
        let c = self.clip.get();
        let px = premultiply(color, 1.0);
        for y in c.top..c.bottom {
            self.row(y, c.left, c.right).chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&px));
        }
    }

    pub fn fill(&self, r: &Rect, brush: &Brush) {
        self.pill(r, 0.0, brush);
    }

    /// Rectángulo con las esquinas redondeadas.
    pub fn pill(&self, r: &Rect, radius: f32, brush: &Brush) {
        let color = brush.0.get();
        if color.a <= 0.0 || r.right <= r.left || r.bottom <= r.top {
            return;
        }
        let radius = radius.min((r.right - r.left) / 2.0).min((r.bottom - r.top) / 2.0).max(0.0);
        let area = self.bounds(r);
        for y in area.top..area.bottom {
            let part = overlap(y, r.top, r.bottom);
            let cy = y as f32 + 0.5;
            let dy = (r.top + radius - cy).max(cy - (r.bottom - radius));
            let row = self.row(y, area.left, area.right);
            // Fuera de las esquinas y de los bordes laterales toda la fila es igual
            let edge = if dy > 0.0 { radius } else { 0.0 };
            let from = ((r.left + edge).ceil() as i32).clamp(area.left, area.right);
            let to = ((r.right - edge).floor() as i32).clamp(from, area.right);
            let mut single = |x: i32| {
                let cx = x as f32 + 0.5;
                let dx = (r.left + radius - cx).max(cx - (r.right - radius));
                let cover = if dx > 0.0 && dy > 0.0 {
                    (radius - dx.hypot(dy) + 0.5).clamp(0.0, 1.0)
                } else {
                    part * overlap(x, r.left, r.right)
                };
                if cover > 0.0 {
                    let i = (x - area.left) as usize * 4;
                    over(&mut row[i..i + 4], premultiply(color, cover));
                }
            };
            (area.left..from).chain(to..area.right).for_each(&mut single);
            let px = premultiply(color, part);
            let middle = &mut row[(from - area.left) as usize * 4..(to - area.left) as usize * 4];
            if px[3] == 255 {
                middle.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&px));
            } else if px[3] > 0 {
                middle.chunks_exact_mut(4).for_each(|p| over(p, px));
            }
        }
    }

    /// Rectángulo redondeado con esa superficie. Salvo con `over`, sustituye lo que hubiera
    /// debajo, también la transparencia: una superficie translúcida no lleva detrás ni la sombra
    /// ni el borde.
    pub fn panel(&self, r: &Rect, radius: f32, skin: &Skin) {
        if r.right <= r.left || r.bottom <= r.top {
            return;
        }
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let radius = radius.min(w / 2.0).min(h / 2.0).max(0.0);
        let area = self.bounds(r);
        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let blend = |a: Color, b: Color, t: f32| Color {
            r: mix(a.r, b.r, t),
            g: mix(a.g, b.g, t),
            b: mix(a.b, b.b, t),
            a: mix(a.a, b.a, t),
        };
        for y in area.top..area.bottom {
            let cy = y as f32 + 0.5;
            let down = ((cy - r.top) / h).clamp(0.0, 1.0);
            let mut fill = blend(skin.top, skin.bottom, down);
            // El reflejo se apaga antes de la mitad
            let glow = skin.shine * (1.0 - down / 0.45).max(0.0).powi(2);
            fill = Color { r: mix(fill.r, 1.0, glow), g: mix(fill.g, 1.0, glow), b: mix(fill.b, 1.0, glow), a: fill.a };
            let rim = blend(skin.rim_top, skin.rim_bottom, down);
            // El borde va encima del relleno
            let a = rim.a + fill.a * (1.0 - rim.a);
            let on = |over: f32, under: f32| if a > 0.0 { (over * rim.a + under * fill.a * (1.0 - rim.a)) / a } else { 0.0 };
            let line = Color { r: on(rim.r, fill.r), g: on(rim.g, fill.g), b: on(rim.b, fill.b), a };
            let row = self.row(y, area.left, area.right);
            for (x, p) in (area.left..area.right).zip(row.chunks_exact_mut(4)) {
                let cx = x as f32 + 0.5;
                let dx = (r.left - cx).max(cx - r.right) + radius;
                let dy = (r.top - cy).max(cy - r.bottom) + radius;
                let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
                // En los lados rectos, la parte del píxel; en las esquinas, la distancia
                let cover = if dx > 0.0 && dy > 0.0 {
                    (0.5 - d).clamp(0.0, 1.0)
                } else {
                    overlap(x, r.left, r.right) * overlap(y, r.top, r.bottom)
                };
                if cover <= 0.0 {
                    continue;
                }
                let inner = (-d - skin.edge + 0.5).clamp(0.0, 1.0);
                let mut c = blend(line, fill, inner);
                if skin.grain > 0.0 {
                    // Depende solo del sitio: al repintar una parte no cambia
                    let n = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
                    let n = n.wrapping_mul(n >> 15 | 1);
                    let g = ((n >> 24) as f32 / 255.0 - 0.5) * 2.0 * skin.grain;
                    c = Color { r: c.r + g, g: c.g + g, b: c.b + g, a: c.a };
                }
                let src = premultiply(c, cover);
                let under = if skin.over { src[3] as f32 / 255.0 } else { cover };
                let keep = (255.0 * (1.0 - under)).round() as u32;
                for (to, from) in p.iter_mut().zip(src) {
                    *to = (from as u32 + (*to as u32 * keep + 127) / 255).min(255) as u8;
                }
            }
        }
    }

    /// Sombra que se apaga hacia fuera. Por dentro solo se pintan `inside` píxeles, que
    /// es lo que asoma: el resto queda tapado por la barra.
    pub fn shadow(&self, r: &Rect, radius: f32, inside: f32, reach: f32, strength: f32) {
        if strength <= 0.0 {
            return;
        }
        let area = self.bounds(&Rect {
            left: r.left - reach,
            top: r.top - reach,
            right: r.right + reach,
            bottom: r.bottom + reach,
        });
        let paint = |p: &mut [u8], d: f32| {
            if d >= -inside && d < reach {
                let left = 1.0 - d.max(0.0) / reach;
                over(p, [0, 0, 0, (strength * left * left * left * 255.0).round() as u8]);
            }
        };
        for y in area.top..area.bottom {
            let cy = y as f32 + 0.5;
            let dy = (r.top - cy).max(cy - r.bottom) + radius;
            let from = ((r.left + radius.max(inside)).ceil() as i32).clamp(area.left, area.right);
            let to = ((r.right - radius.max(inside)).floor() as i32).clamp(from, area.right);
            let row = self.row(y, area.left, area.right);
            for x in (area.left..from).chain(to..area.right) {
                let cx = x as f32 + 0.5;
                let dx = (r.left - cx).max(cx - r.right) + radius;
                let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
                paint(&mut row[(x - area.left) as usize * 4..][..4], d);
            }
            let d = dy - radius;
            if d >= -inside {
                row[(from - area.left) as usize * 4..(to - area.left) as usize * 4]
                    .chunks_exact_mut(4)
                    .for_each(|p| paint(p, d));
            }
        }
    }

    /// Imagen ajustada a `r`, mezclando los cuatro píxeles más cercanos.
    pub fn image(&self, image: &Bitmap, r: &Rect, opacity: f32) {
        let source = &*image.0;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if opacity <= 0.0 || w <= 0.0 || h <= 0.0 {
            return;
        }
        if !self.touches(r) {
            return;
        }
        let area = self.bounds(r);
        // A su tamaño y en su sitio no hay nada que mezclar
        if w == source.w as f32 && h == source.h as f32 && r.left.fract() == 0.0 && r.top.fract() == 0.0 {
            let part = (opacity.min(1.0) * 256.0) as u32;
            for y in area.top..area.bottom {
                let from = ((y - r.top as i32) as usize * source.w + (area.left - r.left as i32) as usize) * 4;
                for (p, px) in self.row(y, area.left, area.right).chunks_exact_mut(4).zip(source.data[from..].chunks_exact(4)) {
                    if px[3] == 255 && part == 256 {
                        p.copy_from_slice(px);
                    } else if px[3] > 0 {
                        over(p, std::array::from_fn(|c| (px[c] as u32 * part >> 8) as u8));
                    }
                }
            }
            return;
        }
        let (kx, ky) = (source.w as f32 / w, source.h as f32 / h);
        // Los dos píxeles vecinos y lo que pesa el segundo
        let near = |v: f32, len: usize| {
            let v = (v - 0.5).clamp(0.0, (len - 1) as f32);
            let i = v as usize;
            (i, (i + 1).min(len - 1), v - i as f32)
        };
        for y in area.top..area.bottom {
            let part = overlap(y, r.top, r.bottom) * opacity;
            let (y0, y1, fy) = near((y as f32 + 0.5 - r.top) * ky, source.h);
            let row = self.row(y, area.left, area.right);
            for (x, p) in (area.left..area.right).zip(row.chunks_exact_mut(4)) {
                let cover = part * overlap(x, r.left, r.right);
                let (x0, x1, fx) = near((x as f32 + 0.5 - r.left) * kx, source.w);
                let at = |x: usize, y: usize, c: usize| source.data[(y * source.w + x) * 4 + c] as f32;
                let px = std::array::from_fn(|c| {
                    let top = at(x0, y0, c) * (1.0 - fx) + at(x1, y0, c) * fx;
                    let low = at(x0, y1, c) * (1.0 - fx) + at(x1, y1, c) * fx;
                    ((top * (1.0 - fy) + low * fy) * cover).round() as u8
                });
                if px[3] > 0 {
                    over(p, px);
                }
            }
        }
    }

    /// Línea quebrada de izquierda a derecha.
    pub fn line(&self, points: &[(f32, f32)], thick: f32, brush: &Brush) {
        let (Some(first), Some(last)) = (points.first(), points.last()) else { return };
        let r = thick / 2.0;
        let high = points.iter().map(|p| p.1).fold(f32::MAX, f32::min);
        let low = points.iter().map(|p| p.1).fold(f32::MIN, f32::max);
        let area = self.bounds(&Rect {
            left: first.0 - r - 1.0,
            top: high - r - 1.0,
            right: last.0 + r + 1.0,
            bottom: low + r + 1.0,
        });
        for x in area.left..area.right {
            let cx = x as f32 + 0.5;
            // Solo los tramos que pasan cerca de esta columna
            let start = points.partition_point(|p| p.0 < cx - r - 1.0).saturating_sub(1);
            let end = (points.partition_point(|p| p.0 <= cx + r + 1.0) + 1).min(points.len());
            for y in area.top..area.bottom {
                let cy = y as f32 + 0.5;
                let d = points[start..end].windows(2).map(|s| distance((cx, cy), s[0], s[1])).fold(f32::MAX, f32::min);
                let cover = (r - d + 0.5).clamp(0.0, 1.0);
                if cover > 0.0 {
                    over(self.row(y, x, x + 1), premultiply(brush.0.get(), cover));
                }
            }
        }
    }

    pub fn write(&self, text: &HSTRING, format: &IDWriteTextFormat, area: &Rect, brush: &Brush) -> Result<()> {
        let color = brush.0.get();
        let (x, y) = (area.left.floor(), area.top.floor());
        let size = [area.right - area.left, area.bottom - area.top, area.left - x, area.top - y];
        if text.is_empty() || color.a <= 0.0 || size[0] <= 0.0 || size[1] <= 0.0 || !self.touches(area) {
            return Ok(());
        }
        let mask = self.text.mask(text, format, size)?;
        let (x, y) = (x as i32, y as i32);
        let c = self.clip.get();
        let (x0, x1) = (x.max(c.left), (x + mask.w).min(c.right));

        // Contraste y gamma como los de DirectWrite: el texto claro no engorda y el oscuro no adelgaza
        let light = (3.0 - 4.0 * (0.30 * color.r + 0.59 * color.g + 0.11 * color.b)).clamp(0.0, 1.0);
        let k = self.text.contrast * light;
        let tone = 0.25 * color.r + 0.5 * color.g + 0.25 * color.b;
        let g = self.text.gamma;
        for py in y.max(c.top)..(y + mask.h).min(c.bottom) {
            if x1 <= x0 {
                break;
            }
            let from = ((py - y) * mask.w + x0 - x) as usize;
            let row = self.row(py, x0, x1);
            for (p, m) in row.chunks_exact_mut(4).zip(&mask.data[from..]) {
                if *m == 0 {
                    continue;
                }
                let a = *m as f32 / 255.0;
                let a = a * (k + 1.0) / (a * k + 1.0);
                let a = a + a * (1.0 - a) * ((g[0] * tone + g[1]) * a + (g[2] * tone + g[3]));
                over(p, premultiply(color, a.clamp(0.0, 1.0)));
            }
        }
        Ok(())
    }
}

impl Text {
    fn mask(&self, text: &HSTRING, format: &IDWriteTextFormat, size: [f32; 4]) -> Result<Rc<Mask>> {
        let key = Key { text: text.clone(), format: format.as_raw() as usize, at: size.map(f32::to_bits) };
        let mut cache = self.cache.borrow_mut();
        if let Some(i) = cache.iter().rposition(|(k, _)| *k == key) {
            let hit = cache.remove(i);
            let mask = hit.1.clone();
            cache.push(hit);
            return Ok(mask);
        }
        let [w, h, x, y] = size;
        let (pw, ph) = ((w + x).ceil() as i32, (h + y).ceil() as i32);
        let mask = RefCell::new(Mask { data: vec![0; (pw * ph) as usize], w: pw, h: ph });
        unsafe {
            let layout = self.factory.CreateTextLayout(text, format, w, h)?;
            layout.Draw(Some(&mask as *const _ as *const c_void), &self.renderer, x, y)?;
        }
        let mask = Rc::new(mask.into_inner());
        if cache.len() >= self.kept.get() {
            cache.remove(0);
        }
        cache.push((key, mask.clone()));
        Ok(mask)
    }
}

/// Recibe las letras ya colocadas y las apunta en la `Mask` que llega como contexto.
#[implement(IDWriteTextRenderer)]
struct Glyphs {
    factory: IDWriteFactory2,
    params: IDWriteRenderingParams,
}

impl Glyphs {
    unsafe fn add(&self, mask: &mut Mask, x: f32, y: f32, how: DWRITE_MEASURING_MODE, run: &DWRITE_GLYPH_RUN) -> Result<()> {
        let mut mode = DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC;
        let mut grid = DWRITE_GRID_FIT_MODE_DEFAULT;
        if let Some(face) = run.fontFace.as_ref().and_then(|f| f.cast::<IDWriteFontFace2>().ok()) {
            let _ = face.GetRecommendedRenderingMode(
                run.fontEmSize, 96.0, 96.0, None, run.isSideways.as_bool(), DWRITE_OUTLINE_THRESHOLD_ANTIALIASED, how,
                &self.params, &mut mode, &mut grid,
            );
        }
        if mode == DWRITE_RENDERING_MODE_OUTLINE || mode == DWRITE_RENDERING_MODE_DEFAULT {
            mode = DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC;
        }
        let glyphs = self.factory.CreateGlyphRunAnalysis(
            run, None, mode, how, grid, DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE, x, y,
        )?;
        let b = glyphs.GetAlphaTextureBounds(DWRITE_TEXTURE_ALIASED_1x1)?;
        // Nada fuera de la zona del texto, y así tampoco tamaños absurdos
        let b = RECT { left: b.left.max(0), top: b.top.max(0), right: b.right.min(mask.w), bottom: b.bottom.min(mask.h) };
        if b.right <= b.left || b.bottom <= b.top {
            return Ok(());
        }
        let w = (b.right - b.left) as usize;
        let mut alpha = vec![0u8; w * (b.bottom - b.top) as usize];
        glyphs.CreateAlphaTexture(DWRITE_TEXTURE_ALIASED_1x1, &b, &mut alpha)?;
        for (y, line) in (b.top..).zip(alpha.chunks_exact(w)) {
            let at = (y * mask.w + b.left) as usize;
            for (to, from) in mask.data[at..at + w].iter_mut().zip(line) {
                *to = to.saturating_add(*from);
            }
        }
        Ok(())
    }
}

impl IDWritePixelSnapping_Impl for Glyphs_Impl {
    fn IsPixelSnappingDisabled(&self, _: *const c_void) -> Result<BOOL> {
        Ok(false.into())
    }

    fn GetCurrentTransform(&self, _: *const c_void, transform: *mut DWRITE_MATRIX) -> Result<()> {
        unsafe { *transform = DWRITE_MATRIX { m11: 1.0, m22: 1.0, ..Default::default() } };
        Ok(())
    }

    fn GetPixelsPerDip(&self, _: *const c_void) -> Result<f32> {
        Ok(1.0)
    }
}

impl IDWriteTextRenderer_Impl for Glyphs_Impl {
    fn DrawGlyphRun(
        &self, mask: *const c_void, x: f32, y: f32, how: DWRITE_MEASURING_MODE, run: *const DWRITE_GLYPH_RUN,
        _: *const DWRITE_GLYPH_RUN_DESCRIPTION, _: Ref<IUnknown>,
    ) -> Result<()> {
        // El contexto es siempre el RefCell que pasa `Text::mask`
        unsafe {
            let mask = &*(mask as *const RefCell<Mask>);
            self.add(&mut mask.borrow_mut(), x, y, how, &*run)
        }
    }

    fn DrawUnderline(
        &self, _: *const c_void, _: f32, _: f32, _: *const DWRITE_UNDERLINE, _: Ref<IUnknown>,
    ) -> Result<()> {
        Ok(())
    }

    fn DrawStrikethrough(
        &self, _: *const c_void, _: f32, _: f32, _: *const DWRITE_STRIKETHROUGH, _: Ref<IUnknown>,
    ) -> Result<()> {
        Ok(())
    }

    /// Los puntos suspensivos de un texto recortado.
    fn DrawInlineObject(
        &self, mask: *const c_void, x: f32, y: f32, object: Ref<IDWriteInlineObject>, sideways: BOOL, rtl: BOOL,
        effect: Ref<IUnknown>,
    ) -> Result<()> {
        use windows::core::ComObjectInterface;
        let renderer: windows::core::InterfaceRef<IDWriteTextRenderer> = self.as_interface_ref();
        unsafe { object.ok()?.Draw(Some(mask), &*renderer, x, y, sideways.as_bool(), rtl.as_bool(), effect.as_ref()) }
    }
}

/// Parte del píxel `i` que cae entre `a` y `b`.
fn overlap(i: i32, a: f32, b: f32) -> f32 {
    ((i + 1) as f32).min(b).max(i as f32) - (i as f32).max(a).min((i + 1) as f32).min(b.max(i as f32))
}

fn premultiply(c: Color, cover: f32) -> [u8; 4] {
    let a = (c.a * cover).clamp(0.0, 1.0) * 255.0;
    [c.b, c.g, c.r, 1.0].map(|v| (v.clamp(0.0, 1.0) * a + 0.5) as u8)
}

/// Pone un color premultiplicado encima de un píxel.
fn over(p: &mut [u8], src: [u8; 4]) {
    let keep = 255 - src[3] as u32;
    for (to, from) in p.iter_mut().zip(src) {
        let v = *to as u32 * keep + 127;
        *to = (from as u32 + v / 255).min(255) as u8;
    }
}

fn distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx * dx + dy * dy;
    let t = if len > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len).clamp(0.0, 1.0) } else { 0.0 };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

/// Coeficientes con los que DirectWrite corrige la opacidad de las letras según la
/// gamma, de 1,0 a 1,8. Son los valores que Microsoft publica en Windows Terminal (MIT).
fn gamma_ratios(gamma: f32) -> [f32; 4] {
    const TABLE: [[f32; 4]; 9] = [
        [0.0, 0.0, 0.0, 0.0],
        [0.0166, -0.0807, 0.2227, -0.0751],
        [0.0350, -0.1760, 0.4325, -0.1370],
        [0.0543, -0.2821, 0.6302, -0.1876],
        [0.0739, -0.3963, 0.8167, -0.2287],
        [0.0933, -0.5161, 0.9926, -0.2616],
        [0.1121, -0.6395, 1.1588, -0.2877],
        [0.1300, -0.7649, 1.3159, -0.3080],
        [0.1469, -0.8911, 1.4644, -0.3234],
    ];
    TABLE[((gamma * 10.0).round() as i32 - 10).clamp(0, 8) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(w: i32, h: i32, draw: impl Fn(&Painter)) -> Vec<u8> {
        let mut px = vec![0u8; (w * h * 4) as usize];
        let painter = Painter::new().unwrap();
        unsafe { painter.begin(px.as_mut_ptr(), w, h, RECT { left: 0, top: 0, right: w, bottom: h }) };
        draw(&painter);
        painter.end();
        px
    }

    const WHITE: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };

    fn alpha(px: &[u8], w: i32, x: i32, y: i32) -> u8 {
        px[((y * w + x) * 4 + 3) as usize]
    }

    #[test]
    fn an_image_beside_the_clip_paints_nothing() {
        let (p, image) = (Painter::new().unwrap(), Bitmap::new(vec![255; 4 * 4 * 4], 4, 4).unwrap());
        let mut px = vec![0u8; 40 * 10 * 4];
        for clip in [(20, 0, 30, 10), (0, 6, 40, 10), (3, 0, 5, 10)] {
            unsafe { p.begin(px.as_mut_ptr(), 40, 10, RECT { left: clip.0, top: clip.1, right: clip.2, bottom: clip.3 }) };
            p.image(&image, &Rect { left: 1.0, top: 1.0, right: 5.0, bottom: 5.0 }, 1.0);
            p.end();
        }
        let painted = px.chunks_exact(4).filter(|c| c[3] > 0).count();
        assert_eq!(painted, 8);
    }

    #[test]
    fn overlap_is_the_covered_part_of_a_pixel() {
        for (i, a, b, want) in [(0, 0.0, 5.0, 1.0), (0, 0.25, 5.0, 0.75), (4, 0.0, 4.5, 0.5), (2, 2.2, 2.6, 0.4), (7, 0.0, 5.0, 0.0), (0, 3.0, 5.0, 0.0)] {
            assert!((overlap(i, a, b) - want).abs() < 1e-5, "{i} {a} {b}: {}", overlap(i, a, b));
        }
    }

    #[test]
    fn rectangles_are_exact_and_pills_lose_their_corners() {
        let r = Rect { left: 2.0, top: 2.0, right: 18.0, bottom: 12.0 };
        let px = canvas(20, 14, |p| p.fill(&r, &Brush::new(WHITE)));
        assert_eq!(px.chunks(4).filter(|p| p[3] == 255).count(), 160);
        assert!(px.chunks(4).all(|p| p[3] == 0 || p[3] == 255));
        let px = canvas(20, 14, |p| p.pill(&r, 5.0, &Brush::new(WHITE)));
        assert_eq!((alpha(&px, 20, 2, 2), alpha(&px, 20, 10, 2), alpha(&px, 20, 10, 7)), (0, 255, 255));
        let area: f32 = px.chunks(4).map(|p| p[3] as f32 / 255.0).sum();
        assert!((area - (160.0 - 25.0 * (4.0 - std::f32::consts::PI))).abs() < 1.0, "{area}");
    }

    #[test]
    fn a_panel_replaces_what_is_under_it_and_stays_premultiplied() {
        let black = Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
        let half = Color { r: 1.0, g: 1.0, b: 1.0, a: 0.5 };
        let skin = Skin { top: half, bottom: half, rim_top: Color::default(), rim_bottom: Color::default(), shine: 0.0, grain: 0.05, edge: 1.0, over: false };
        let r = Rect { left: 2.0, top: 2.0, right: 22.0, bottom: 14.0 };
        let px = canvas(24, 16, |p| {
            p.clear(black);
            p.panel(&r, 5.0, &skin);
        });
        // Dentro queda translúcido aunque debajo hubiera negro opaco
        assert_eq!(alpha(&px, 24, 12, 8), 128);
        // Fuera y en las esquinas recortadas sigue lo de antes
        assert_eq!((alpha(&px, 24, 0, 0), alpha(&px, 24, 2, 2)), (255, 255));
        assert!(px.chunks_exact(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]));
        // Compuesto encima, lo de debajo sigue contando
        let on_top = canvas(24, 16, |p| {
            p.clear(black);
            p.panel(&r, 5.0, &Skin { over: true, ..skin });
        });
        assert_eq!(alpha(&on_top, 24, 12, 8), 255);
        assert!(on_top[(8 * 24 + 12) * 4] > 100);
        // Repintar solo una parte da lo mismo: el grano no se mueve
        let part = canvas(24, 16, |p| {
            p.clear(black);
            p.panel(&r, 5.0, &skin);
            p.within(&Rect { left: 8.0, top: 0.0, right: 16.0, bottom: 16.0 }, || p.panel(&r, 5.0, &skin));
        });
        assert_eq!(px, part);
    }

    #[test]
    fn nothing_is_painted_outside_the_clip() {
        let px = canvas(30, 20, |p| {
            p.clip.set(RECT { left: 5, top: 5, right: 9, bottom: 9 });
            let all = Rect { left: -50.0, top: -50.0, right: 90.0, bottom: 90.0 };
            let brush = Brush::new(WHITE);
            p.pill(&all, 9.0, &brush);
            p.shadow(&all, 9.0, 3.0, 11.0, 0.5);
            p.line(&[(-9.0, 0.0), (40.0, 30.0)], 3.0, &brush);
            p.image(&Bitmap::new(vec![255; 16], 2, 2).unwrap(), &all, 1.0);
        });
        assert_eq!(px.chunks(4).filter(|p| p[3] > 0).count(), 16);
    }

    #[test]
    fn an_image_at_its_size_is_copied_as_is() {
        let data: Vec<u8> = (0..36).map(|i| if i % 4 == 3 { 255 } else { i * 5 }).collect();
        let image = Bitmap::new(data.clone(), 3, 3).unwrap();
        let px = canvas(3, 3, |p| p.image(&image, &Rect { left: 0.0, top: 0.0, right: 3.0, bottom: 3.0 }, 1.0));
        assert_eq!(px, data);
        assert!(Bitmap::new(vec![0; 5], 3, 3).is_none());
    }
}