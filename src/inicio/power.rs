//! Bloquear, suspender, cerrar sesión, reiniciar y apagar, y el nombre del usuario.

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, LUID};
use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameDisplay};
use windows::Win32::Security::*;
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::*;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::comun::util::from_wide;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Power {
    Lock,
    Sleep,
    SignOut,
    Restart,
    Off,
}

pub const ALL: [Power; 5] = [Power::Lock, Power::Sleep, Power::SignOut, Power::Restart, Power::Off];

impl Power {
    pub fn name(self) -> &'static str {
        match self {
            Self::Lock => "Bloquear",
            Self::Sleep => "Suspender",
            Self::SignOut => "Cerrar sesión",
            Self::Restart => "Reiniciar",
            Self::Off => "Apagar",
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Self::Lock => "\u{E72E}",
            Self::Sleep => "\u{E708}",
            Self::SignOut => "\u{F3B1}",
            Self::Restart => "\u{E72C}",
            Self::Off => "\u{E7E8}",
        }
    }

    /// Todo menos bloquear pide una segunda pulsación.
    pub fn asks(self) -> bool {
        self != Self::Lock
    }

    pub fn run(self) {
        // La versión de prueba nunca lo hace de verdad
        if cfg!(feature = "prueba") {
            return;
        }
        unsafe {
            let why = SHTDN_REASON_FLAG_PLANNED;
            match self {
                Self::Lock => {
                    let _ = LockWorkStation();
                }
                // No vuelve hasta que el equipo despierta
                Self::Sleep => {
                    std::thread::spawn(|| {
                        allow();
                        let _ = SetSuspendState(false, false, false);
                    });
                }
                // Sin forzar: las aplicaciones con algo sin guardar pueden avisar
                Self::SignOut => {
                    let _ = ExitWindowsEx(EWX_LOGOFF, why);
                }
                Self::Restart => {
                    allow();
                    let _ = ExitWindowsEx(EWX_REBOOT, why);
                }
                Self::Off => {
                    allow();
                    let _ = ExitWindowsEx(EWX_SHUTDOWN | EWX_POWEROFF | EWX_HYBRID_SHUTDOWN, why);
                }
            }
        }
    }
}

/// Cualquier usuario puede apagar, pero hay que pedir el permiso expresamente.
unsafe fn allow() {
    let mut token = HANDLE::default();
    if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).is_err() {
        return;
    }
    let mut id = LUID::default();
    if LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut id).is_ok() {
        let wanted = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES { Luid: id, Attributes: SE_PRIVILEGE_ENABLED }],
        };
        let _ = AdjustTokenPrivileges(token, false, Some(&wanted), 0, None, None);
    }
    let _ = CloseHandle(token);
}

/// Nombre completo o, si no lo tiene, el de la cuenta.
pub fn user_name() -> String {
    if let Some(name) = cfg!(feature = "prueba").then(|| std::env::var("BETTERTASK_NOMBRE").ok()).flatten() {
        return name;
    }
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    let known = unsafe { GetUserNameExW(NameDisplay, Some(PWSTR(buf.as_mut_ptr())), &mut len) };
    let name = if known { from_wide(&buf) } else { String::new() };
    if name.is_empty() { std::env::var("USERNAME").unwrap_or_default() } else { name }
}
