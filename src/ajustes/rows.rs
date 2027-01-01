//! Qué se puede configurar. Cada opción se nombra como en `BetterTask.ini`: para añadir una
//! basta con que exista en `Config` y con una línea aquí.

use crate::comun::settings::Config;

pub struct Section {
    pub name: &'static str,
    pub rows: &'static [Row],
}

pub struct Row {
    pub key: &'static str,
    pub title: &'static str,
    pub note: &'static str,
    pub kind: Kind,
    /// Otra opción que tiene que estar activada para que esta sirva de algo.
    pub needs: Option<&'static str>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Switch,
    /// Dos o tres valores cortos, a la vista: lo que se guarda y lo que se lee.
    Choice(&'static [(&'static str, &'static str)]),
    /// Se elige en un menú.
    Screen,
    /// En qué isla va un botón, o fuera de ellas.
    Place,
    /// Iniciar con Windows: no está en el .ini, sino en Windows.
    Startup,
}

/// Lo que Windows sabe y el .ini no.
pub const STARTUP: &str = "iniciar";

const fn row(key: &'static str, title: &'static str, note: &'static str, kind: Kind, needs: Option<&'static str>) -> Row {
    Row { key, title, note, kind, needs }
}

use Kind::*;

pub const SECTIONS: [Section; 4] = [
    Section {
        name: "Aspecto",
        rows: &[
            row("tema", "Tema", "", Choice(&[("auto", "Como Windows"), ("claro", "Claro"), ("oscuro", "Oscuro")]), None),
            row("tamano", "Tamaño", "", Choice(&[("pequeno", "Pequeña"), ("normal", "Normal")]), None),
            row("flotante", "Barra flotante", "Separada del borde de la pantalla", Switch, None),
            row("islas", "Islas", "La barra se reparte en tres partes", Switch, Some("flotante")),
            row("pantalla", "Pantalla", "Dónde sale la barra", Screen, None),
        ],
    },
    Section {
        name: "Comportamiento",
        rows: &[
            row("ocultar", "Ocultar cuando una ventana la tape", "Vuelve al llevar el ratón al borde", Switch, None),
            row("vistas", "Vistas previas", "Miniaturas al pasar por una aplicación", Switch, None),
            row("posicion", "Posición de las islas", "Dónde se quedan al arrastrarlas", Choice(&[("libre", "Libres"), ("bordes", "En los bordes")]), Some("flotante")),
            row("bloqueada", "Bloquear posición", "No se pueden arrastrar", Switch, Some("flotante")),
            row(STARTUP, "Iniciar con Windows", "", Startup, None),
        ],
    },
    Section {
        name: "Elementos",
        rows: &[
            row("reproductor", "Reproductor", "Aparece cuando suena algo", Switch, None),
            row("monitor", "Monitor de rendimiento", "CPU, GPU y memoria", Switch, None),
            row("bandeja", "Aplicaciones en segundo plano", "Los iconos junto al reloj", Switch, None),
            row("red", "Red", "", Switch, None),
            row("velocidad", "Velocidad de la red", "Bajada y subida", Switch, Some("red")),
            row("encendido", "Botón de encendido", "", Place, None),
            row("sonido", "Icono de sonido", "También se puede arrastrar", Place, None),
        ],
    },
    Section {
        name: "Inicio y paneles",
        rows: &[
            row("inicio", "Menú de inicio propio", "Si no, se abre el de Windows", Switch, None),
            row("juegos", "También en los juegos", "La tecla Windows lo abre a pantalla completa", Switch, Some("inicio")),
            row("rapida", "Configuración rápida propia", "Sonido, brillo y notificaciones", Switch, None),
            row("archivos", "Explorador de archivos propio", "Al abrir carpetas desde la barra", Switch, None),
            row("win_e", "Win+E abre el explorador propio", "En Windows 11 26H2 se abre el de Windows", Switch, Some("archivos")),
        ],
    },
];

/// El nombre de una opción, para decir de cuál depende otra.
pub fn title(key: &str) -> &'static str {
    SECTIONS.iter().flat_map(|s| s.rows).find(|r| r.key == key).map_or("", |r| r.title)
}

impl Row {
    /// Si ahora se puede cambiar.
    pub fn usable(&self, config: &Config) -> bool {
        self.needs.is_none_or(|key| config.value(key) != "no")
    }
}

/// Dónde puede ir el botón de encendido o el de sonido: sin islas solo hay un sitio en la barra.
pub fn places(key: &str, config: &Config) -> Vec<(String, String)> {
    let home = if key == "sonido" { ("desplegable", "Desplegable") } else { ("inicio", "Menú de inicio") };
    let split = config.floating && config.islands;
    let all: &[(&str, &str)] = if split {
        &[
            home, ("izquierda", "Isla del reproductor y el monitor"),
            ("centro", "Isla de las aplicaciones"), ("derecha", "Isla del reloj"),
        ]
    } else {
        &[home, ("derecha", "Barra")]
    };
    all.iter().map(|(v, t)| (v.to_string(), t.to_string())).collect()
}

/// El puesto de `value` entre los sitios de `places`.
pub fn place_at(places: &[(String, String)], value: &str) -> usize {
    // Sin islas, cualquiera de ellas es la barra
    places.iter().position(|p| p.0 == value).unwrap_or(places.len() - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> impl Iterator<Item = &'static Row> {
        SECTIONS.iter().flat_map(|s| s.rows)
    }

    /// Un nombre mal escrito aquí dejaría una opción que no hace nada.
    #[test]
    fn every_row_changes_something_and_comes_back() {
        for r in rows().filter(|r| r.kind != Startup) {
            let values: Vec<String> = match r.kind {
                Switch => ["si", "no"].map(String::from).into(),
                Choice(list) => list.iter().map(|v| v.0.to_string()).collect(),
                Screen => ["todas", r"\\?\DISPLAY#A=1"].map(String::from).into(),
                Place => places(r.key, &Config::default()).into_iter().map(|p| p.0).collect(),
                Startup => unreachable!(),
            };
            for v in values {
                let mut c = Config::default();
                c.read(&format!("{}={v}", r.key));
                assert_eq!(c.value(r.key), v, "{}", r.key);
            }
        }
    }

    #[test]
    fn rows_depend_on_a_switch_that_exists() {
        for r in rows() {
            let Some(key) = r.needs else { continue };
            assert!(rows().any(|o| o.key == key && o.kind == Switch && o.needs.is_none()), "{}", r.key);
            let mut c = Config::default();
            assert!(r.usable(&c));
            c.read(&format!("{key}=no"));
            assert!(!r.usable(&c));
        }
    }

    #[test]
    fn without_islands_a_button_has_two_places() {
        let mut c = Config::default();
        c.read("encendido=centro");
        assert_eq!(place_at(&places("encendido", &c), &c.value("encendido")), 2);
        c.read("islas=no");
        for (key, home) in [("encendido", "inicio"), ("sonido", "desplegable")] {
            let places = places(key, &c);
            assert_eq!((places.len(), place_at(&places, "centro"), place_at(&places, home)), (2, 1, 0));
        }
    }
}
