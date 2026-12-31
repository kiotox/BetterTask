//! En qué orden, en qué grupos y con qué aspecto se enseña una carpeta.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use windows::core::HSTRING;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Shell::{SHGetFileInfoW, StrCmpLogicalW, SHFILEINFOW, SHGFI_TYPENAME, SHGFI_USEFILEATTRIBUTES};

use super::files::{Entry, What};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Huge,
    Large,
    Medium,
    Small,
    List,
    Details,
    Tiles,
    Content,
}

impl View {
    /// En el orden del menú de Windows, que es también el de Ctrl y la rueda.
    pub const ALL: [(View, &'static str, &'static str); 8] = [
        (View::Huge, "enormes", "Iconos muy grandes"),
        (View::Large, "grandes", "Iconos grandes"),
        (View::Medium, "medianos", "Iconos medianos"),
        (View::Small, "pequenos", "Iconos pequeños"),
        (View::List, "lista", "Lista"),
        (View::Details, "detalles", "Detalles"),
        (View::Tiles, "mosaicos", "Mosaicos"),
        (View::Content, "contenido", "Contenido"),
    ];

    /// El siguiente más grande o más pequeño.
    pub fn next(self, bigger: bool) -> Self {
        let i = Self::ALL.iter().position(|v| v.0 == self).unwrap_or(0);
        Self::ALL[if bigger { i.saturating_sub(1) } else { (i + 1).min(Self::ALL.len() - 1) }].0
    }

    /// Lado del icono, en puntos.
    pub fn icon(self) -> f32 {
        match self {
            View::Huge => 256.0,
            View::Large => 96.0,
            View::Medium | View::Tiles => 48.0,
            View::Content => 32.0,
            _ => 18.0,
        }
    }

    /// Con el nombre debajo del icono.
    pub fn stacked(self) -> bool {
        matches!(self, View::Huge | View::Large | View::Medium)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum By {
    /// Como llegan: los recientes por lo reciente y las búsquedas por lo cercano.
    None,
    Name,
    Date,
    Kind,
    Size,
}

impl By {
    pub const ALL: [(By, &'static str, &'static str); 5] = [
        (By::None, "nada", "(Ninguno)"),
        (By::Name, "nombre", "Nombre"),
        (By::Date, "fecha", "Fecha de modificación"),
        (By::Kind, "tipo", "Tipo"),
        (By::Size, "tamano", "Tamaño"),
    ];

    pub fn label(self) -> &'static str {
        Self::ALL.iter().find(|b| b.0 == self).map_or("", |b| b.2)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shape {
    pub view: View,
    pub by: By,
    pub down: bool,
    pub group: By,
}

impl Shape {
    pub fn text(&self) -> String {
        let view = View::ALL.iter().find(|v| v.0 == self.view).map_or("", |v| v.1);
        let by = |b: By| By::ALL.iter().find(|x| x.0 == b).map_or("", |x| x.1);
        format!("{view},{},{},{}", by(self.by), if self.down { "desc" } else { "asc" }, by(self.group))
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(',');
        let view = parts.next().and_then(|t| View::ALL.iter().find(|v| v.1 == t))?.0;
        let by = |t: Option<&str>| t.and_then(|t| By::ALL.iter().find(|b| b.1 == t)).map(|b| b.0);
        Some(Self { view, by: by(parts.next())?, down: parts.next()? == "desc", group: by(parts.next())? })
    }
}

/// Nombre que da Windows a ese tipo de archivo. Se pregunta una vez por extensión.
pub fn kind_name(e: &Entry) -> Arc<str> {
    static KNOWN: Mutex<Option<HashMap<String, Arc<str>>>> = Mutex::new(None);
    let key = match e.what {
        What::Dir => return "Carpeta de archivos".into(),
        What::Drive => return "Unidad".into(),
        What::Far => return "Red".into(),
        What::File => e.kind(),
    };
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let known = known.get_or_insert_default();
    if let Some(name) = known.get(&key) {
        return name.clone();
    }
    let mut info = SHFILEINFOW::default();
    let sample = HSTRING::from(if key.is_empty() { "x".to_string() } else { format!("x.{key}") });
    unsafe {
        SHGetFileInfoW(&sample, FILE_ATTRIBUTE_NORMAL, Some(&mut info), size_of::<SHFILEINFOW>() as u32, SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES);
    }
    let text = info.szTypeName;
    let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    let name: Arc<str> = if end == 0 { "Archivo".into() } else { String::from_utf16_lossy(&text[..end]).into() };
    known.insert(key, name.clone());
    name
}

/// Día de aquí, contado desde 1601, con su año y su mes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Day {
    pub n: i64,
    pub year: i32,
    pub month: i32,
}

pub fn day(when: u64) -> Option<Day> {
    let time = FILETIME { dwLowDateTime: when as u32, dwHighDateTime: (when >> 32) as u32 };
    let (mut utc, mut here, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default(), FILETIME::default());
    if when == 0 {
        return None;
    }
    unsafe {
        FileTimeToSystemTime(&time, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut here).ok()?;
        SystemTimeToFileTime(&here, &mut local).ok()?;
    }
    let ticks = (local.dwHighDateTime as i64) << 32 | local.dwLowDateTime as i64;
    Some(Day { n: ticks / 864_000_000_000, year: here.wYear as i32, month: here.wMonth as i32 })
}

/// De lo más viejo a lo más nuevo.
fn age(day: Option<Day>, today: Day) -> (i32, &'static str) {
    let Some(d) = day else { return (-1, "Sin especificar") };
    // El 1 de enero de 1601 fue lunes, y aquí la semana empieza en lunes
    let monday = today.n - today.n % 7;
    let months = (today.year - d.year) * 12 + today.month - d.month;
    if d.n > today.n {
        (8, "En el futuro")
    } else if d.n == today.n {
        (7, "Hoy")
    } else if d.n == today.n - 1 {
        (6, "Ayer")
    } else if d.n >= monday {
        (5, "Esta semana")
    } else if d.n >= monday - 7 {
        (4, "La semana pasada")
    } else if months == 0 {
        (3, "Este mes")
    } else if months == 1 {
        (2, "El mes pasado")
    } else if d.year == today.year {
        (1, "Este año")
    } else {
        (0, "Hace mucho tiempo")
    }
}

fn weight(bytes: u64) -> (i32, &'static str) {
    const KB: u64 = 1 << 10;
    match bytes {
        0 => (0, "Vacío (0 KB)"),
        n if n <= 16 * KB => (1, "Minúsculo (0 - 16 KB)"),
        n if n <= KB * KB => (2, "Pequeño (16 KB - 1 MB)"),
        n if n <= 128 * KB * KB => (3, "Mediano (1 - 128 MB)"),
        n if n <= KB * KB * KB => (4, "Grande (128 MB - 1 GB)"),
        n if n <= 4 * KB * KB * KB => (5, "Enorme (1 - 4 GB)"),
        _ => (6, "Gigantesco (> 4 GB)"),
    }
}

fn initial(name: &str) -> (i32, &'static str) {
    let c = name.chars().next().and_then(|c| c.to_lowercase().next()).unwrap_or(' ');
    let plain = match c {
        'á' | 'à' | 'ä' | 'â' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        c => c,
    };
    match plain {
        '0'..='9' => (1, "0 - 9"),
        'a'..='h' => (2, "A - H"),
        'i'..='p' => (3, "I - P"),
        'q'..='z' => (4, "Q - Z"),
        c if c.is_alphabetic() => (5, "Otros"),
        _ => (0, "Símbolos"),
    }
}

fn group_of(e: &Entry, group: By, today: Day) -> (i32, Arc<str>) {
    let (rank, name) = match group {
        By::None => (0, ""),
        By::Name => initial(&e.name),
        By::Date => age(day(e.when), today),
        By::Size if e.dir => (-1, "Sin especificar"),
        By::Size => weight(e.size),
        By::Kind => return (0, kind_name(e)),
    };
    (rank, name.into())
}

fn logical(a: &HSTRING, b: &HSTRING) -> Ordering {
    unsafe { StrCmpLogicalW(a, b) }.cmp(&0)
}

struct Key {
    rank: i32,
    group: HSTRING,
    /// Como en Windows, las carpetas van juntas: primero al subir y al final al bajar.
    file: bool,
    number: u64,
    kind: HSTRING,
    name: HSTRING,
}

/// Ordena y agrupa. Los números de los nombres cuentan por su valor.
pub fn arrange(rows: &mut Vec<Entry>, shape: &Shape, today: Day) {
    if shape.by == By::None && shape.group == By::None {
        return;
    }
    let mut all: Vec<(Key, Entry)> = std::mem::take(rows)
        .into_iter()
        .map(|e| {
            let (rank, group) = group_of(&e, shape.group, today);
            let key = Key {
                rank,
                group: if shape.group == By::Kind { HSTRING::from(&*group) } else { HSTRING::new() },
                file: !e.dir,
                number: match shape.by {
                    By::Date => e.when,
                    By::Size if !e.dir => e.size,
                    _ => 0,
                },
                kind: if shape.by == By::Kind { HSTRING::from(&*kind_name(&e)) } else { HSTRING::new() },
                name: if shape.by == By::None { HSTRING::new() } else { HSTRING::from(e.name.as_str()) },
            };
            (key, e)
        })
        .collect();
    // Agrupar por lo mismo que se ordena sigue su sentido; por fecha suelta, lo nuevo arriba
    let flip = if shape.group == shape.by { shape.down } else { shape.group == By::Date };
    let turn = |o: Ordering, back: bool| if back { o.reverse() } else { o };
    all.sort_by(|(a, _), (b, _)| {
        let bands = turn(a.rank.cmp(&b.rank).then_with(|| logical(&a.group, &b.group)), flip);
        bands.then_with(|| {
            if shape.by == By::None {
                return Ordering::Equal;
            }
            let o = a.file.cmp(&b.file).then(a.number.cmp(&b.number)).then_with(|| logical(&a.kind, &b.kind)).then_with(|| logical(&a.name, &b.name));
            turn(o, shape.down)
        })
    });
    rows.extend(all.into_iter().map(|r| r.1));
}

/// Grupos seguidos de lo ya ordenado: nombre, principio y final.
pub fn bands<'a>(rows: impl Iterator<Item = &'a Entry>, group: By, today: Day) -> Vec<(Arc<str>, usize, usize)> {
    let mut out: Vec<(Arc<str>, usize, usize)> = Vec::new();
    if group == By::None {
        return vec![("".into(), 0, rows.count())];
    }
    for (i, e) in rows.enumerate() {
        let name = group_of(e, group, today).1;
        match out.last_mut() {
            Some(last) if last.0 == name => last.2 = i + 1,
            _ => out.push((name, i, i + 1)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, dir: bool, size: u64, when: u64) -> Entry {
        Entry { name: name.into(), path: name.into(), dir, size, when, what: if dir { What::Dir } else { What::File } }
    }

    const TODAY: Day = Day { n: 155_625, year: 2027, month: 2 };

    fn names(mut rows: Vec<Entry>, by: By, down: bool, group: By) -> Vec<String> {
        arrange(&mut rows, &Shape { view: View::Details, by, down, group }, TODAY);
        rows.into_iter().map(|r| r.name).collect()
    }

    fn sample() -> Vec<Entry> {
        vec![entry("foto 10.jpg", false, 5, 30), entry("zeta", true, 0, 10), entry("foto 9.jpg", false, 50, 20), entry("Ábaco.txt", false, 500, 40)]
    }

    #[test]
    fn each_order_goes_both_ways() {
        assert_eq!(names(sample(), By::Name, false, By::None), ["zeta", "Ábaco.txt", "foto 9.jpg", "foto 10.jpg"]);
        assert_eq!(names(sample(), By::Name, true, By::None), ["foto 10.jpg", "foto 9.jpg", "Ábaco.txt", "zeta"]);
        assert_eq!(names(sample(), By::Size, true, By::None), ["Ábaco.txt", "foto 9.jpg", "foto 10.jpg", "zeta"]);
        assert_eq!(names(sample(), By::Date, false, By::None), ["zeta", "foto 9.jpg", "foto 10.jpg", "Ábaco.txt"]);
        assert_eq!(names(sample(), By::None, true, By::None)[0], "foto 10.jpg");
    }

    #[test]
    fn groups_are_contiguous_and_named() {
        let mut rows = sample();
        arrange(&mut rows, &Shape { view: View::Details, by: By::Name, down: false, group: By::Size }, TODAY);
        let bands = bands(rows.iter(), By::Size, TODAY);
        assert_eq!(bands.iter().map(|b| (&*b.0, b.1, b.2)).collect::<Vec<_>>(), [("Sin especificar", 0, 1), ("Minúsculo (0 - 16 KB)", 1, 4)]);
        assert_eq!((weight(0).0, weight(16 << 10).0, weight((16 << 10) + 1).0, weight(5 << 30).0), (0, 1, 2, 6));
        assert_eq!((initial("Ábaco").1, initial("Ñu").1, initial("7z").1, initial("_x").1), ("A - H", "I - P", "0 - 9", "Símbolos"));
    }

    #[test]
    fn dates_fall_in_their_band() {
        let monday = TODAY.n - TODAY.n % 7;
        let at = |n: i64, year, month| age(Some(Day { n, year, month }), TODAY).1;
        assert_eq!(at(TODAY.n, 2027, 2), "Hoy");
        assert_eq!(at(TODAY.n - 1, 2027, 2), "Ayer");
        assert_eq!(at(monday - 7, 2027, 2), "La semana pasada");
        assert_eq!(at(monday - 8, 2027, 1), "El mes pasado");
        assert_eq!(at(monday - 60, 2026, 12), "Hace mucho tiempo");
        assert_eq!(at(TODAY.n + 1, 2027, 2), "En el futuro");
        // El 1 de enero de 2024 fue lunes
        assert_eq!(day(133_485_840_000_000_000).unwrap().n % 7, 0);
    }

    #[test]
    fn a_shape_survives_a_round_trip() {
        for (view, _, _) in View::ALL {
            let s = Shape { view, by: By::Size, down: true, group: By::Kind };
            assert_eq!(Shape::parse(&s.text()), Some(s));
        }
        assert_eq!(Shape::parse("detalles,nombre"), None);
        assert_eq!((View::Huge.next(true), View::Large.next(true), View::Content.next(false)), (View::Huge, View::Huge, View::Content));
    }
}
