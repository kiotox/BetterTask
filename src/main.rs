#![windows_subsystem = "windows"]

mod ajustes;
mod archivos;
mod barra;
mod comun;
mod inicio;
mod paneles;
mod sistema;

use std::time::Duration;

use windows::core::w;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, LPARAM, WPARAM,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE};

use barra::{app, winlist};
use comun::{icons, util};
use inicio::catalog;
use paneles::notices;
use sistema::{guard, instalador, startup, taskbar};

fn main() {
    // También para el vigilante: al devolver el espacio de trabajo usa píxeles reales.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    // Antes de leer nada como texto: una ruta puede no serlo
    let mut raw = std::env::args_os().skip(1);
    if raw.next().is_some_and(|a| a == "--archivos") {
        return archivos::run(raw);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--guard") => {
            if let Some(pid) = args.get(1).and_then(|p| p.parse().ok()) {
                guard::run(pid);
            }
        }
        Some("--atajo") => sistema::wine::keep(),
        Some("--abrir") => std::process::exit(guard::launch(&args[1..])),
        Some(ask @ ("--icons" | "--links" | "--catalog" | "--acceso" | "--elegir")) => {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            match ask {
                "--icons" => icons::serve(&args[1..]),
                "--links" => winlist::serve_links(),
                "--acceso" => winlist::serve_files(&args[1..]),
                "--elegir" => winlist::serve_choice(),
                _ => catalog::serve(&args[1..]),
            }
        }
        Some(ajustes::OPEN) => ajustes::run(),
        Some("--avisos") => notices::serve(&args[1..]),
        Some("--restore") => taskbar::restore(),
        Some("--quit") => quit_running(),
        Some(startup::BY_TASK) => startup::by_task(),
        // Solo la escribe, para poder crearla desde fuera
        Some("--tarea") => {
            let written = args.get(1).is_some_and(|to| std::env::current_exe().and_then(|exe| startup::write_task(&exe, to.as_ref())).is_ok());
            std::process::exit(if written { guard::DONE } else { guard::FAILED });
        }
        Some("--instalar") => std::process::exit(instalador::install(&args[1..])),
        Some("--desinstalar") => std::process::exit(instalador::uninstall(&args[1..])),
        // El instalador es este mismo programa con otro nombre
        None if instalador::named() => std::process::exit(instalador::install(&[])),
        // La ha vuelto a abrir su vigilante, que sigue ahí
        Some("--vigilada") => std::process::exit(run(args.get(1).and_then(|p| p.parse().ok()))),
        _ => std::process::exit(run(None)),
    }
}

fn quit_running() {
    unsafe {
        if let Ok(hwnd) = FindWindowW(app::CONTROLLER_CLASS, None) {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Devuelve cómo ha terminado, que es lo que mira el vigilante.
fn run(guarded: Option<u32>) -> i32 {
    unsafe {
        // El manejador se deja abierto a propósito: vive lo que viva el proceso.
        let mutex = CreateMutexW(None, false, w!("BetterTask-instance"));
        if cfg!(not(feature = "prueba")) && (mutex.is_err() || GetLastError() == ERROR_ALREADY_EXISTS) {
            return guard::ANOTHER;
        }
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    if cfg!(not(feature = "prueba")) {
        old_name::retire();
        old_name::bring_settings();
    }

    std::panic::set_hook(Box::new(|info| {
        taskbar::restore();
        util::log(&format!("fallo: {info}"));
    }));

    // Al encender el PC se puede llegar antes que la barra original. Sin ella no se toca
    // nada: ocultaríamos algo a medio crear y no habría a qué volver.
    if !taskbar::wait_for_explorer(Duration::from_secs(90), guarded.is_some()) {
        util::log("la barra original no ha aparecido: no se abre la nuestra");
        return guard::DONE;
    }

    // Sin vigilante no se oculta nada: es lo que garantiza la recuperación.
    if !guard::keep(guarded) {
        util::log("no se pudo iniciar el vigilante");
        taskbar::restore();
        return guard::FAILED;
    }
    // Antes de preparar la nuestra: al iniciar sesión la original se vería todo ese rato
    taskbar::hide_all();
    let end = app::run();
    if let Err(e) = &end {
        util::log(&format!("error: {e}"));
    }
    taskbar::restore();
    if end.is_ok() { guard::DONE } else { guard::FAILED }
}

/// Hasta la 0.7.0 se llamaba iota-taskbar.
mod old_name {
    use super::*;

    const FILES: [&str; 3] = ["ini", "orden", "posiciones"];

    /// Pide a una barra de entonces que se cierre como siempre, y no deja abrir otra: comparten
    /// el candado con el que cada una sabía si ya había una abierta.
    pub fn retire() {
        unsafe {
            if let Ok(hwnd) = FindWindowW(w!("IotaTaskbarController"), None) {
                let mut pid = 0;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                let process = OpenProcess(PROCESS_SYNCHRONIZE, false, pid);
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                if let Ok(process) = process {
                    WaitForSingleObject(process, 10_000);
                    let _ = CloseHandle(process);
                }
                // Su vigilante aún tiene que devolver la barra original
                std::thread::sleep(Duration::from_millis(500));
            }
            let _ = CreateMutexW(None, false, w!("iota-taskbar-instance"));
        }
    }

    /// Las opciones, el orden y los sitios elegidos entonces.
    pub fn bring_settings() {
        for kind in FILES {
            let (Some(old), Some(new)) = (util::beside_exe(&format!("iota-taskbar.{kind}")), util::beside_exe(&format!("BetterTask.{kind}"))) else {
                continue;
            };
            if old.exists() && !new.exists() {
                let _ = std::fs::copy(old, new);
            }
        }
    }
}
