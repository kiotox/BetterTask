//! Aplicaciones que se añaden a esta barra o se quitan de ella.
//!
//! Los anclados de Windows siguen siendo la base y no se tocan: aquí solo se guarda, junto al
//! .exe, lo que cambia respecto a ellos. De los accesos directos se guarda una copia, así
//! conservan su icono, sus argumentos y su carpeta aunque se borre el original.

use std::path::{Path, PathBuf};

use crate::comun::util::beside_exe;
use crate::barra::winlist::{AppKey, Link};

const FILE: &str = "BetterTask.anclados";
const COPIES: &str = "BetterTask.accesos";

#[derive(Default, Debug, PartialEq)]
pub struct Pins {
    pub added: Vec<Link>,
    /// Anclados de Windows que aquí no se quieren.
    pub removed: Vec<AppKey>,
}

impl Pins {
    pub fn load() -> Self {
        let text = beside_exe(FILE).and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        Self::parse(&text, &home())
    }

    pub fn save(&self) {
        if let Some(path) = beside_exe(FILE) {
            let _ = std::fs::write(path, self.text(&home()));
        }
    }

    fn parse(text: &str, home: &str) -> Self {
        let mut pins = Self::default();
        // Lo que está junto al .exe se guarda sin la carpeta, por si se mueve entera
        let long = |t: &str| t.strip_prefix(r".\").map_or(t.to_string(), |rest| format!("{home}{rest}"));
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            match f[..] {
                ["app", aumid, exe, path, args, name] if !path.is_empty() => pins.added.push(Link {
                    path: long(path).into(),
                    name: name.into(),
                    key: AppKey { aumid: aumid.into(), exe: long(exe) },
                    args: args.into(),
                }),
                ["fuera", aumid, exe] => pins.removed.push(AppKey { aumid: aumid.into(), exe: long(exe) }),
                _ => {}
            }
        }
        pins
    }

    fn text(&self, home: &str) -> String {
        let clean = |t: &str| t.replace(['\t', '\r', '\n'], " ");
        let short = |t: &str| match t.strip_prefix(home).filter(|_| !home.is_empty()) {
            Some(rest) => format!(r".\{}", clean(rest)),
            None => clean(t),
        };
        let mut out = String::new();
        for l in &self.added {
            let path = short(&l.path.to_string_lossy());
            out += &format!("app\t{}\t{}\t{path}\t{}\t{}\n", clean(&l.key.aumid), short(&l.key.exe), clean(&l.args), clean(&l.name));
        }
        for k in &self.removed {
            out += &format!("fuera\t{}\t{}\n", clean(&k.aumid), short(&k.exe));
        }
        out
    }

    /// Lo que se ancla en la barra: lo de Windows menos lo quitado, y después lo añadido.
    pub fn merged<'a>(&'a self, windows: &'a [Link]) -> Vec<(&'a Link, bool)> {
        let mut list: Vec<(&Link, bool)> = Vec::new();
        let base = windows.iter().filter(|l| !self.removed.iter().any(|r| r.same(&l.key))).map(|l| (l, false));
        for item in base.chain(self.added.iter().map(|l| (l, true))) {
            if !list.iter().any(|l| l.0.key.same(&item.0.key)) {
                list.push(item);
            }
        }
        list
    }

    /// Añade una aplicación. Devuelve `false` si ya estaba. `copy` guarda una copia del acceso
    /// directo y dice dónde ha quedado.
    pub fn add(&mut self, windows: &[Link], mut link: Link, copy: impl FnOnce(&Path) -> Option<PathBuf>) -> bool {
        let same = |l: &(&Link, bool)| l.0.key.same(&link.key);
        let clean = |t: &str| t.replace(['\t', '\r', '\n'], " ");
        // El mismo programa con otros argumentos es otro acceso directo: por ejemplo, otro perfil.
        // De lo que abre el shell por su identidad no se sabe con qué argumentos lo hace
        let differs = |there: &Link| {
            is_file_link(&link.path) && !there.path.starts_with("shell:AppsFolder") && clean(&there.args) != clean(&link.args)
        };
        let other = match self.merged(windows).into_iter().find(same) {
            Some((there, _)) if !differs(there) => return false,
            there => there.is_some(),
        };
        let known = |k: &AppKey| !(k.aumid.is_empty() && k.exe.is_empty());
        // Sin una identidad con la que compararlos, son el mismo si se llaman y abren igual
        let apart = other || !known(&link.key);
        let twin = |l: &Link| l.name == link.name && clean(&l.args) == clean(&link.args);
        if apart && self.added.iter().any(|l| twin(l) && is_file_link(&l.path)) {
            return false;
        }
        if is_file_link(&link.path) {
            let Some(kept) = copy(&link.path) else { return false };
            link.path = kept;
        }
        if apart {
            link.key = AppKey { aumid: String::new(), exe: link.path.to_string_lossy().into_owned() };
        }
        let before = self.removed.len();
        self.removed.retain(|r| !r.same(&link.key));
        // Si es de Windows y se había quitado, basta con dejar de quitarla
        let back = before != self.removed.len()
            && windows.iter().any(|w| w.key.same(&link.key) && clean(&w.args) == clean(&link.args));
        if back {
            discard(&link.path);
        } else {
            self.added.push(link);
        }
        true
    }

    pub fn remove(&mut self, windows: &[Link], key: &AppKey) {
        self.added.retain(|l| {
            let gone = l.key.same(key);
            if gone {
                discard(&l.path);
            }
            !gone
        });
        if windows.iter().any(|w| w.key.same(key)) && !self.removed.iter().any(|r| r.same(key)) {
            self.removed.push(key.clone());
        }
    }

    /// Lo que ya no está anclado en Windows tampoco hay que seguir quitándolo: si se vuelve a
    /// anclar allí, es que se quiere. Devuelve si ha cambiado algo.
    pub fn forget(&mut self, windows: &[Link]) -> bool {
        let before = self.removed.len();
        // Una lista vacía puede ser un fallo al leerla
        if !windows.is_empty() {
            self.removed.retain(|r| windows.iter().any(|w| w.key.same(r)));
        }
        before != self.removed.len()
    }
}

/// Accesos directos de los que se guarda copia.
pub fn is_file_link(path: &Path) -> bool {
    path.extension().is_some_and(|e| ["lnk", "url", "appref-ms"].iter().any(|k| e.eq_ignore_ascii_case(k)))
}

fn home() -> String {
    beside_exe("").map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Guarda una copia del acceso directo con un nombre que no esté cogido.
pub fn keep(path: &Path) -> Option<PathBuf> {
    let dir = beside_exe(COPIES)?;
    std::fs::create_dir_all(&dir).ok()?;
    let (stem, kind) = (path.file_stem()?.to_string_lossy(), path.extension()?.to_string_lossy());
    let free = (1..1000)
        .map(|n| dir.join(if n == 1 { format!("{stem}.{kind}") } else { format!("{stem} ({n}).{kind}") }))
        .find(|p| !p.exists())?;
    std::fs::copy(path, &free).ok()?;
    Some(free)
}

/// Borra la copia que se guardó, nunca un archivo de otra carpeta.
fn discard(path: &Path) {
    if path.parent().map(Path::to_path_buf) == beside_exe(COPIES) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(aumid: &str, exe: &str, path: &str, args: &str) -> Link {
        Link { path: path.into(), name: "Ñu".into(), key: AppKey { aumid: aumid.into(), exe: exe.into() }, args: args.into() }
    }

    fn names(pins: &Pins, windows: &[Link]) -> Vec<String> {
        pins.merged(windows).iter().map(|l| l.0.path.to_string_lossy().into_owned()).collect()
    }

    fn kept(p: &Path) -> Option<PathBuf> {
        Some(Path::new(r"D:\b\BetterTask.accesos").join(p.file_name()?))
    }

    #[test]
    fn the_file_survives_a_round_trip_and_the_folder_can_move() {
        let pins = Pins {
            added: vec![
                link("", r"C:\a b\x.exe", r"D:\b\BetterTask.accesos\x.lnk", "--perfil \"Dos\" a=b"),
                link("Tienda!App", "", r"shell:AppsFolder\Tienda!App", ""),
                link("", r"D:\b\BetterTask.accesos\web.url", r"D:\b\BetterTask.accesos\web.url", ""),
            ],
            removed: vec![AppKey { aumid: "Chrome".into(), exe: r"C:\c.exe".into() }],
        };
        let text = pins.text(r"D:\b\");
        assert_eq!(Pins::parse(&text, r"D:\b\"), pins);
        let moved = Pins::parse(&text, r"E:\");
        assert_eq!(moved.added[2].path, PathBuf::from(r"E:\BetterTask.accesos\web.url"));
        assert_eq!(moved.added[2].key.exe, r"E:\BetterTask.accesos\web.url");
        assert_eq!(Pins::parse("basura\napp\ta\nfuera\n\t\n", ""), Pins::default());
    }

    #[test]
    fn nothing_is_added_twice() {
        let windows = [link("", r"C:\w.exe", r"C:\pins\w.lnk", "")];
        let mut pins = Pins::default();
        assert!(!pins.add(&windows, link("", r"c:\W.EXE", r"C:\w.exe", ""), kept));
        assert!(pins.add(&windows, link("", r"C:\x.exe", r"C:\x.lnk", "-a"), kept));
        assert!(!pins.add(&windows, link("", r"C:\x.exe", r"C:\otro\x.lnk", "-a"), kept));
        // Con otros argumentos es otro, con identidad propia; repetirlo, no
        assert!(pins.add(&windows, link("", r"C:\x.exe", r"C:\x dos.lnk", "-b"), kept));
        assert!(!pins.add(&windows, link("", r"C:\x.exe", r"C:\x dos.lnk", "-b"), kept));
        assert_eq!(pins.added[1].key.exe, r"D:\b\BetterTask.accesos\x dos.lnk");
        assert_eq!(names(&pins, &windows).len(), 3);
        assert_eq!(pins.added.len(), 2);
        // Páginas web: sin programa, se distinguen por su nombre y su dirección
        assert!(pins.add(&windows, link("", "", r"C:\web.url", "https://a.b"), kept));
        assert!(!pins.add(&windows, link("", "", r"C:\web.url", "https://a.b"), kept));
        // Desde el menú de inicio o el propio programa ya está, tenga los argumentos que tenga
        assert!(!pins.add(&windows, link("", r"C:\x.exe", r"shell:AppsFolder\x", ""), kept));
        assert!(!pins.add(&windows, link("", r"C:\x.exe", r"C:\x.exe", ""), kept));
        // Si no se puede copiar el acceso directo no queda a medias
        assert!(!pins.add(&windows, link("", r"C:\z.exe", r"C:\z.lnk", ""), |_| None));
    }

    #[test]
    fn windows_pins_can_be_removed_and_brought_back() {
        let windows = [link("Uno", r"C:\1.exe", r"C:\1.lnk", ""), link("Dos", r"C:\2.exe", r"C:\2.lnk", "")];
        let mut pins = Pins::default();
        pins.remove(&windows, &windows[0].key);
        assert_eq!(names(&pins, &windows), [r"C:\2.lnk"]);
        assert!(!pins.forget(&windows) && !pins.forget(&[]));
        assert!(pins.add(&windows, link("Uno", r"C:\1.exe", r"shell:AppsFolder\Uno", ""), kept));
        assert_eq!((names(&pins, &windows).len(), pins.added.len(), pins.removed.len()), (2, 0, 0));
        // Desanclada también en Windows: si se vuelve a anclar allí, sale
        pins.remove(&windows, &windows[0].key);
        assert!(pins.forget(&windows[1..]) && pins.removed.is_empty());
        // Las propias se quitan sin más
        pins.add(&windows, link("", r"C:\x.exe", r"C:\x.exe", ""), kept);
        pins.remove(&windows, &pins.added[0].key.clone());
        assert_eq!(pins, Pins::default());
    }
}
