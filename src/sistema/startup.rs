//! Abrir la barra al iniciar sesión: un valor en la clave Run del usuario y una tarea programada.
//!
//! Windows tarda en atender la clave Run, y la recorre en orden: hasta entonces se ve su barra.
//! La tarea sale nada más iniciar sesión. El valor manda: sin él, la tarea no abre nada.

use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use windows::core::PCWSTR;
use windows::Win32::System::Registry::*;

use crate::comun::util::{self, reg_binary, reg_string, wide};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Donde Windows apunta lo que se ha desactivado en el Administrador de tareas.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const NAME: &str = "BetterTask";
/// Con lo que la tarea abre este programa.
pub const BY_TASK: &str = "--inicio";

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

/// Estado real: está escrito y Windows no lo tiene desactivado.
pub fn enabled() -> bool {
    !reg_string(RUN, NAME).is_empty() && !disabled(&reg_binary(APPROVED, NAME))
}

/// El primer byte es impar cuando está desactivado.
fn disabled(approved: &[u8]) -> bool {
    approved.first().is_some_and(|b| b & 1 == 1)
}

fn command(exe: &str) -> String {
    format!("\"{exe}\"")
}

pub fn set(on: bool) {
    if let Ok(exe) = std::env::current_exe() {
        set_for(&exe, on);
    }
}

/// El programa que abre ahora; nada si no hay ninguno.
pub fn target() -> Option<PathBuf> {
    let command = reg_string(RUN, NAME);
    let exe = command.strip_prefix('"').and_then(|c| c.split('"').next()).unwrap_or(&command);
    (!exe.is_empty()).then(|| exe.into())
}

/// Lo mismo para otro `.exe`: el instalador lo pide para el que acaba de copiar.
pub fn set_for(exe: &Path, on: bool) {
    if !on {
        delete(RUN);
        schedule(&["/delete", "/f"]);
        return;
    }
    write(RUN, &command(&exe.to_string_lossy()));
    let file = std::env::temp_dir().join("BetterTask-tarea.xml");
    if write_task(exe, &file).is_err() || !schedule(&["/create", "/f", "/xml", &file.to_string_lossy()]) {
        util::log("no se ha podido crear la tarea de inicio: queda la clave Run, que tarda más");
    }
    let _ = std::fs::remove_file(&file);
    // Pedirlo en la configuración también deshace la desactivación de Windows
    if disabled(&reg_binary(APPROVED, NAME)) {
        delete(APPROVED);
    }
}

/// La ha abierto la tarea: abre la barra aparte y termina, así pararla no se la lleva.
pub fn by_task() {
    if !enabled() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let open = |flags| Command::new(&exe).creation_flags(flags).spawn();
    if let Err(e) = open(CREATE_BREAKAWAY_FROM_JOB).or_else(|_| open(0)) {
        util::log(&format!("la tarea de inicio no ha podido abrir la barra: {e}"));
    }
}

fn schedule(args: &[&str]) -> bool {
    Command::new("schtasks.exe")
        .args(args)
        .args(["/tn", NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Escribe la definición de la tarea, para ese programa y este usuario.
pub fn write_task(exe: &Path, to: &Path) -> io::Result<()> {
    let name = |key| std::env::var(key).map_err(io::Error::other);
    let user = format!(r"{}\{}", name("USERDOMAIN")?, name("USERNAME")?);
    let text = task(exe, &user);
    std::fs::write(to, [0xFEFF].into_iter().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect::<Vec<u8>>())
}

/// Lo que no se dice aquí tiene valores que no sirven: prioridad baja, parar a los tres días o
/// no salir con batería.
fn task(exe: &Path, user: &str) -> String {
    let safe = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let user = safe(user);
    let folder = safe(&exe.parent().unwrap_or(exe).to_string_lossy());
    let exe = safe(&command(&exe.to_string_lossy()));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Abre la barra de tareas BetterTask al iniciar sesión. Se quita con «Iniciar con Windows», en la configuración de BetterTask.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec><Command>{exe}</Command><Arguments>{BY_TASK}</Arguments><WorkingDirectory>{folder}</WorkingDirectory></Exec>
  </Actions>
</Task>
"#
    )
}

fn write(key: &str, value: &str) {
    let (key, name, value) = (wide(key), wide(NAME), wide(value));
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), REG_SZ.0,
            Some(value.as_ptr() as *const _), (value.len() * 2) as u32,
        );
    }
}

fn delete(key: &str) {
    let (key, name) = (wide(key), wide(NAME));
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_marks_disabled_entries_with_an_odd_byte() {
        assert!(!disabled(&[]) && !disabled(&[2, 0, 0]) && !disabled(&[6]));
        assert!(disabled(&[3, 0, 0, 0, 9]) && disabled(&[7]));
    }

    #[test]
    fn the_task_opens_this_program_for_this_user() {
        let text = task(Path::new(r"C:\a & b\BetterTask.exe"), r"PC\ana");
        assert!(text.contains("<Command>\"C:\\a &amp; b\\BetterTask.exe\"</Command><Arguments>--inicio</Arguments>"));
        assert!(text.contains(r"<WorkingDirectory>C:\a &amp; b</WorkingDirectory>"));
        assert_eq!(text.matches(r"<UserId>PC\ana</UserId>").count(), 2);
        assert!(text.contains("LeastPrivilege") && text.contains("PT0S") && text.contains("<Priority>5<"));
    }

    #[test]
    fn the_value_is_written_whole_and_removed() {
        // En una clave propia: las pruebas no tocan el inicio de Windows
        let key = r"Software\BetterTask-prueba";
        let value = command(r"C:\una carpeta\BetterTask.exe");
        write(key, &value);
        assert_eq!(reg_string(key, NAME), "\"C:\\una carpeta\\BetterTask.exe\"");
        delete(key);
        assert_eq!(reg_string(key, NAME), "");
        let key = wide(key);
        unsafe {
            let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()));
        }
    }
}
