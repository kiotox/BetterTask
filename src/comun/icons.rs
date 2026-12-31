//! Iconos de las aplicaciones, leídos con el ayudante.


use crate::barra::gfx::shell_pixels;
pub use crate::barra::gfx::Pixels as Image;
use crate::sistema::helper;

const MAX_SIDE: u32 = 512;

/// De dónde ha salido un icono.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Origin {
    /// La ficha de la aplicación en Windows.
    App,
    /// Su .exe.
    Exe,
}

/// En reposo y crecido.
pub struct Found {
    pub origin: Origin,
    pub small: Image,
    pub big: Image,
}

pub struct Request {
    pub id: u32,
    pub aumid: String,
    pub exe: String,
    /// Acceso directo del que hay que tomar el icono; vacío si no lo hay.
    pub link: String,
}

/// Lee los iconos en el ayudante. `None` si algo ha ido mal con él.
pub fn fetch(list: &[Request], sizes: (i32, i32)) -> Option<Vec<Option<Found>>> {
    let mut args = vec!["--icons".to_string(), sizes.0.to_string(), sizes.1.to_string()];
    args.extend(list.iter().flat_map(|r| [r.aumid.clone(), r.exe.clone(), r.link.clone()]));
    let bytes = helper::ask(&args)?;
    let mut rest = &bytes[..];
    list.iter().map(|_| parse(&mut rest)).collect()
}

/// Lo mismo sin ayudante.
pub fn find(aumid: &str, exe: &str, link: &str, sizes: (i32, i32)) -> Option<Found> {
    let both = |path: &str| Some((shell_pixels(path, sizes.0)?, shell_pixels(path, sizes.1)?));
    let link = || (!link.is_empty()).then(|| both(link)).flatten();
    let app = || (!aumid.is_empty()).then(|| both(&format!(r"shell:AppsFolder\{aumid}"))).flatten();
    let exe = || (!exe.is_empty()).then(|| both(exe)).flatten();
    link()
        .or_else(app)
        .map(|i| (Origin::App, i))
        .or_else(|| exe().map(|i| (Origin::Exe, i)))
        .map(|(origin, (small, big))| Found { origin, small, big })
}

/// El ayudante: `args` son los dos tamaños y, por cada aplicación, su identidad, su .exe y su acceso directo.
pub fn serve(args: &[String]) {
    let size = |i: usize| args.get(i).and_then(|a| a.parse().ok()).unwrap_or(32);
    let sizes = (size(0), size(1));
    let mut out = Vec::new();
    for app in args.get(2..).unwrap_or_default().chunks_exact(3) {
        write(&mut out, find(&app[0], &app[1], &app[2], sizes).as_ref());
    }
    helper::answer(&out);
}

fn write(out: &mut Vec<u8>, found: Option<&Found>) {
    let Some(f) = found else { return out.push(0) };
    out.push(if f.origin == Origin::App { 1 } else { 2 });
    for (pixels, w, h) in [&f.small, &f.big] {
        out.extend((*w as u32).to_le_bytes());
        out.extend((*h as u32).to_le_bytes());
        out.extend(pixels);
    }
}

/// `None` si los datos no son válidos; `Some(None)` si la aplicación no tiene icono.
fn parse(data: &mut &[u8]) -> Option<Option<Found>> {
    let origin = match take(data, 1)?[0] {
        0 => return Some(None),
        1 => Origin::App,
        2 => Origin::Exe,
        _ => return None,
    };
    let mut image = || {
        let side = |b: &[u8]| Some(u32::from_le_bytes(b.try_into().ok()?)).filter(|v| (1..=MAX_SIDE).contains(v));
        let (w, h) = (side(take(data, 4)?)?, side(take(data, 4)?)?);
        Some((take(data, (w * h * 4) as usize)?.to_vec(), w as i32, h as i32))
    };
    Some(Some(Found { origin, small: image()?, big: image()? }))
}

fn take<'a>(data: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (head, rest) = data.split_at_checked(n)?;
    *data = rest;
    Some(head)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_survive_the_trip_and_broken_data_is_refused() {
        let icon = Found { origin: Origin::Exe, small: (vec![7; 16], 2, 2), big: (vec![9; 36], 3, 3) };
        let mut out = Vec::new();
        write(&mut out, Some(&icon));
        write(&mut out, None);
        let mut data = &out[..];
        let back = parse(&mut data).unwrap().unwrap();
        assert!(back.origin == Origin::Exe && back.small == icon.small && back.big == icon.big);
        assert!(parse(&mut data).unwrap().is_none() && data.is_empty() && parse(&mut data).is_none());
        for cut in 1..out.len() - 1 {
            assert!(parse(&mut &out[..cut]).is_none());
        }
        out[1..5].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse(&mut &out[..]).is_none());
    }
}