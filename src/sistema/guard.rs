//! El vigilante: un segundo proceso, dormido todo el tiempo, que espera a que la barra termine.
//!
//! Si ha salido como siempre, devuelve la barra de Windows. Si la han cerrado a la fuerza o ha
//! fallado, la vuelve a abrir; y si falla varias veces seguidas, lo deja y devuelve la de Windows.
//! La barra, a su vez, repone al vigilante si es él quien falta.
//!
//! El Administrador de tareas junta un proceso con los que ha abierto y los finaliza a la vez.
//! Por eso ninguno de los dos abre al otro directamente: lo hace un tercero que termina
//! enseguida. El vigilante es una copia del programa con su propio nombre, para reconocerlo.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};

use crate::sistema::{startup, taskbar, wine};
use crate::comun::util;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const BAR: &str = "BetterTask.exe";
pub const GUARD: &str = "BetterTask-vigilante.exe";

/// La barra ha salido porque se ha pedido.
pub const DONE: i32 = 0;
pub const FAILED: i32 = 2;
/// Ya había otra abierta, que tiene su propio vigilante.
pub const ANOTHER: i32 = 3;

/// Si dura menos que esto, cuenta como otro fallo seguido.
const STEADY: Duration = Duration::from_secs(60);
const TRIES: u32 = 3;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Next {
    /// Volver a abrirla. Lleva cuántas veces seguidas van.
    Reopen(u32),
    /// Devolver la barra de Windows y terminar.
    Restore,
    /// Terminar sin tocar nada.
    Leave,
}

/// `code` es con lo que ha terminado la barra; nada si no se ha podido saber.
fn next(code: Option<u32>, lasted: Duration, tries: u32) -> Next {
    match code {
        // Los han cerrado a los dos casi a la vez y este vigilante ha llegado tarde a verlo
        None if tries == 0 => Next::Reopen(1),
        None => Next::Restore,
        Some(c) if c == DONE as u32 => Next::Restore,
        Some(c) if c == ANOTHER as u32 => Next::Leave,
        Some(_) if lasted >= STEADY => Next::Reopen(1),
        Some(_) if tries < TRIES => Next::Reopen(tries + 1),
        Some(_) => Next::Restore,
    }
}

fn open(pid: u32) -> Option<HANDLE> {
    unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()
}

/// Espera a que termine y dice con qué código.
fn wait(process: HANDLE) -> Option<u32> {
    let mut code = 0;
    unsafe {
        WaitForSingleObject(process, INFINITE);
        let known = GetExitCodeProcess(process, &mut code);
        let _ = CloseHandle(process);
        known.ok().map(|_| code)
    }
}

/// El proceso vigilante.
pub fn run(mut pid: u32) {
    let mut tries = 0;
    let off = loop {
        let born = Instant::now();
        let code = open(pid).and_then(wait);
        // Al apagar o cerrar la sesión se van todos: no hay nada que reabrir
        let leaving = unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0;
        match next(code, born.elapsed(), tries) {
            Next::Reopen(n) if !leaving => {
                tries = n;
                // La de Windows sigue oculta y así se queda: no hay parpadeo entre una y otra
                let bar = std::env::current_exe().map(|e| e.with_file_name(BAR));
                match bar.ok().and_then(|exe| detached(&exe, &["--vigilada", &std::process::id().to_string()])) {
                    Some(new) => pid = new,
                    None => {
                        wine::release();
                        break leaving;
                    }
                }
            }
            Next::Leave => return,
            Next::Restore if code != Some(DONE as u32) => {
                util::log("la barra se ha cerrado varias veces seguidas: vuelve la de Windows");
                // Sin barra nadie atendería Win+E
                wine::release();
                break leaving;
            }
            _ => break leaving,
        }
    };
    // Sin arrancar con Windows, la próxima sesión no habría quien atendiera Win+E
    if !startup::enabled() {
        wine::release();
    }
    taskbar::restore();
    // Si lo habíamos quitado al Explorador, Win+E no puede quedarse sin nadie que lo atienda
    if !off {
        wine::keep();
    }
}

/// Deja un vigilante solo para atender Win+E, sin barra. `program` es uno que sepa hacerlo, y
/// se copia en `folder`. Falso si no se ha podido abrir.
pub fn hold(program: &Path, folder: &Path) -> bool {
    let named = folder.join(GUARD);
    // Se escribe lo leído, sin la marca de «bajado de internet»
    let current = std::fs::read(program).is_ok_and(|new| {
        std::fs::read(&named).is_ok_and(|old| old == new)
            || std::fs::create_dir_all(folder).and_then(|_| std::fs::write(&named, &new)).is_ok()
    });
    detached(if current { &named } else { program }, &["--atajo"]).is_some()
}

/// Abre el vigilante de esta barra. Devuelve su identificador.
fn start() -> Option<u32> {
    let exe = std::env::current_exe().ok()?;
    let me = std::process::id().to_string();
    let named = copy(&exe);
    detached(named.as_deref().unwrap_or(&exe), &["--guard", &me])
}

/// La copia con nombre propio, al día. Si no se puede escribir, vale el mismo programa.
fn copy(exe: &Path) -> Option<PathBuf> {
    let to = exe.with_file_name(GUARD);
    let same = || Some(std::fs::read(exe).ok()? == std::fs::read(&to).ok()?);
    if same() != Some(true) {
        std::fs::copy(exe, &to).ok()?;
    }
    Some(to)
}

/// Asegura que hay vigilante, `known` si ya lo hay, y lo repone mientras viva la barra.
pub fn keep(known: Option<u32>) -> bool {
    let Some(first) = known.and_then(open).or_else(|| start().and_then(open)) else { return false };
    let first = first.0 as isize;
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(move || {
            let mut guard = HANDLE(first as *mut _);
            loop {
                wait(guard);
                // Sin esperar: si los están cerrando a los dos, a esta le queda un instante
                loop {
                    if let Some(new) = start().and_then(open) {
                        guard = new;
                        break;
                    }
                    std::thread::sleep(STEADY);
                }
            }
        })
        .is_ok()
}

/// Abre un programa que no queda como hijo de este. Devuelve su identificador.
pub fn detached(exe: &Path, args: &[&str]) -> Option<u32> {
    let done = Command::new(std::env::current_exe().ok()?)
        .arg("--abrir")
        .arg(exe)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .ok()?;
    done.code().map(|c| c as u32).filter(|c| *c != 0)
}

/// El tercero: abre lo que se le dice y termina, con el identificador como resultado.
pub fn launch(args: &[String]) -> i32 {
    let Some((exe, rest)) = args.split_first() else { return 0 };
    Command::new(exe).args(rest).creation_flags(CREATE_NO_WINDOW).spawn().map_or(0, |c| c.id() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(3_600);
    const SHORT: Duration = Duration::from_secs(2);

    #[test]
    fn a_normal_exit_gives_windows_its_bar_back() {
        assert_eq!(next(Some(DONE as u32), LONG, 0), Next::Restore);
        assert_eq!(next(Some(DONE as u32), SHORT, 2), Next::Restore);
        assert_eq!(next(Some(ANOTHER as u32), SHORT, 1), Next::Leave);
        assert_eq!([next(None, SHORT, 0), next(None, SHORT, 1)], [Next::Reopen(1), Next::Restore]);
    }

    #[test]
    fn a_forced_one_reopens_it_a_few_times() {
        // El Administrador de tareas termina con 1; un fallo del programa, con otros
        for code in [1, 0xC000_0005, FAILED as u32] {
            assert_eq!(next(Some(code), LONG, 0), Next::Reopen(1));
            assert_eq!(next(Some(code), SHORT, 1), Next::Reopen(2));
            assert_eq!(next(Some(code), SHORT, TRIES), Next::Restore);
            // Si había aguantado un rato, se empieza a contar de nuevo
            assert_eq!(next(Some(code), LONG, TRIES), Next::Reopen(1));
        }
    }
}
