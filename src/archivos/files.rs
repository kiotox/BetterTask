//! Lectura del disco, siempre fuera del hilo de la ventana: una unidad de red lenta o una
//! carpeta enorme no la paran.

use std::ffi::c_void;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::core::{Interface, HSTRING};
use windows::Win32::Foundation::{HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM, WIN32_FIND_DATAW};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use super::order::{arrange, day, Day, Shape};
use super::shell;

pub const WM_NEWS: u32 = WM_APP + 1;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub dir: bool,
    pub size: u64,
    /// Última modificación, en el reloj de Windows.
    pub when: u64,
    pub what: What,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What {
    File,
    Dir,
    Drive,
    /// Un equipo, un recurso compartido o un dispositivo de la red.
    Far,
}

impl Entry {
    pub fn kind(&self) -> String {
        self.path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
    }

    fn read(path: PathBuf, hidden: bool) -> Option<Self> {
        let meta = std::fs::metadata(&path).or_else(|_| std::fs::symlink_metadata(&path)).ok()?;
        Self::from(path, &meta, hidden)
    }

    fn from(path: PathBuf, meta: &std::fs::Metadata, hidden: bool) -> Option<Self> {
        let attributes = meta.file_attributes();
        let secret = attributes & FILE_ATTRIBUTE_HIDDEN.0 != 0;
        if (secret && !hidden) || (secret && attributes & FILE_ATTRIBUTE_SYSTEM.0 != 0) {
            return None;
        }
        let name = path.file_name()?.to_string_lossy().into_owned();
        let what = if meta.is_dir() { What::Dir } else { What::File };
        Some(Self { name, dir: meta.is_dir(), size: meta.len(), when: meta.last_write_time(), what, path })
    }
}

pub enum Job {
    Folder(PathBuf),
    /// Cuenta lo que hay en las ancladas y busca los archivos recientes.
    Home(Vec<PathBuf>),
    Search(Vec<PathBuf>, String),
    Pc,
    /// Los equipos de la red. Solo se buscan cuando alguien abre Red.
    Net,
}

pub type Pixels = (Vec<u8>, usize, usize);

/// Imagen que hace falta: de un archivo o, con `key` de la forma `*.txt`, de todo su tipo.
#[derive(Clone, PartialEq, Debug)]
pub struct Want {
    pub key: PathBuf,
    pub path: PathBuf,
    pub when: u64,
    pub side: i32,
    pub thumb: bool,
}

/// Lo que enseña el panel de detalles y cuesta averiguar.
#[derive(Default, Clone, PartialEq, Debug)]
pub struct Info {
    pub lines: Vec<(&'static str, String)>,
    pub total: Option<Total>,
}

#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub struct Total {
    pub bytes: u64,
    pub files: usize,
    pub dirs: usize,
    /// Ya está todo contado.
    pub whole: bool,
}

pub enum News {
    /// Con `done` a falso puede venir más de lo mismo.
    Rows { turn: u64, rows: Result<Vec<Entry>, String>, counts: Vec<Option<usize>>, done: bool },
    Picture(Want, Option<Pixels>),
    Info(u64, Info),
    Preview(u64, Option<Pixels>),
    Done(super::ops::Report),
}

/// Las imágenes pedidas. Cada fotograma cambia la lista por lo que se ve en ese momento, así que
/// lo que ya ha pasado de largo no se llega a leer.
#[derive(Default)]
struct Queue {
    line: Mutex<Vec<Want>>,
    bell: Condvar,
}

pub struct Reader {
    window: isize,
    to: Sender<News>,
    pub from: Receiver<News>,
    /// Solo vale la última petición: las anteriores dejan de trabajar.
    turn: Arc<AtomicU64>,
    look: Arc<AtomicU64>,
    pictures: Option<Arc<Queue>>,
}

pub fn tell(window: isize, to: &Sender<News>, news: News) {
    if to.send(news).is_ok() {
        unsafe {
            let _ = PostMessageW(Some(HWND(window as *mut c_void)), WM_NEWS, WPARAM(0), LPARAM(0));
        }
    }
}

fn enter() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

const MOST_FOUND: usize = 1000;
const RECENTS: usize = 12;
/// Lo que se está dispuesto a contar dentro de lo elegido.
const WEIGH: Duration = Duration::from_secs(8);

impl Reader {
    pub fn new(hwnd: HWND) -> Self {
        let (to, from) = std::sync::mpsc::channel();
        Self { window: hwnd.0 as isize, to, from, turn: Arc::default(), look: Arc::default(), pictures: None }
    }

    /// Por dónde contesta un trabajo de otro hilo.
    pub fn line(&self) -> (isize, Sender<News>) {
        (self.window, self.to.clone())
    }

    pub fn ask(&self, job: Job, hidden: bool, shape: Shape) -> u64 {
        let turn = self.turn.fetch_add(1, Ordering::Relaxed) + 1;
        let (window, to, now) = (self.window, self.to.clone(), self.turn.clone());
        std::thread::spawn(move || {
            let late = || now.load(Ordering::Relaxed) != turn;
            let mut counts = Vec::new();
            let mut rows = match job {
                Job::Folder(p) if shell::server(&p) => {
                    enter();
                    shell::children(&p).map_err(|_| "No se puede entrar en este equipo.".into())
                }
                Job::Folder(p) => folder(&p, hidden).map_err(|e| reason(&e)),
                Job::Home(pins) => {
                    counts = pins.iter().map(|p| folder(p, hidden).ok().map(|r| r.len())).collect();
                    Ok(recents())
                }
                Job::Search(roots, text) => Ok(search(roots, &text, hidden, &late)),
                Job::Pc => Ok(shell::drives().iter().map(|d| d.entry()).collect()),
                Job::Net => {
                    enter();
                    // Los equipos van contestando durante unos segundos
                    for round in 0..4 {
                        if round > 0 {
                            std::thread::sleep(Duration::from_millis(1500));
                        }
                        if late() {
                            return;
                        }
                        let mut rows = shell::network().map_err(|_| "No se puede consultar la red.".into());
                        if let Ok(rows) = &mut rows {
                            arrange(rows, &shape, today());
                        }
                        tell(window, &to, News::Rows { turn, rows, counts: Vec::new(), done: round == 3 });
                    }
                    return;
                }
            };
            if let (Ok(rows), false) = (&mut rows, late()) {
                arrange(rows, &shape, today());
            }
            if !late() {
                tell(window, &to, News::Rows { turn, rows, counts, done: true });
            }
        });
        turn
    }

    pub fn is_last(&self, turn: u64) -> bool {
        self.turn.load(Ordering::Relaxed) == turn
    }

    /// Lo que se ve y aún no tiene imagen: miniaturas de fotos y vídeos, e iconos.
    pub fn pictures(&mut self, want: Vec<Want>) {
        if want.is_empty() && self.pictures.is_none() {
            return;
        }
        let (window, to) = (self.window, self.to.clone());
        let queue = self.pictures.get_or_insert_with(|| {
            let queue: Arc<Queue> = Arc::default();
            let mine = queue.clone();
            std::thread::spawn(move || {
                enter();
                loop {
                    let mut line = mine.line.lock().unwrap_or_else(PoisonError::into_inner);
                    while line.is_empty() {
                        line = mine.bell.wait(line).unwrap_or_else(PoisonError::into_inner);
                    }
                    let want = line.remove(0);
                    drop(line);
                    let pixels = pixels(&want.path, want.side, want.thumb);
                    tell(window, &to, News::Picture(want, pixels));
                }
            });
            queue
        });
        *queue.line.lock().unwrap_or_else(PoisonError::into_inner) = want;
        queue.bell.notify_one();
    }

    /// Averigua lo del panel de detalles. Pedir otra cosa, o nada, para lo que hubiera a medias.
    pub fn look(&self, paths: Vec<PathBuf>, side: i32) {
        let turn = self.look.fetch_add(1, Ordering::Relaxed) + 1;
        if paths.is_empty() {
            return;
        }
        let (window, to, now) = (self.window, self.to.clone(), self.look.clone());
        std::thread::spawn(move || {
            let late = || now.load(Ordering::Relaxed) != turn;
            // Al recorrer una carpeta con las flechas solo cuenta donde se para
            std::thread::sleep(Duration::from_millis(120));
            if late() {
                return;
            }
            enter();
            let mut info = Info::default();
            if let [one] = paths.as_slice() {
                info.lines = shell::properties(one);
                if let Ok(meta) = std::fs::metadata(one) {
                    info.lines.push(("Creado", shell::date(meta.creation_time())));
                }
                tell(window, &to, News::Info(turn, info.clone()));
                if one.is_file() {
                    let pixels = pixels(one, side, true).or_else(|| pixels(one, side.min(96), false));
                    return tell(window, &to, News::Preview(turn, pixels));
                }
                // El contenido de una unidad entera no merece el trabajo
                if one.parent().is_none() {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(250));
            let total = weigh(paths, WEIGH, &late, &mut |t| tell(window, &to, News::Info(turn, Info { total: Some(t), ..info.clone() })));
            if !late() {
                tell(window, &to, News::Info(turn, Info { total: Some(total), ..info }));
            }
        });
    }

    pub fn is_look(&self, turn: u64) -> bool {
        self.look.load(Ordering::Relaxed) == turn
    }
}

pub fn today() -> Day {
    let now = unsafe { GetSystemTimeAsFileTime() };
    day((now.dwHighDateTime as u64) << 32 | now.dwLowDateTime as u64).unwrap_or(Day { n: 0, year: 1601, month: 1 })
}

fn reason(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => "No tienes permiso para abrir esta carpeta.",
        std::io::ErrorKind::NotFound => "Esta carpeta ya no existe.",
        _ => "No se puede abrir esta carpeta.",
    }
    .into()
}

fn folder(path: &Path, hidden: bool) -> std::io::Result<Vec<Entry>> {
    let rows = std::fs::read_dir(path)?.flatten().filter_map(|e| {
        // En Windows estos datos ya vienen con el listado; un acceso a otro sitio pide los del destino
        let link = e.file_type().is_ok_and(|t| t.is_symlink());
        if link { Entry::read(e.path(), hidden) } else { Entry::from(e.path(), &e.metadata().ok()?, hidden) }
    });
    Ok(rows.collect())
}

/// Suma lo que hay dentro, sin seguir accesos a otros sitios. Cuenta de vez en cuando cómo va.
fn weigh(paths: Vec<PathBuf>, most: Duration, late: &dyn Fn() -> bool, tell: &mut dyn FnMut(Total)) -> Total {
    let mut t = Total::default();
    let start = Instant::now();
    let mut told = start;
    let mut line = Vec::new();
    for p in paths {
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() => line.push(p),
            Ok(m) => (t.bytes, t.files) = (t.bytes + m.len(), t.files + 1),
            Err(_) => {}
        }
    }
    while let Some(at) = line.pop() {
        if late() || start.elapsed() > most {
            return t;
        }
        for e in std::fs::read_dir(at).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                t.dirs += 1;
                line.push(e.path());
            } else if !m.is_symlink() {
                (t.bytes, t.files) = (t.bytes + m.len(), t.files + 1);
            }
        }
        if told.elapsed() > Duration::from_millis(500) {
            told = Instant::now();
            tell(t);
        }
    }
    Total { whole: true, ..t }
}

fn search(roots: Vec<PathBuf>, text: &str, hidden: bool, late: &dyn Fn() -> bool) -> Vec<Entry> {
    let text = text.to_lowercase();
    let mut found: Vec<Entry> = Vec::new();
    // Por niveles: lo más cercano sale primero
    let mut line: std::collections::VecDeque<PathBuf> = roots.into();
    while let Some(at) = line.pop_front() {
        if late() || found.len() >= MOST_FOUND {
            break;
        }
        for e in std::fs::read_dir(at).into_iter().flatten().flatten() {
            let link = e.file_type().is_ok_and(|t| t.is_symlink());
            let Some(row) = e.metadata().ok().and_then(|m| Entry::from(e.path(), &m, hidden)) else { continue };
            if row.dir && !link {
                line.push_back(row.path.clone());
            }
            if row.name.to_lowercase().contains(&text) && !found.iter().any(|f| f.path == row.path) {
                found.push(row);
            }
        }
    }
    found.truncate(MOST_FOUND);
    found
}

/// Archivos abiertos hace poco, según los accesos que guarda Windows.
fn recents() -> Vec<Entry> {
    // Las fotos de prueba no enseñan los de la persona
    if let Some(dir) = std::env::var_os("BETTERTASK_RECIENTES").filter(|_| cfg!(feature = "prueba")) {
        return folder(Path::new(&dir), false).unwrap_or_default().into_iter().filter(|e| !e.dir).collect();
    }
    enter();
    let Some(dir) = shell::known(&FOLDERID_Recent) else { return Vec::new() };
    let mut links: Vec<(u64, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
        .filter_map(|e| Some((e.metadata().ok()?.last_write_time(), e.path())))
        .collect();
    links.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out: Vec<Entry> = Vec::new();
    for (_, link) in links.into_iter().take(60) {
        // Mirar en otra máquina podría tardar mucho si está apagada
        let Some(path) = target(&link).filter(|p| !p.as_os_str().to_string_lossy().starts_with(r"\\")) else { continue };
        if let Some(e) = Entry::read(path, false).filter(|e| !e.dir && !out.iter().any(|o| o.path == e.path)) {
            out.push(e);
        }
        if out.len() == RECENTS {
            break;
        }
    }
    out
}

fn target(link: &Path) -> Option<PathBuf> {
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        shell.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(link), STGM_READ).ok()?;
        let mut path = [0u16; 1024];
        shell.GetPath(&mut path, &mut WIN32_FIND_DATAW::default(), 0).ok()?;
        let end = path.iter().position(|c| *c == 0)?;
        (end > 0).then(|| String::from_utf16_lossy(&path[..end]).into())
    }
}

fn pixels(path: &Path, side: i32, thumb: bool) -> Option<Pixels> {
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let how = if thumb { SIIGBF_THUMBNAILONLY } else { SIIGBF_ICONONLY };
        let bitmap = factory.GetImage(SIZE { cx: side, cy: side }, how).ok()?;
        let mut info = BITMAP::default();
        GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some(&mut info as *mut _ as *mut c_void));
        let (w, h) = (info.bmWidth, info.bmHeight.abs());
        let mut data = vec![0u8; (w * h * 4).max(0) as usize];
        let mut head = shell::header(w, h);
        let dc = CreateCompatibleDC(None);
        let lines = GetDIBits(dc, bitmap, 0, h as u32, Some(data.as_mut_ptr() as *mut c_void), &mut head, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(bitmap.into());
        // Las que no tienen transparencia la traen a cero
        if data.iter().skip(3).step_by(4).all(|a| *a == 0) {
            data.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        }
        // Sin imagen de verdad se queda nuestro dibujo
        (lines > 0 && w.max(h) >= 8).then_some((data, w as usize, h as usize))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bt-archivos-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn search_goes_down_and_stops_when_late() {
        let dir = place("busca");
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join("a/b/Niño.txt"), "x").unwrap();
        let hit = search(vec![dir.clone(), dir.join("a")], "NIÑO", false, &|| false);
        assert_eq!(hit.len(), 1);
        assert!(search(vec![dir.clone()], "niño", false, &|| true).is_empty());
        assert!(folder(&dir.join("nada"), false).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_folder_weighs_what_is_inside_and_can_be_left() {
        let dir = place("peso");
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join("a/b/x.bin"), [0; 700]).unwrap();
        std::fs::write(dir.join("y.bin"), [0; 24]).unwrap();
        let most = Duration::from_secs(5);
        let all = weigh(vec![dir.join("a"), dir.join("y.bin")], most, &|| false, &mut |_| {});
        assert_eq!(all, Total { bytes: 724, files: 2, dirs: 1, whole: true });
        assert!(!weigh(vec![dir.clone()], most, &|| true, &mut |_| {}).whole);
        assert!(!weigh(vec![dir.clone()], Duration::ZERO, &|| false, &mut |_| {}).whole);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
