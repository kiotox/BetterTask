//! Copiar, mover, cambiar de nombre y eliminar, siempre con la operación de archivos de Windows:
//! suyos son el progreso, los permisos y la pregunta cuando ya hay algo con ese nombre. Van en
//! otro hilo, así que la ventana sigue respondiendo.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Sender;

use windows::core::{implement, Ref, Result, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::UI::Shell::*;

use super::files::{tell, News};
use super::shell;

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Copy(Vec<PathBuf>, PathBuf),
    Move(Vec<PathBuf>, PathBuf),
    Rename(PathBuf, String),
    Recycle(Vec<PathBuf>),
    /// Para siempre. Windows pide confirmación.
    Erase(Vec<PathBuf>),
    Undo(Undo),
}

/// Lo que hace falta para dejarlo como estaba.
#[derive(Clone, Debug, PartialEq)]
pub enum Undo {
    /// Dónde está cada cosa ahora y dónde estaba.
    Back(Vec<(PathBuf, PathBuf)>),
    /// Copias y carpetas nuevas: a la papelera.
    Drop(Vec<PathBuf>),
    /// Dónde está en la papelera y dónde estaba.
    Restore(Vec<(PathBuf, PathBuf)>),
}

pub struct Report {
    pub act: Act,
    /// Dónde han quedado los de primer nivel.
    pub made: Vec<PathBuf>,
    pub undo: Option<Undo>,
    pub count: usize,
    pub failed: bool,
    /// Venía de cortar y pegar.
    pub pasted: bool,
}

type Pairs = Rc<RefCell<Vec<(PathBuf, PathBuf)>>>;

/// Apunta adónde ha ido a parar cada cosa.
#[implement(IFileOperationProgressSink)]
struct Sink(Pairs);

impl Sink {
    fn note(&self, from: &Ref<IShellItem>, to: &Ref<IShellItem>, how: HRESULT) {
        let name = |i: &Ref<IShellItem>| i.as_ref().and_then(|i| shell::path_of(i, SIGDN_FILESYSPATH));
        if how.is_ok() {
            // Lo que se ha saltado no trae elemento nuevo
            if let (Some(from), Some(to)) = (name(from), name(to)) {
                self.0.borrow_mut().push((from.into(), to.into()));
            }
        }
    }
}

type Item<'a> = Ref<'a, IShellItem>;

impl IFileOperationProgressSink_Impl for Sink_Impl {
    fn StartOperations(&self) -> Result<()> { Ok(()) }
    fn FinishOperations(&self, _: HRESULT) -> Result<()> { Ok(()) }
    fn PreRenameItem(&self, _: u32, _: Item, _: &PCWSTR) -> Result<()> { Ok(()) }
    fn PostRenameItem(&self, _: u32, item: Item, _: &PCWSTR, how: HRESULT, new: Item) -> Result<()> {
        self.note(&item, &new, how);
        Ok(())
    }
    fn PreMoveItem(&self, _: u32, _: Item, _: Item, _: &PCWSTR) -> Result<()> { Ok(()) }
    fn PostMoveItem(&self, _: u32, item: Item, _: Item, _: &PCWSTR, how: HRESULT, new: Item) -> Result<()> {
        self.note(&item, &new, how);
        Ok(())
    }
    fn PreCopyItem(&self, _: u32, _: Item, _: Item, _: &PCWSTR) -> Result<()> { Ok(()) }
    fn PostCopyItem(&self, _: u32, item: Item, _: Item, _: &PCWSTR, how: HRESULT, new: Item) -> Result<()> {
        self.note(&item, &new, how);
        Ok(())
    }
    fn PreDeleteItem(&self, _: u32, _: Item) -> Result<()> { Ok(()) }
    fn PostDeleteItem(&self, _: u32, item: Item, how: HRESULT, new: Item) -> Result<()> {
        self.note(&item, &new, how);
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Item, _: &PCWSTR) -> Result<()> { Ok(()) }
    fn PostNewItem(&self, _: u32, _: Item, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Item) -> Result<()> { Ok(()) }
    fn UpdateProgress(&self, _: u32, _: u32) -> Result<()> { Ok(()) }
    fn ResetTimer(&self) -> Result<()> { Ok(()) }
    fn PauseTimer(&self) -> Result<()> { Ok(()) }
    fn ResumeTimer(&self) -> Result<()> { Ok(()) }
}

fn item(path: &Path) -> Result<IShellItem> {
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(path), None) }
}

fn parent(path: &Path) -> Result<IShellItem> {
    item(path.parent().unwrap_or(path))
}

fn name(path: &Path) -> HSTRING {
    path.file_name().map(HSTRING::from).unwrap_or_default()
}

pub fn same(a: &Path, b: &Path) -> bool {
    a == b || a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// Si `to` es `from` o está dentro.
pub fn within(to: &Path, from: &Path) -> bool {
    to.ancestors().any(|a| same(a, from))
}

/// Qué hay que pedirle a Windows. Con `quiet` no enseña nada: solo para las pruebas.
fn perform(hwnd: HWND, act: &Act, quiet: bool) -> Result<(Vec<(PathBuf, PathBuf)>, bool)> {
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        let pairs = Pairs::default();
        let sink: IFileOperationProgressSink = Sink(pairs.clone()).into();
        let mut flags = match act {
            Act::Recycle(_) | Act::Undo(Undo::Drop(_)) => FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOFX_ADDUNDORECORD | FOFX_RECYCLEONDELETE,
            Act::Erase(_) => FILEOPERATION_FLAGS(0),
            // Copiar algo donde ya está hace otra copia; en el resto Windows pregunta
            Act::Copy(from, to) if from.iter().all(|p| p.parent().is_some_and(|q| same(q, to))) => FOF_ALLOWUNDO | FOFX_ADDUNDORECORD | FOF_RENAMEONCOLLISION,
            _ => FOF_ALLOWUNDO | FOFX_ADDUNDORECORD | FOF_NOCONFIRMMKDIR,
        };
        if quiet {
            flags |= FOF_NO_UI;
        }
        op.SetOperationFlags(flags)?;
        if !hwnd.is_invalid() {
            op.SetOwnerWindow(hwnd)?;
        }
        op.Advise(&sink)?;
        match act {
            Act::Copy(from, to) => {
                let to = item(to)?;
                for p in from {
                    op.CopyItem(&item(p)?, &to, None, None)?;
                }
            }
            Act::Move(from, to) => {
                let to = item(to)?;
                for p in from {
                    op.MoveItem(&item(p)?, &to, None, None)?;
                }
            }
            Act::Rename(path, name) => op.RenameItem(&item(path)?, &HSTRING::from(name.as_str()), None)?,
            Act::Recycle(paths) | Act::Erase(paths) | Act::Undo(Undo::Drop(paths)) => {
                for p in paths {
                    op.DeleteItem(&item(p)?, None)?;
                }
            }
            Act::Undo(Undo::Back(pairs) | Undo::Restore(pairs)) => {
                for (now, before) in pairs {
                    op.MoveItem(&item(now)?, &parent(before)?, &name(before), None)?;
                }
            }
        }
        op.PerformOperations()?;
        let aborted = op.GetAnyOperationsAborted()?.as_bool();
        let pairs = pairs.take();
        Ok((pairs, aborted))
    }
}

fn undo_of(act: &Act, pairs: &[(PathBuf, PathBuf)]) -> Option<Undo> {
    let swapped = || pairs.iter().map(|(from, to)| (to.clone(), from.clone())).collect();
    if pairs.is_empty() {
        return None;
    }
    match act {
        Act::Copy(..) => Some(Undo::Drop(pairs.iter().map(|p| p.1.clone()).collect())),
        Act::Move(..) | Act::Rename(..) => Some(Undo::Back(swapped())),
        Act::Recycle(_) => Some(Undo::Restore(swapped())),
        Act::Erase(_) | Act::Undo(_) => None,
    }
}

/// Lo de primer nivel: al pasar de una unidad a otra Windows avisa también de lo de dentro.
fn asked(act: &Act, mut pairs: Vec<(PathBuf, PathBuf)>) -> Vec<(PathBuf, PathBuf)> {
    if let Act::Copy(from, _) | Act::Move(from, _) | Act::Recycle(from) = act {
        pairs.retain(|p| from.iter().any(|f| same(f, &p.0)));
    }
    pairs
}

fn go(hwnd: HWND, act: Act, pasted: bool, quiet: bool) -> Report {
    let done = perform(hwnd, &act, quiet);
    let failed = done.as_ref().err().map(|e| super::prefs::log(&format!("operación: {e}"))).is_some();
    let pairs = asked(&act, done.map(|d| d.0).unwrap_or_default());
    if let Act::Undo(Undo::Restore(_)) = &act {
        // Junto a lo eliminado queda una ficha con su nombre, que ya no describe nada
        for (now, _) in &pairs {
            let card = now.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("$R")).map(|n| now.with_file_name(format!("$I{n}")));
            if let Some(card) = card.filter(|_| !now.exists()) {
                let _ = std::fs::remove_file(card);
            }
        }
    }
    let count = match &act {
        Act::Erase(paths) => paths.iter().filter(|p| std::fs::symlink_metadata(p).is_err()).count(),
        _ => pairs.len(),
    };
    let made = if matches!(act, Act::Recycle(_) | Act::Undo(Undo::Drop(_))) { Vec::new() } else { pairs.iter().map(|p| p.1.clone()).collect() };
    Report { undo: undo_of(&act, &pairs), act, made, count, failed, pasted }
}

/// Lo hace en otro hilo y contesta con `News::Done`.
pub fn start(line: (isize, Sender<News>), act: Act, pasted: bool) {
    std::thread::spawn(move || {
        unsafe {
            let _ = OleInitialize(None);
        }
        let report = go(HWND(line.0 as *mut _), act, pasted, false);
        tell(line.0, &line.1, News::Done(report));
        unsafe { OleUninitialize() };
    });
}

/// Mover dentro de la misma unidad y copiar entre dos, salvo que las teclas digan otra cosa.
/// Nada si no tiene sentido soltarlo ahí.
pub fn copies(from: &[PathBuf], to: &Path, ctrl: bool, shift: bool) -> Option<bool> {
    let root = |p: &Path| p.components().next().map(|c| c.as_os_str().to_string_lossy().to_lowercase());
    let copy = if ctrl != shift { ctrl } else { from.iter().any(|p| root(p) != root(to)) };
    let inside = from.iter().any(|p| within(to, p));
    let still = !copy && from.iter().all(|p| p.parent().is_some_and(|q| same(q, to)));
    (!from.is_empty() && !inside && !still).then_some(copy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_follows_the_rules_of_windows() {
        let from = [PathBuf::from(r"C:\a\x.txt")];
        let can = |to: &str, ctrl, shift| copies(&from, Path::new(to), ctrl, shift);
        assert_eq!(can(r"C:\b", false, false), Some(false));
        assert_eq!(can(r"D:\b", false, false), Some(true));
        assert_eq!(can(r"D:\b", false, true), Some(false));
        assert_eq!(can(r"C:\b", true, false), Some(true));
        assert_eq!(can(r"c:\A", false, false), None);
        assert_eq!(can(r"C:\a", true, false), Some(true));
        let dir = [PathBuf::from(r"C:\a")];
        assert_eq!(copies(&dir, Path::new(r"C:\A\dentro"), true, false), None);
        assert_eq!(copies(&dir, Path::new(r"C:\ab"), false, false), Some(false));
    }

    #[test]
    fn only_what_was_asked_can_be_undone() {
        let p = |t: &str| PathBuf::from(t);
        let act = Act::Move(vec![p(r"C:\a")], p(r"D:\"));
        let pairs = asked(&act, vec![(p(r"C:\a\x"), p(r"D:\a\x")), (p(r"C:\a"), p(r"D:\a"))]);
        assert_eq!(undo_of(&act, &pairs), Some(Undo::Back(vec![(p(r"D:\a"), p(r"C:\a"))])));
        assert_eq!(undo_of(&act, &[]), None);
        assert_eq!(undo_of(&Act::Erase(vec![p("x")]), &pairs), None);
    }

    /// Con Windows de verdad, en una carpeta temporal propia. Pasa un archivo por la papelera y
    /// lo devuelve.
    #[test]
    #[ignore]
    fn windows_moves_copies_deletes_and_takes_it_back() {
        unsafe { OleInitialize(None).unwrap() };
        let dir = std::env::temp_dir().join(format!("bt-ops-{}", std::process::id()));
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let x = a.join("prueba ñ.txt");
        std::fs::write(&x, "uno").unwrap();
        let run = |act| go(HWND::default(), act, false, true);
        let back = |r: Report| run(Act::Undo(r.undo.unwrap()));

        let r = run(Act::Move(vec![x.clone()], b.clone()));
        assert!(!r.failed && b.join("prueba ñ.txt").exists() && !x.exists());
        back(r);
        assert!(x.exists());

        let r = run(Act::Copy(vec![x.clone()], a.clone()));
        assert_eq!(std::fs::read_dir(&a).unwrap().count(), 2, "{:?}", r.made);
        back(r);
        assert!(x.exists() && std::fs::read_dir(&a).unwrap().count() == 1);

        let r = run(Act::Rename(x.clone(), "otro.txt".into()));
        assert!(a.join("otro.txt").exists());
        back(r);
        assert!(x.exists());

        let r = run(Act::Recycle(vec![x.clone()]));
        assert!(!x.exists() && r.undo.is_some(), "{:?}", r.undo);
        let bin = match r.undo.clone() {
            Some(Undo::Restore(p)) => p[0].0.clone(),
            u => panic!("{u:?}"),
        };
        back(r);
        assert_eq!(std::fs::read_to_string(&x).unwrap(), "uno");
        assert!(!bin.exists() && !bin.with_file_name(bin.file_name().unwrap().to_string_lossy().replace("$R", "$I")).exists());

        run(Act::Erase(vec![x.clone()]));
        assert!(!x.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
