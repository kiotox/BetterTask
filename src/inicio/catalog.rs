//! Lo que enseña el menú de inicio: aplicaciones instaladas, ancladas y archivos recientes.
//!
//! Preguntar al shell por todas las aplicaciones y sus iconos cuesta medio segundo y varios
//! MB. Lo hace el ayudante, que lo deja en un archivo junto al .exe; el menú se abre leyendo
//! ese archivo y solo lo vuelve a leer si el ayudante dice que algo ha cambiado.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::Shell::PropertiesSystem::PSGetPropertyKeyFromName;

use crate::barra::gfx::shell_pixels;
use crate::sistema::helper;
use crate::comun::util::{beside_exe, reg_dword, take_pwstr};
use crate::barra::winlist;

const FILE: &str = "BetterTask.aplicaciones";
const PINS: &str = "BetterTask.inicio";
const MAGIC: &[u8; 4] = b"BTA1";
/// Cada cuánto se vuelven a leer todos los iconos, por si alguna aplicación ha cambiado el suyo.
const FRESH: Duration = Duration::from_secs(7 * 86_400);
const MAX_APPS: usize = 2_000;
pub const MAX_PINS: usize = 16;
pub const MAX_RECENTS: usize = 12;

/// A dónde apunta el acceso directo de una aplicación de escritorio (System.Link.TargetParsingPath).
const TARGET: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows::core::GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25),
    pid: 2,
};

/// Píxeles de un icono cuadrado, grande y pequeño.
pub type Icons = Option<(Vec<u8>, Vec<u8>)>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub name: String,
    /// Identidad con la que la abre el shell.
    pub id: String,
    /// Su programa; vacío en las de la Tienda.
    pub target: String,
    pub icons: Icons,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recent {
    pub name: String,
    pub path: String,
    pub when: String,
    pub icon: Option<Vec<u8>>,
}

// ------------------------------------------------------------------- formato

fn put(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend((bytes.len() as u32).to_le_bytes());
    out.extend(bytes);
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn number(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn block(&mut self) -> Option<&'a [u8]> {
        let n = self.number()? as usize;
        self.take(n)
    }

    fn text(&mut self) -> Option<String> {
        String::from_utf8(self.block()?.to_vec()).ok()
    }

    /// Un icono de ese lado, o nada si viene vacío.
    fn icon(&mut self, side: i32) -> Option<Option<Vec<u8>>> {
        match self.block()? {
            [] => Some(None),
            b if b.len() == (side * side * 4) as usize => Some(Some(b.to_vec())),
            _ => None,
        }
    }
}

fn write(list: &[Entry], sizes: (i32, i32)) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    for n in [sizes.0 as u32, sizes.1 as u32, list.len() as u32] {
        out.extend(n.to_le_bytes());
    }
    for e in list {
        for text in [&e.name, &e.id, &e.target] {
            put(&mut out, text.as_bytes());
        }
        let (big, small) = e.icons.as_ref().map_or((&[][..], &[][..]), |(a, b)| (a, b));
        put(&mut out, big);
        put(&mut out, small);
    }
    out
}

fn parse(bytes: &[u8], sizes: (i32, i32)) -> Option<Vec<Entry>> {
    let mut r = Reader(bytes);
    if r.take(4)? != MAGIC || (r.number()? as i32, r.number()? as i32) != sizes {
        return None;
    }
    let count = (r.number()? as usize).min(MAX_APPS);
    (0..count)
        .map(|_| {
            let (name, id, target) = (r.text()?, r.text()?, r.text()?);
            let (big, small) = (r.icon(sizes.0)?, r.icon(sizes.1)?);
            Some(Entry { name, id, target, icons: big.zip(small) })
        })
        .collect()
}

/// Las aplicaciones guardadas, si las hay a ese tamaño.
pub fn load(sizes: (i32, i32)) -> Option<Vec<Entry>> {
    parse(&std::fs::read(beside_exe(FILE)?).ok()?, sizes)
}

pub fn exists() -> bool {
    beside_exe(FILE).is_some_and(|p| p.exists())
}

// ------------------------------------------------------------------ ayudante

/// Pone al día el archivo. Devuelve si ha cambiado y los archivos recientes.
pub fn refresh(sizes: (i32, i32)) -> Option<(bool, Vec<Recent>)> {
    let bytes = helper::ask(&["--catalog".into(), sizes.0.to_string(), sizes.1.to_string()])?;
    parse_news(&bytes, sizes.1)
}

fn parse_news(bytes: &[u8], side: i32) -> Option<(bool, Vec<Recent>)> {
    let mut r = Reader(bytes);
    let changed = r.take(1)?[0] == 1;
    let count = (r.number()? as usize).min(MAX_RECENTS);
    let list = (0..count)
        .map(|_| Some(Recent { name: r.text()?, path: r.text()?, when: r.text()?, icon: r.icon(side)? }))
        .collect::<Option<_>>()?;
    Some((changed, list))
}

fn write_news(changed: bool, recents: &[Recent]) -> Vec<u8> {
    let mut out = vec![changed as u8];
    out.extend((recents.len() as u32).to_le_bytes());
    for r in recents {
        for text in [&r.name, &r.path, &r.when] {
            put(&mut out, text.as_bytes());
        }
        put(&mut out, r.icon.as_deref().unwrap_or_default());
    }
    out
}

pub fn serve(args: &[String]) {
    let size = |i: usize, or: i32| args.get(i).and_then(|a| a.parse().ok()).filter(|v| (8..=256).contains(v)).unwrap_or(or);
    let sizes = (size(0, 32), size(1, 24));
    let old = load(sizes);
    let age = beside_exe(FILE).and_then(|p| p.metadata().ok()?.modified().ok()?.elapsed().ok());
    let known = old.as_deref().filter(|_| age.is_some_and(|a| a < FRESH)).unwrap_or_default();
    let list: Vec<Entry> = installed()
        .into_iter()
        .map(|e| match known.iter().find(|k| k.id == e.id && k.icons.is_some()) {
            Some(k) => Entry { icons: k.icons.clone(), ..e },
            None => {
                let path = format!(r"shell:AppsFolder\{}", e.id);
                Entry { icons: icon(&path, sizes.0).zip(icon(&path, sizes.1)), ..e }
            }
        })
        .collect();
    // Si el shell no ha contestado, vale lo que había
    let changed = !list.is_empty() && old.as_ref() != Some(&list);
    if changed || (age.is_some_and(|a| a >= FRESH) && !list.is_empty()) {
        if let Some(path) = beside_exe(FILE) {
            // De una vez: el menú nunca lee un archivo a medias
            let new = path.with_extension("nuevo");
            let _ = std::fs::write(&new, write(&list, sizes)).and_then(|_| std::fs::rename(&new, &path));
        }
    }
    helper::answer(&write_news(changed, &recents(sizes.1)));
}

fn installed() -> Vec<Entry> {
    let mut list = Vec::new();
    // La de prueba puede quedarse con una lista inventada
    if cfg!(feature = "prueba") && std::env::var_os("BETTERTASK_FIJO").is_some() {
        return list;
    }
    unsafe {
        let folder = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None);
        let Ok(items) = folder.and_then(|f| f.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems)) else {
            return list;
        };
        loop {
            let mut item = [None];
            if items.Next(&mut item, None).is_err() || list.len() >= MAX_APPS {
                break;
            }
            let [Some(item)] = item else { break };
            let name = |how| item.GetDisplayName(how).map(|p| take_pwstr(p)).unwrap_or_default();
            let (title, id) = (name(SIGDN_NORMALDISPLAY), name(SIGDN_PARENTRELATIVEPARSING));
            let target = item
                .cast::<IShellItem2>()
                .and_then(|i| i.GetString(&TARGET))
                .map(|p| take_pwstr(p))
                .unwrap_or_default();
            if wanted(&title, &id, &target) {
                let target = if target.contains(':') && Path::new(&target).is_file() { target } else { String::new() };
                list.push(Entry { name: title, id, target, icons: None });
            }
        }
    }
    list.sort_by_cached_key(|e| fold(&e.name));
    list
}

/// De una aplicación de la Tienda: si puede abrirse como administrador (las de escritorio
/// empaquetadas, como Spotify o Terminal) y la carpeta donde está instalada.
pub fn package(id: &str) -> (bool, Option<String>) {
    if !id.contains('!') {
        return (false, None);
    }
    unsafe {
        let path = HSTRING::from(format!(r"shell:AppsFolder\{id}"));
        let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem2>(&path, None) else { return (false, None) };
        let key = |name: PCWSTR| {
            let mut key = PROPERTYKEY::default();
            PSGetPropertyKeyFromName(name, &mut key).ok().map(|_| key)
        };
        // 0 es una aplicación de escritorio; 1, una de las que solo viven en su caja
        let desktop = key(w!("System.AppUserModel.HostEnvironment")).and_then(|k| item.GetUInt32(&k).ok()) == Some(0);
        let folder = key(w!("System.AppUserModel.PackageInstallPath"))
            .and_then(|k| item.GetString(&k).ok())
            .map(|p| take_pwstr(p))
            .filter(|p| Path::new(p).is_dir());
        (desktop, folder)
    }
}

/// Ni desinstaladores ni enlaces a páginas: no son aplicaciones.
fn wanted(name: &str, id: &str, target: &str) -> bool {
    let (name, id, target) = (fold(name), id.to_lowercase(), target.to_lowercase());
    let web = |t: &str| t.starts_with("http:") || t.starts_with("https:");
    let removes = ["uninstall", "desinstalar", "desinstala "].iter().any(|w| name.starts_with(w));
    !name.is_empty() && !id.is_empty() && !removes && !web(&id) && !web(&target)
}

/// Icono cuadrado de ese lado exacto; los más pequeños quedan centrados, sin ampliar.
fn icon(path: &str, side: i32) -> Option<Vec<u8>> {
    let (pixels, w, h) = shell_pixels(path, side)?;
    if (w, h) == (side, side) {
        return Some(pixels);
    }
    if w > side || h > side {
        return None;
    }
    let (left, top) = ((side - w) / 2, (side - h) / 2);
    let mut out = vec![0u8; (side * side * 4) as usize];
    for y in 0..h {
        let (from, to) = ((y * w * 4) as usize, (((y + top) * side + left) * 4) as usize);
        out[to..to + (w * 4) as usize].copy_from_slice(&pixels[from..from + (w * 4) as usize]);
    }
    Some(out)
}

/// Últimos archivos abiertos, de la misma lista que usa Windows. No se guardan en ningún sitio.
fn recents(side: i32) -> Vec<Recent> {
    // Windows deja desactivarlos en Configuración
    if reg_dword(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced", "Start_TrackDocs") == Some(0) {
        return Vec::new();
    }
    let Some(base) = std::env::var_os("APPDATA") else { return Vec::new() };
    let mut links: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(Path::new(&base).join(r"Microsoft\Windows\Recent"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    links.sort_by(|a, b| b.cmp(a));
    let mut list: Vec<Recent> = Vec::new();
    for (when, link) in links.into_iter().take(60) {
        let path = unsafe { winlist::link_target(&link) }.unwrap_or_default();
        // Un disco de red apagado tendría al ayudante esperando
        if path.is_empty() || path.starts_with(r"\\") || list.iter().any(|r| r.path == path) || !Path::new(&path).is_file() {
            continue;
        }
        let name = Path::new(&path).file_name().unwrap_or_default().to_string_lossy().into_owned();
        list.push(Recent { name, when: ago(when.elapsed().unwrap_or_default()), icon: icon(&path, side), path });
        if list.len() == MAX_RECENTS {
            break;
        }
    }
    list
}

fn ago(d: Duration) -> String {
    let m = d.as_secs() / 60;
    match m {
        0 => "Ahora mismo".into(),
        1..60 => format!("Hace {m} min"),
        60..1440 => format!("Hace {} h", m / 60),
        1440..2880 => "Hace 1 día".into(),
        _ => format!("Hace {} días", m / 1440),
    }
}

// ------------------------------------------------------------------ ancladas

/// Las ancladas en el menú. Si nunca se ha tocado, dos que están en cualquier Windows.
pub fn pins() -> Vec<String> {
    match beside_exe(PINS).and_then(|p| std::fs::read_to_string(p).ok()) {
        Some(text) => text.lines().map(str::trim).filter(|l| !l.is_empty()).take(MAX_PINS).map(String::from).collect(),
        None => vec![
            "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel".into(),
            "Microsoft.Windows.Explorer".into(),
        ],
    }
}

pub fn save_pins(pins: &[String]) {
    if let Some(path) = beside_exe(PINS) {
        let _ = std::fs::write(path, pins.iter().map(|p| format!("{p}\n")).collect::<String>());
    }
}

// ------------------------------------------------------------------- búsqueda

/// Sin mayúsculas ni tildes.
pub fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

/// Lo bien que encaja un nombre con lo escrito, ambos ya simplificados: menos es mejor.
pub fn rank(name: &str, query: &str) -> Option<u32> {
    let words = || name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    if name.starts_with(query) {
        return Some(0);
    }
    if words().any(|w| w.starts_with(query)) {
        return Some(1);
    }
    // «vis cod» encuentra Visual Studio Code
    if query.contains(' ') && query.split_whitespace().all(|q| words().any(|w| w.starts_with(q))) {
        return Some(2);
    }
    // «vsc», también
    let initials: String = words().filter_map(|w| w.chars().next()).collect();
    if query.chars().count() > 1 && initials.starts_with(query) {
        return Some(3);
    }
    name.contains(query).then_some(4)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Solo en un Windows de verdad: `--ignored --nocapture` enseña lo que dice cada una.
    #[test]
    #[ignore]
    fn store_apps_say_how_to_open_them() {
        let list = installed();
        let packaged: Vec<_> = list.iter().filter(|e| e.target.is_empty() && e.id.contains('!')).collect();
        for e in &packaged {
            println!("tienda: {} | {:?}", e.name, package(&e.id));
        }
        assert!(package(r"C:\no es una app.exe") == (false, None));
    }

    fn entry(name: &str, icons: Icons) -> Entry {
        Entry { name: name.into(), id: format!("id {name}"), target: r"C:\x y\z.exe".into(), icons }
    }

    #[test]
    fn the_list_survives_the_disk_and_broken_files_are_refused() {
        let list = vec![entry("Ñu", Some((vec![7; 64], vec![9; 16]))), entry("Sin icono", None)];
        let bytes = write(&list, (4, 2));
        assert_eq!(parse(&bytes, (4, 2)), Some(list));
        assert_eq!(parse(&bytes, (5, 2)), None);
        for cut in 0..bytes.len() {
            assert_eq!(parse(&bytes[..cut], (4, 2)), None);
        }
        let mut huge = bytes.clone();
        huge[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse(&huge, (4, 2)), None);
    }

    #[test]
    fn recents_survive_the_trip() {
        let r = Recent { name: "a.pdf".into(), path: r"C:\a.pdf".into(), when: "Ayer".into(), icon: Some(vec![1; 16]) };
        let list = vec![r.clone(), Recent { icon: None, ..r }];
        let bytes = write_news(true, &list);
        assert_eq!(parse_news(&bytes, 2), Some((true, list)));
        assert!((0..bytes.len()).all(|cut| parse_news(&bytes[..cut], 2).is_none()));
    }

    #[test]
    fn searching_ignores_accents_and_prefers_beginnings() {
        assert_eq!(fold("Configuración ÑANDÚ"), "configuracion nandu");
        assert_eq!(fold("Cafe\u{301}"), "cafe");
        let r = |name: &str, q: &str| rank(&fold(name), &fold(q));
        assert_eq!(r("Configuración", "CONFÍ"), Some(0));
        assert_eq!(r("Visual Studio Code", "code"), Some(1));
        assert_eq!(r("Visual Studio Code", "vis cod"), Some(2));
        assert_eq!(r("Visual Studio Code", "vsc"), Some(3));
        assert_eq!(r("Visual Studio Code", "udio"), Some(4));
        assert_eq!((r("Paint", "x"), r("Paint", "  ")), (None, None));
    }

    #[test]
    fn times_and_unwanted_entries() {
        let t = |s: u64| ago(Duration::from_secs(s));
        assert_eq!([t(5), t(300), t(7200), t(90_000), t(864_000)], ["Ahora mismo", "Hace 5 min", "Hace 2 h", "Hace 1 día", "Hace 10 días"]);
        assert!(wanted("Paint", "p", "") && !wanted("Uninstall Paint", "p", "") && !wanted("Web", "https://a.b", "") && !wanted("Web", "a", "HTTP://a"));
    }
}
