//! Explorador de archivos: `BetterTask.exe --archivos [carpeta]`.
//!
//! Va siempre en un proceso aparte, para que la barra no cargue nada suyo y un fallo aquí no
//! la afecte. No pasa por el candado de la barra, ni por el vigilante, ni toca la original.

mod app;
mod drag;
mod edit;
mod files;
mod grid;
mod icons;
mod ops;
mod order;
mod prefs;
pub mod shell;
mod view;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::HSTRING;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::Shell::{FOLDERID_Documents, FOLDERID_Downloads, SetCurrentProcessExplicitAppUserModelID};

/// Identidad propia: para Windows es otra aplicación, no la barra.
pub const ID: &str = "BetterTask.Archivos";
/// Clase de sus ventanas; por ella las reconoce la barra.
pub const CLASS_NAME: &str = "BetterTaskArchivos";

/// Ya hay una ventana nuestra a la vista.
static SHOWN: AtomicBool = AtomicBool::new(false);

/// No se ha podido abrir: que al menos salga el de Windows. Antes se suelta Win+E, para que no
/// vuelva a llamarnos.
fn give_up() {
    if cfg!(not(feature = "prueba")) && !SHOWN.swap(true, Ordering::Relaxed) {
        crate::sistema::wine::remove();
        let _ = Command::new("explorer.exe").arg("shell:MyComputerFolder").spawn();
    }
}

/// `args` es lo que sigue a `--archivos`: una carpeta o nada, que es Inicio. Con
/// `--buscar texto` abre Inicio buscando ese texto.
/// Para probar sin enseñar nada: `--foto archivo.bmp [carpeta]`.
pub fn run(args: impl Iterator<Item = OsString>) {
    std::panic::set_hook(Box::new(|info| {
        prefs::log(&format!("fallo: {info}"));
        give_up();
    }));
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(ID));
        let _ = OleInitialize(None);
    }
    let mut args = args.map(PathBuf::from).peekable();
    let photo = if args.next_if(|a| a.as_os_str() == "--foto").is_some() { args.next() } else { None };
    // Lo que se escribió en Inicio: se busca en las carpetas de Inicio
    let find = if args.next_if(|a| a.as_os_str() == "--buscar").is_some() { args.next() } else { None };
    let find = find.map(|f| f.to_string_lossy().trim().to_string()).filter(|f| !f.is_empty());
    let open = args.next().and_then(place).filter(|p| p.is_dir() || shell::server(p));
    if let Err(e) = app::run(open, photo, find) {
        prefs::log(&format!("error: {e}"));
        give_up();
        std::process::exit(1);
    }
}

/// Nombres cortos de dos carpetas del usuario, o la ruta tal cual.
fn place(path: PathBuf) -> Option<PathBuf> {
    match path.to_str() {
        Some("shell:Personal") => shell::known(&FOLDERID_Documents),
        Some("shell:Downloads") => shell::known(&FOLDERID_Downloads),
        _ => Some(path),
    }
}