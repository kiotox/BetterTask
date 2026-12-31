//! Lo que se recuerda entre una vez y otra, en un .ini junto al .exe. Aquí no hay nada del
//! registro de Windows: solo se lee si las aplicaciones van en claro o en oscuro.

use std::io::Write;
use std::path::PathBuf;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

use super::order::{By, Shape, View};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Theme {
    Auto,
    Light,
    Dark,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Prefs {
    pub theme: Theme,
    /// La vista de una carpeta en la que no se ha elegido otra.
    pub view: View,
    pub details: bool,
    /// Este equipo, plegado en el lateral.
    pub folded: bool,
    /// Ancho de nombre, fecha, tipo y tamaño, en puntos. El nombre a cero ocupa lo que quede.
    pub columns: [i32; 4],
    /// Cómo se ve cada carpeta en la que se ha cambiado algo; las últimas, al final.
    pub shapes: Vec<(String, Shape)>,
    /// Nada hasta que se ancla o desancla algo: entonces, las carpetas de siempre.
    pub pins: Option<Vec<PathBuf>>,
    /// Izquierda, arriba, ancho y alto de la ventana.
    pub window: Option<[i32; 4]>,
}

fn beside(name: &str) -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.join(name))
}

const FILE: &str = "BetterTask-archivos.ini";
const COLUMNS: [i32; 4] = [0, 165, 180, 90];
const MOST_SHAPES: usize = 200;

impl Prefs {
    pub fn load() -> Self {
        Self::parse(&beside(FILE).and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default())
    }

    fn parse(text: &str) -> Self {
        let mut p = Self { theme: Theme::Auto, view: View::Details, details: false, folded: false, columns: COLUMNS, shapes: Vec::new(), pins: None, window: None };
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            match key {
                "tema" => {
                    p.theme = match value {
                        "claro" => Theme::Light,
                        "oscuro" => Theme::Dark,
                        _ => Theme::Auto,
                    }
                }
                // Así se llamaban las dos vistas hasta la 0.12
                "vista" => p.view = if value == "iconos" { View::Medium } else { View::Details },
                "detalles" => p.details = value == "1",
                "equipo-plegado" => p.folded = value == "1",
                "columnas" => {
                    let v: Vec<i32> = value.split(',').filter_map(|n| n.parse().ok()).filter(|n| (0..=4000).contains(n)).collect();
                    p.columns = v.try_into().unwrap_or(COLUMNS);
                }
                "forma" => p.shapes.extend(value.split_once('|').and_then(|(s, key)| Some((key.to_string(), Shape::parse(s)?)))),
                "anclada" => p.pins.get_or_insert_default().push(value.into()),
                "sin-ancladas" => p.pins = Some(Vec::new()),
                "ventana" => {
                    let v: Vec<i32> = value.split(',').filter_map(|n| n.parse().ok()).collect();
                    p.window = v.try_into().ok();
                }
                _ => {}
            }
        }
        p
    }

    fn text(&self) -> String {
        let theme = match self.theme {
            Theme::Auto => "auto",
            Theme::Light => "claro",
            Theme::Dark => "oscuro",
        };
        let mut t = format!("tema={theme}\nvista={}\n", if self.view == View::Medium { "iconos" } else { "lista" });
        let [a, b, c, d] = self.columns;
        t += &format!("detalles={}\nequipo-plegado={}\ncolumnas={a},{b},{c},{d}\n", self.details as u8, self.folded as u8);
        for (key, shape) in &self.shapes {
            t += &format!("forma={}|{key}\n", shape.text());
        }
        if let Some([x, y, w, h]) = self.window {
            t += &format!("ventana={x},{y},{w},{h}\n");
        }
        if let Some(pins) = &self.pins {
            if pins.is_empty() {
                t += "sin-ancladas=\n";
            }
            for p in pins {
                t += &format!("anclada={}\n", p.display());
            }
        }
        t
    }

    pub fn save(&self) {
        if let Some(path) = beside(FILE) {
            let _ = std::fs::write(path, self.text());
        }
    }

    pub fn shape(&self, key: &str) -> Shape {
        let usual = Shape { view: self.view, by: By::Name, down: false, group: By::None };
        self.shapes.iter().find(|s| s.0 == key).map_or(usual, |s| s.1)
    }

    pub fn set_shape(&mut self, key: String, shape: Shape) {
        self.shapes.retain(|s| s.0 != key);
        self.shapes.push((key, shape));
        let extra = self.shapes.len().saturating_sub(MOST_SHAPES);
        self.shapes.drain(..extra);
        self.save();
    }

    pub fn light(&self) -> bool {
        match self.theme {
            Theme::Light => true,
            Theme::Dark => false,
            Theme::Auto => dword(w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"), "AppsUseLightTheme") != Some(0),
        }
    }
}

fn dword(key: PCWSTR, name: &str) -> Option<u32> {
    let (mut value, mut size) = (0u32, 4u32);
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key, &HSTRING::from(name), RRF_RT_REG_DWORD, None, Some(&mut value as *mut _ as *mut _), Some(&mut size))
            .is_ok()
            .then_some(value)
    }
}

pub fn log(text: &str) {
    if let Some(mut f) = beside("BetterTask-archivos.log").and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok()) {
        let _ = writeln!(f, "{text}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_survive_a_round_trip() {
        for pins in [None, Some(vec![]), Some(vec![r"C:\a=b".into(), r"D:\Fotos ñ".into()])] {
            let shape = Shape { view: View::Tiles, by: By::Date, down: true, group: By::Kind };
            let p = Prefs {
                theme: Theme::Dark, view: View::Medium, details: true, folded: true, columns: [300, 1, 2, 3], shapes: vec![(r"C:\a|b".into(), shape)], pins,
                window: Some([-5, 6, 700, 800]),
            };
            assert_eq!(Prefs::parse(&p.text()), p);
        }
        assert_eq!(Prefs::parse("ventana=1,2\ntema=?").window, None);
    }
}
