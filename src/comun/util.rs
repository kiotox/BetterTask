use std::io::Write;
use std::path::PathBuf;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Convierte un búfer UTF-16 terminado en cero.
pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Copia una cadena reservada por COM y la libera.
pub unsafe fn take_pwstr(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const _));
    s
}

pub fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Identidad de un proceso de la Tienda. Los demás no tienen.
pub fn process_aumid(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut id = [0u16; 256];
        let mut len = id.len() as u32;
        let found = GetApplicationUserModelId(process, &mut len, Some(PWSTR(id.as_mut_ptr()))).is_ok();
        let _ = CloseHandle(process);
        found.then(|| from_wide(&id))
    }
}

pub fn reg_dword(key: &str, name: &str) -> Option<u32> {
    let (key, name) = (wide(key), wide(name));
    let mut value = 0u32;
    let mut size = 4u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        )
        .is_ok()
        .then_some(value)
    }
}

pub fn reg_binary(key: &str, name: &str) -> Vec<u8> {
    let (key, name) = (wide(key), wide(name));
    let (key, name) = (PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()));
    let mut size = 0u32;
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_BINARY, None, None, Some(&mut size)).is_err() {
            return Vec::new();
        }
        let mut data = vec![0u8; size as usize];
        let read = RegGetValueW(
            HKEY_CURRENT_USER, key, name, RRF_RT_REG_BINARY, None, Some(data.as_mut_ptr() as *mut _), Some(&mut size),
        );
        if read.is_err() {
            return Vec::new();
        }
        data.truncate(size as usize);
        data
    }
}

/// Texto del registro; vacío si no está.
pub fn reg_string(key: &str, name: &str) -> String {
    let (key, name) = (wide(key), wide(name));
    let mut buf = [0u16; 1024];
    let mut size = size_of_val(&buf) as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_SZ, None,
            Some(buf.as_mut_ptr() as *mut _), Some(&mut size),
        )
    };
    if read.is_ok() { from_wide(&buf) } else { String::new() }
}

/// Rutas completas de las subclaves de una clave.
pub fn reg_children(key: &str) -> Vec<String> {
    let path = wide(key);
    let mut found = Vec::new();
    unsafe {
        let mut open = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), None, KEY_READ, &mut open).is_err() {
            return found;
        }
        loop {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            let next = found.len() as u32;
            if RegEnumKeyExW(open, next, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None).is_err() {
                break;
            }
            found.push(format!(r"{key}\{}", from_wide(&name)));
        }
        let _ = RegCloseKey(open);
    }
    found
}

/// Archivo situado junto al ejecutable.
pub fn beside_exe(name: &str) -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name(name))
}

/// Solo se escribe cuando algo va mal.
pub fn log(line: &str) {
    if let Some(path) = beside_exe("BetterTask.log") {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{line}");
        }
    }
}
