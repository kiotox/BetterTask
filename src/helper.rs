//! Ayudante: este mismo programa, lanzado un instante para preguntar algo al shell.
//!
//! El shell de Windows se queda con varios MB de cachés y librerías en el proceso que lo
//! usa, y no hay forma de que los devuelva. Aquí los paga un proceso que escribe la
//! respuesta por una tubería y termina.

use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Respuesta del ayudante, o `None` si algo ha ido mal con él.
pub fn ask(args: &[String]) -> Option<Vec<u8>> {
    let mut child = Command::new(std::env::current_exe().ok()?)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    let read = child.stdout.take()?.read_to_end(&mut bytes);
    let done = child.wait().is_ok_and(|s| s.success());
    (read.is_ok() && done).then_some(bytes)
}

pub fn answer(bytes: &[u8]) {
    let _ = std::io::stdout().write_all(bytes);
}