//! Qué pantallas hay, cómo se llaman y en cuáles va la barra.

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

use crate::comun::util::from_wide;

#[derive(Clone)]
pub struct Screen {
    pub monitor: HMONITOR,
    pub area: RECT,
    pub scale: f32,
    /// Identificador del aparato, que no cambia al enchufar y desenchufar.
    pub key: String,
    pub primary: bool,
}

pub fn monitors() -> Vec<Screen> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
        const PRIMARY: u32 = 1;
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(m, &mut info.monitorInfo).as_bool() {
            let (mut x, mut y) = (96, 96);
            let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y);
            // El número de pantalla cambia al enchufar y desenchufar; el identificador del aparato, no
            let mut device = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
            const INTERFACE_NAME: u32 = 1;
            let name = PCWSTR(info.szDevice.as_ptr());
            let known = EnumDisplayDevicesW(name, 0, &mut device, INTERFACE_NAME).as_bool() && device.DeviceID[0] != 0;
            (*(lp.0 as *mut Vec<Screen>)).push(Screen {
                monitor: m,
                area: info.monitorInfo.rcMonitor,
                scale: x as f32 / 96.0,
                key: if known { from_wide(&device.DeviceID) } else { from_wide(&info.szDevice) },
                primary: info.monitorInfo.dwFlags & PRIMARY != 0,
            });
        }
        true.into()
    }
    let mut list: Vec<Screen> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

/// En cuáles va la barra: en todas si no se ha elegido ninguna. Si la elegida no está
/// enchufada, en la principal, y vuelve sola cuando aparece.
pub fn choose(every: &[(&str, bool)], wanted: &str) -> Vec<usize> {
    if wanted.is_empty() {
        return (0..every.len()).collect();
    }
    let known = every.iter().position(|s| s.0.eq_ignore_ascii_case(wanted));
    let main = || every.iter().position(|s| s.1).or((!every.is_empty()).then_some(0));
    known.or_else(main).into_iter().collect()
}

/// Nombre de cada pantalla para el menú, con la principal señalada.
pub fn names(every: &[Screen]) -> Vec<String> {
    let known = unsafe { friendly() };
    let raw: Vec<String> = every
        .iter()
        .map(|s| {
            let name = known.iter().find(|k| k.0.eq_ignore_ascii_case(&s.key)).map(|k| k.1.clone());
            name.filter(|n| !n.is_empty()).unwrap_or_else(|| "Pantalla".into())
        })
        .collect();
    let lefts: Vec<(i32, i32)> = every.iter().map(|s| (s.area.left, s.area.top)).collect();
    label(&raw, &lefts)
        .into_iter()
        .zip(every)
        .map(|(name, s)| if s.primary { format!("{name} (principal)") } else { name })
        .collect()
}

/// Dos iguales se distinguen por su sitio, contando desde la izquierda.
fn label(names: &[String], at: &[(i32, i32)]) -> Vec<String> {
    names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let twins = || (0..names.len()).filter(|j| names[*j] == *name);
            if twins().count() < 2 {
                return name.clone();
            }
            format!("{name}, {}.ª por la izquierda", twins().filter(|j| at[*j] < at[i]).count() + 1)
        })
        .collect()
}

/// Identificador y nombre comercial de los monitores encendidos.
unsafe fn friendly() -> Vec<(String, String)> {
    let (mut paths, mut modes) = (0, 0);
    if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes).is_err() {
        return Vec::new();
    }
    let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
    let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
    if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, path.as_mut_ptr(), &mut modes, mode.as_mut_ptr(), None).is_err() {
        return Vec::new();
    }
    path.truncate(paths as usize);
    path.iter()
        .filter_map(|p| {
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
            target.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            target.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
            (target.header.adapterId, target.header.id) = (p.targetInfo.adapterId, p.targetInfo.id);
            let done = DisplayConfigGetDeviceInfo(&mut target as *mut _ as *mut _) == 0;
            done.then(|| (from_wide(&target.monitorDevicePath), from_wide(&target.monitorFriendlyDeviceName)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_goes_where_it_was_asked_to() {
        let two = [("A", false), ("B", true)];
        assert_eq!(choose(&two, ""), [0, 1]);
        assert_eq!((choose(&two, "a"), choose(&two, "B")), (vec![0], vec![1]));
        // Desenchufada: la principal, y al volver, otra vez la elegida
        assert_eq!(choose(&two, "C"), [1]);
        assert_eq!(choose(&[("B", true), ("C", false)], "C"), [1]);
        assert_eq!((choose(&[("X", false)], "C"), choose(&[], "C")), (vec![0], vec![]));
    }

    #[test]
    fn twin_screens_can_be_told_apart() {
        let names = ["LG", "Dell", "LG"].map(String::from);
        let labels = label(&names, &[(1920, 0), (3840, 0), (0, 0)]);
        assert_eq!(labels, ["LG, 2.ª por la izquierda", "Dell", "LG, 1.ª por la izquierda"]);
    }
}
