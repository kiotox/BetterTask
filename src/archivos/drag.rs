//! Arrastrar y el portapapeles de archivos, con lo mismo que usa el resto de programas.
//!
//! Los archivos normales los movemos nosotros, para poder deshacerlo. Lo demás (algo de dentro
//! de un .zip, un adjunto, o arrastrar con el botón derecho) se le pasa a la carpeta de Windows.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use windows::core::{implement, Interface, Ref, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::{GetClipboardSequenceNumber, RegisterClipboardFormatW};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::{MK_CONTROL, MK_RBUTTON, MK_SHIFT, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::*;

use super::{app, ops, shell};

/// Con Alt apretada; no está en los nombres que da Windows.
const MK_ALT: u32 = 0x20;

fn format(cf: u16) -> FORMATETC {
    FORMATETC { cfFormat: cf, dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32, ..Default::default() }
}

/// Rutas que trae, si son archivos de verdad.
fn files(data: &IDataObject) -> Vec<PathBuf> {
    unsafe {
        let Ok(mut medium) = data.GetData(&format(CF_HDROP.0)) else { return Vec::new() };
        let drop = HDROP(medium.u.hGlobal.0);
        let out = (0..DragQueryFileW(drop, u32::MAX, None))
            .map(|i| {
                let mut name = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
                let n = DragQueryFileW(drop, i, Some(&mut name)) as usize;
                String::from_utf16_lossy(&name[..n]).into()
            })
            .collect();
        ReleaseStgMedium(&mut medium);
        out
    }
}

unsafe fn put(data: &IDataObject, name: PCWSTR, bytes: &[u8]) -> Result<()> {
    let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
    let to = GlobalLock(memory) as *mut u8;
    if to.is_null() {
        return Err(windows::core::Error::from_thread());
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), to, bytes.len());
    let _ = GlobalUnlock(memory);
    let medium = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: memory }, pUnkForRelease: Default::default() };
    data.SetData(&format(RegisterClipboardFormatW(name) as u16), &medium, true)
}

unsafe fn number(data: &IDataObject, name: PCWSTR) -> Option<u32> {
    let mut medium = data.GetData(&format(RegisterClipboardFormatW(name) as u16)).ok()?;
    let memory = medium.u.hGlobal;
    let from = GlobalLock(memory) as *const u32;
    let n = (!from.is_null() && GlobalSize(memory) >= 4).then(|| from.read_unaligned());
    let _ = GlobalUnlock(memory);
    ReleaseStgMedium(&mut medium);
    n
}

// ---- Portapapeles

/// En las pruebas la ventana no toca el portapapeles de la persona: usa este.
#[cfg(all(feature = "prueba", not(test)))]
static PRETEND: std::sync::Mutex<Option<Clip>> = std::sync::Mutex::new(None);

pub fn to_clipboard(paths: &[PathBuf], cut: bool) -> Result<()> {
    #[cfg(all(feature = "prueba", not(test)))]
    if let Ok(mut p) = PRETEND.lock() {
        let number = p.as_ref().map_or(1, |c| c.number + 1);
        *p = Some(Clip { paths: paths.into(), cut, any: true, number });
        return Ok(());
    }
    unsafe {
        let data = shell::data(paths)?;
        let how = if cut { DROPEFFECT_MOVE } else { DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_LINK.0) };
        put(&data, CFSTR_PREFERREDDROPEFFECT, &how.0.to_le_bytes())?;
        OleSetClipboard(&data)?;
        // Que siga ahí al cerrar la ventana
        OleFlushClipboard()
    }
}

#[derive(Default, Clone, PartialEq, Debug)]
pub struct Clip {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
    /// Hay algo que pegar, aunque no sean archivos del disco.
    pub any: bool,
    pub number: u32,
}

/// Lo que hay ahora para pegar.
pub fn clip() -> Clip {
    #[cfg(all(feature = "prueba", not(test)))]
    if let Ok(p) = PRETEND.lock() {
        return p.clone().unwrap_or_default();
    }
    unsafe {
        let number_now = GetClipboardSequenceNumber();
        let Ok(data) = OleGetClipboard() else { return Clip { number: number_now, ..Default::default() } };
        let paths = files(&data);
        let cut = !paths.is_empty() && number(&data, CFSTR_PREFERREDDROPEFFECT).is_some_and(|n| n & DROPEFFECT_MOVE.0 != 0 && n & DROPEFFECT_COPY.0 == 0);
        let loose = data.QueryGetData(&FORMATETC { tymed: u32::MAX, ..format(RegisterClipboardFormatW(CFSTR_FILEDESCRIPTORW) as u16) }).is_ok();
        Clip { any: !paths.is_empty() || loose, paths, cut, number: number_now }
    }
}

/// Lo cortado ya se ha movido: que no se pueda pegar otra vez. No toca nada si entretanto se ha
/// copiado otra cosa.
pub fn spent(number: u32) {
    #[cfg(all(feature = "prueba", not(test)))]
    if let Ok(mut p) = PRETEND.lock() {
        if p.as_ref().is_some_and(|c| c.number == number) {
            *p = Some(Clip { number: number + 1, ..Default::default() });
        }
        return;
    }
    unsafe {
        if GetClipboardSequenceNumber() == number {
            let _ = OleSetClipboard(None);
        }
    }
}

// ---- Soltar aquí

struct Over {
    data: IDataObject,
    paths: Vec<PathBuf>,
    /// Se le deja a Windows.
    foreign: bool,
    /// La carpeta de Windows a la que se está preguntando.
    folder: Option<(PathBuf, IDropTarget)>,
    said: Option<(PathBuf, bool)>,
}

#[implement(IDropTarget)]
pub struct Target {
    hwnd: HWND,
    /// Dibuja lo arrastrado bajo el ratón.
    helper: Option<IDropTargetHelper>,
    over: RefCell<Option<Over>>,
}

pub fn target(hwnd: HWND) -> IDropTarget {
    let helper = unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) }.ok();
    Target { hwnd, helper, over: RefCell::default() }.into()
}

impl Over {
    fn effect(&mut self, to: Option<&Path>, keys: MODIFIERKEYS_FLAGS, at: &POINTL, allowed: DROPEFFECT) -> DROPEFFECT {
        if self.foreign {
            return self.ask_windows(to, keys, at, allowed);
        }
        let copy = to.and_then(|to| ops::copies(&self.paths, to, keys.contains(MK_CONTROL), keys.contains(MK_SHIFT)));
        let wanted = match copy {
            Some(true) => DROPEFFECT_COPY,
            // Quien lo trae puede no dejar que se mueva
            Some(false) if allowed.0 & DROPEFFECT_MOVE.0 == 0 => DROPEFFECT_COPY,
            Some(false) => DROPEFFECT_MOVE,
            None => DROPEFFECT_NONE,
        };
        let effect = DROPEFFECT(wanted.0 & allowed.0);
        let say = to.filter(|_| effect != DROPEFFECT_NONE).map(|t| (t.to_path_buf(), effect == DROPEFFECT_COPY));
        if say != self.said {
            self.describe(say.as_ref());
            self.said = say;
        }
        effect
    }

    /// El letrero que acompaña al ratón: «Mover a Fotos».
    fn describe(&self, say: Option<&(PathBuf, bool)>) {
        let mut d = DROPDESCRIPTION { r#type: DROPIMAGE_INVALID, ..Default::default() };
        if let Some((to, copy)) = say {
            d.r#type = if *copy { DROPIMAGE_COPY } else { DROPIMAGE_MOVE };
            let name = to.file_name().map_or_else(|| to.display().to_string(), |n| n.to_string_lossy().into_owned());
            let fill = |text: &str| {
                let mut out = [0u16; 260];
                out.iter_mut().take(259).zip(text.encode_utf16()).for_each(|(a, b)| *a = b);
                out
            };
            d.szMessage = fill(if *copy { "Copiar a %1" } else { "Mover a %1" });
            d.szInsert = fill(&name);
        }
        unsafe {
            let bytes = std::slice::from_raw_parts(&d as *const _ as *const u8, size_of::<DROPDESCRIPTION>());
            let _ = put(&self.data, CFSTR_DROPDESCRIPTION, bytes);
        }
    }

    fn ask_windows(&mut self, to: Option<&Path>, keys: MODIFIERKEYS_FLAGS, at: &POINTL, allowed: DROPEFFECT) -> DROPEFFECT {
        let mut effect = allowed;
        unsafe {
            if self.folder.as_ref().map(|f| f.0.as_path()) != to {
                self.leave();
                if let Some((to, folder)) = to.and_then(|to| Some((to, shell::drop_target(to).ok()?))) {
                    if folder.DragEnter(&self.data, keys, *at, &mut effect).is_ok() {
                        self.folder = Some((to.into(), folder));
                        return effect;
                    }
                }
            }
            match &self.folder {
                Some((_, f)) if f.DragOver(keys, *at, &mut effect).is_ok() => effect,
                _ => DROPEFFECT_NONE,
            }
        }
    }

    fn leave(&mut self) {
        if let Some((_, f)) = self.folder.take() {
            let _ = unsafe { f.DragLeave() };
        }
    }
}

impl Target_Impl {
    fn at(&self, pt: &POINTL) -> (f32, f32) {
        let mut p = POINT { x: pt.x, y: pt.y };
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut p);
        }
        (p.x as f32, p.y as f32)
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let data = data.ok()?.clone();
        let paths = files(&data);
        let foreign = paths.is_empty() || keys.contains(MK_RBUTTON) || keys.contains(MODIFIERKEYS_FLAGS(MK_ALT));
        self.over.replace(Some(Over { data: data.clone(), paths, foreign, folder: None, said: None }));
        unsafe {
            if let Some(h) = &self.helper {
                let _ = h.DragEnter(self.hwnd, &data, &POINT { x: pt.x, y: pt.y }, *effect);
            }
        }
        self.DragOver(keys, pt, effect)
    }

    fn DragOver(&self, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let (x, y) = self.at(pt);
        let mut over = self.over.borrow_mut();
        let Some(over) = over.as_mut() else { return Ok(()) };
        unsafe {
            let to = app::drag_over(x, y, |to| over.foreign || ops::copies(&over.paths, to, keys.contains(MK_CONTROL), keys.contains(MK_SHIFT)).is_some());
            *effect = over.effect(to.as_deref(), keys, pt, *effect);
            if let Some(h) = &self.helper {
                let _ = h.DragOver(&POINT { x: pt.x, y: pt.y }, *effect);
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if let Some(mut over) = self.over.take() {
            over.leave();
            if over.said.is_some() {
                over.describe(None);
            }
        }
        app::drag_end();
        if let Some(h) = &self.helper {
            let _ = unsafe { h.DragLeave() };
        }
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let data = data.ok()?.clone();
        let (x, y) = self.at(pt);
        let over = self.over.take();
        let Some(mut over) = over else { return Ok(()) };
        unsafe {
            let allowed = *effect;
            let to = app::drag_over(x, y, |to| over.foreign || ops::copies(&over.paths, to, keys.contains(MK_CONTROL), keys.contains(MK_SHIFT)).is_some());
            *effect = over.effect(to.as_deref(), keys, pt, allowed);
            if let Some(h) = &self.helper {
                let _ = h.Drop(&data, &POINT { x: pt.x, y: pt.y }, *effect);
            }
            app::drag_end();
            if let Some((_, folder)) = over.folder.take() {
                let mut how = allowed;
                folder.Drop(&data, keys, *pt, &mut how)?;
                *effect = how;
                return Ok(());
            }
            let Some(to) = to.filter(|_| *effect != DROPEFFECT_NONE) else { return Ok(()) };
            let copy = *effect == DROPEFFECT_COPY;
            app::operate(if copy { ops::Act::Copy(over.paths, to) } else { ops::Act::Move(over.paths, to) }, None);
            // Los movemos nosotros: quien los trae no debe borrar nada
            if !copy {
                let _ = put(&data, CFSTR_PERFORMEDDROPEFFECT, &DROPEFFECT_NONE.0.to_le_bytes());
                *effect = DROPEFFECT_NONE;
            }
        }
        Ok(())
    }
}

// ---- Arrastrar de aquí

/// Lo que se ve bajo el ratón: píxeles, tamaño y punto por el que se coge.
pub struct Image {
    pub pixels: Vec<u8>,
    pub size: (i32, i32),
    pub grip: (i32, i32),
}

/// Los archivos listos para llevarlos a cualquier programa.
pub fn load(paths: &[PathBuf], image: Option<Image>) -> Result<IDataObject> {
    unsafe {
        let data = shell::data(paths)?;
        if let Some(i) = image {
            let helper: IDragSourceHelper2 = CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER)?;
            let _ = helper.SetFlags(DSH_ALLOWDROPDESCRIPTIONTEXT.0 as u32);
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &shell::header(i.size.0, i.size.1), DIB_RGB_COLORS, &mut bits, None, 0)?;
            std::ptr::copy_nonoverlapping(i.pixels.as_ptr(), bits as *mut u8, i.pixels.len());
            let picture = SHDRAGIMAGE {
                sizeDragImage: SIZE { cx: i.size.0, cy: i.size.1 },
                ptOffset: POINT { x: i.grip.0, y: i.grip.1 },
                hbmpDragImage: bitmap,
                crColorKey: COLORREF(u32::MAX),
            };
            // Si la acepta, el dibujo ya es suyo
            if helper.cast::<IDragSourceHelper>()?.InitializeFromBitmap(&picture, &data).is_err() {
                let _ = DeleteObject(bitmap.into());
            }
        }
        Ok(data)
    }
}

/// No vuelve hasta que se sueltan o se cancela con Escape.
pub fn carry(hwnd: HWND, paths: &[PathBuf], image: Option<Image>) -> Result<()> {
    unsafe {
        let data = load(paths, image)?;
        SHDoDragDrop(Some(hwnd), &data, None, DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0))?;
        Ok(())
    }
}

/// Solo en pruebas: un arrastre entero sin ratón, llamando a la ventana como lo hace Windows.
#[cfg(feature = "prueba")]
pub fn pretend(hwnd: HWND, paths: &[PathBuf], stops: &[(i32, i32)], keys: MODIFIERKEYS_FLAGS, wait: u64) -> Result<DROPEFFECT> {
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PeekMessageW, MSG, PM_REMOVE};
    unsafe {
        let target = target(hwnd);
        let data = load(paths, None)?;
        let all = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0);
        let spot = |p: &(i32, i32)| {
            let mut p = POINT { x: p.0, y: p.1 };
            let _ = ClientToScreen(hwnd, &mut p);
            POINTL { x: p.x, y: p.y }
        };
        let mut how = all;
        let [first, .., last] = stops else { return Ok(DROPEFFECT_NONE) };
        target.DragEnter(&data, keys, spot(first), &mut how)?;
        for s in stops {
            let start = std::time::Instant::now();
            while start.elapsed().as_millis() < wait as u128 {
                how = all;
                target.DragOver(keys, spot(s), &mut how)?;
                // El bucle de Windows también reparte los mensajes mientras se arrastra
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(std::time::Duration::from_millis(8));
            }
        }
        how = all;
        target.Drop(&data, keys, spot(last), &mut how)?;
        Ok(how)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Con el portapapeles de Windows, pero de una estación aparte: el de la persona no se toca.
    #[test]
    #[ignore]
    fn cut_and_copied_files_reach_the_clipboard() {
        use windows::Win32::System::StationsAndDesktops::*;
        let dir = std::env::temp_dir().join(format!("bt-porta-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths = [dir.join("uno ñ.txt"), dir.join("dos.txt")];
        paths.iter().for_each(|p| std::fs::write(p, "x").unwrap());
        unsafe {
            let own = CreateWindowStationW(None, 0, 0x1000_0000, None).unwrap();
            SetProcessWindowStation(own).unwrap();
            let desk = CreateDesktopW(windows::core::w!("Prueba"), None, None, DESKTOP_CONTROL_FLAGS(0), 0x1000_0000, None).unwrap();
            SetThreadDesktop(desk).unwrap();
            OleInitialize(None).unwrap();
        }
        for cut in [false, true] {
            to_clipboard(&paths, cut).unwrap();
            let c = clip();
            assert!(c.paths == paths && c.cut == cut && c.any, "{c:?}");
        }
        let n = clip().number;
        spent(n - 1);
        assert!(clip().any);
        spent(n);
        assert!(!clip().any);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Lo cargado para arrastrar se lee igual.
    #[test]
    #[ignore]
    fn what_is_loaded_reads_back() {
        unsafe { OleInitialize(None).unwrap() };
        let dir = std::env::temp_dir().join(format!("bt-carga-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths = [dir.join("uno ñ.txt"), dir.join("dos.txt")];
        paths.iter().for_each(|p| std::fs::write(p, "x").unwrap());
        let image = Image { pixels: vec![255; 40 * 30 * 4], size: (40, 30), grip: (5, 5) };
        let data = load(&paths, Some(image)).unwrap();
        assert_eq!(files(&data), paths);
        unsafe {
            put(&data, CFSTR_PREFERREDDROPEFFECT, &2u32.to_le_bytes()).unwrap();
            assert_eq!(number(&data, CFSTR_PREFERREDDROPEFFECT), Some(2));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
