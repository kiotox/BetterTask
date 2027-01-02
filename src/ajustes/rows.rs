//! Qué se puede configurar. Cada opción se nombra como en `BetterTask.ini`: para añadir una
//! basta con que exista en `Config` y con una línea aquí.

use crate::sistema::wine;
use crate::comun::settings::Config;
use crate::comun::theme::PaletteId;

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
    /// La barra en pequeño con lo elegido; no se toca.
    Preview,
    /// Muestras de las paletas.
    Palettes,
    /// Un color que se elige en el cuadro de Windows.
    Color,
    /// Vuelve al aspecto de fábrica.
    Restore,
}

/// Lo que Windows sabe y el .ini no.
pub const STARTUP: &str = "iniciar";
pub const RESTORE: &str = "restaurar";

/// Lo que escribe «Restaurar aspecto»: el de fábrica, sin tocar el tema.
pub const DEFAULT_LOOK: &str = "paleta=actual\nestilo=clasico\npaleta_fondo=#2b3a67\npaleta_acento=#4cc2ff\npaleta_intensidad=70\npaleta_opacidad=100";

const fn row(key: &'static str, title: &'static str, note: &'static str, kind: Kind, needs: Option<&'static str>) -> Row {
    Row { key, title, note, kind, needs }
}

use Kind::*;

pub const SECTIONS: [Section; 4] = [
    Section {
        name: "Aspecto",
        rows: &[
            row("", "Vista previa", "", Preview, None),
            row("tema", "Tema", "", Choice(&[("auto", "Como Windows"), ("claro", "Claro"), ("oscuro", "Oscuro")]), None),
            row("paleta", "Paleta", "", Palettes, None),
            row("paleta_fondo", "Color de fondo", "Se aclara u oscurece según el tema", Color, None),
            row("paleta_acento", "Color de acento", "", Color, None),
            row("paleta_intensidad", "Intensidad del color", "", Choice(&[("40", "40 %"), ("70", "70 %"), ("100", "100 %")]), None),
            row("paleta_opacidad", "Opacidad", "", Choice(&[("70", "70 %"), ("85", "85 %"), ("100", "100 %")]), None),
            row("estilo", "Estilo visual", "", Choice(&[("clasico", "Clásico"), ("acrilico", "Acrílico"), ("liquid", "Liquid Glass")]), None),
            row("tamano", "Tamaño", "", Choice(&[("pequeno", "Pequeña"), ("normal", "Normal")]), None),
            row("flotante", "Barra flotante", "Separada del borde de la pantalla", Switch, None),
            row("islas", "Islas", "La barra se reparte en tres partes", Switch, Some("flotante")),
            row("pantalla", "Pantalla", "Dónde sale la barra", Screen, None),
            row(RESTORE, "Restaurar aspecto", "Paleta Actual y estilo Clásico", Restore, None),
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
            row("win_e", "Win+E abre el explorador propio", "", Switch, Some("archivos")),
            row("win_e26", "Permitir Win+E en Windows 26H2", "Cambia Windows. Requiere iniciar con él", Switch, Some("archivos")),
        ],
    },
];

/// Las filas de un apartado que se enseñan ahora.
pub fn shown(section: usize, config: &Config) -> Vec<&'static Row> {
    let custom = config.look.palette == PaletteId::Custom;
    let direct = wine::direct();
    let rows = SECTIONS[section].rows.iter().filter(|r| custom || !r.key.starts_with("paleta_"));
    rows.filter(|r| direct || r.key != "win_e26").collect()
}

/// Dónde queda el foco que estaba en la fila `at`, de la opción `key`, cuando cambian las
/// filas: en la misma opción y, si ya no se puede tocar, en la más cercana que sí. Nada si
/// ninguna se puede.
pub fn keep_focus(rows: &[&Row], config: &Config, key: Option<&str>, at: usize) -> Option<usize> {
    let open = |i: &usize| rows[*i].usable(config) && rows[*i].kind != Kind::Preview;
    let same = (0..rows.len()).filter(open).find(|i| key == Some(rows[*i].key));
    same.or_else(|| (0..rows.len()).filter(open).min_by_key(|i| i.abs_diff(at)))
}

/// El nombre de una opción, para decir de cuál depende otra.
pub fn title(key: &str) -> &'static str {
    SECTIONS.iter().flat_map(|s| s.rows).find(|r| r.key == key).map_or("", |r| r.title)
}

impl Row {
    /// Si ahora se puede cambiar.
    pub fn usable(&self, config: &Config) -> bool {
        self.needs.is_none_or(|key| config.value(key) != "no")
    }

    /// La opción que le falta para hacer algo, si le falta alguna. `direct`: en este Windows, Win+E
    /// necesita además su permiso y arrancar con él (`startup`).
    /// The option it lacks to have any effect, if any. `direct`: on this Windows, Win+E also needs
    /// its permission and to start with it (`startup`).
    pub fn missing(&self, config: &Config, direct: bool, startup: bool) -> Option<&'static str> {
        if !self.usable(config) {
            return self.needs;
        }
        let on = |key: &str| config.value(key) != "no";
        match self.key {
            "win_e" if direct && on("win_e") && !on("win_e26") => Some("win_e26"),
            "win_e" | "win_e26" if direct && on(self.key) && !startup => Some(STARTUP),
            _ => None,
        }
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

    #[test]
    fn win_e_says_what_it_lacks() {
        let with = |ini: &str| {
            let mut config = Config::default();
            config.read(ini);
            config
        };
        let missing = |key: &str, ini: &str, direct, startup| {
            rows().find(|r| r.key == key).unwrap().missing(&with(ini), direct, startup)
        };
        let (off, on) = ("archivos=si\nwin_e=si\nwin_e26=no", "archivos=si\nwin_e=si\nwin_e26=si");
        assert_eq!(missing("win_e", off, true, true), Some("win_e26"));
        assert_eq!(missing("win_e", on, true, false), Some(STARTUP));
        assert_eq!(missing("win_e26", on, true, false), Some(STARTUP));
        assert_eq!(missing("win_e", on, true, true), None);
        // En los Windows anteriores no hace falta nada más / Older Windows need nothing else
        assert_eq!(missing("win_e", off, false, false), None);
        // Apagada no avisa, y sin el explorador propio lo primero es ese
        // Silent when off; without our explorer, that one comes first
        assert_eq!(missing("win_e", "archivos=si\nwin_e=no\nwin_e26=no", true, false), None);
        assert_eq!(missing("win_e", "archivos=no\nwin_e=si\nwin_e26=no", true, false), Some("archivos"));
        assert_eq!(missing("islas", "flotante=no", true, true), Some("flotante"));
    }

    /// Un nombre mal escrito aquí dejaría una opción que no hace nada.
    #[test]
    fn every_row_changes_something_and_comes_back() {
        for r in rows().filter(|r| !matches!(r.kind, Startup | Preview | Restore)) {
            let values: Vec<String> = match r.kind {
                Switch => ["si", "no"].map(String::from).into(),
                Choice(list) => list.iter().map(|v| v.0.to_string()).collect(),
                Screen => ["todas", r"\\?\DISPLAY#A=1"].map(String::from).into(),
                Place => places(r.key, &Config::default()).into_iter().map(|p| p.0).collect(),
                Palettes => PaletteId::ALL.map(|p| p.key().to_string()).into(),
                Color => ["#000000", "#a1b2c3"].map(String::from).into(),
                Startup | Preview | Restore => unreachable!(),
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
    fn restoring_gives_back_the_factory_look() {
        let mut c = Config::default();
        c.read("tema=claro\npaleta=personalizada\nestilo=liquid\npaleta_fondo=#000000\npaleta_opacidad=70");
        c.read(DEFAULT_LOOK);
        assert_eq!(c.look, Config::default().look);
        assert_eq!(c.value("tema"), "claro");
    }

    #[test]
    fn colour_options_only_show_with_the_custom_palette() {
        let mut c = Config::default();
        let keys = |c: &Config| shown(0, c).iter().map(|r| r.key).filter(|k| k.starts_with("paleta_")).count();
        assert_eq!(keys(&c), 0);
        c.read("paleta=personalizada");
        assert_eq!(keys(&c), 4);
    }

    #[test]
    fn the_focus_survives_rows_coming_and_going() {
        let mut c = Config::default();
        c.read("paleta=personalizada");
        let all = shown(0, &c);
        let (last, opacity) = (all.len() - 1, all.iter().position(|r| r.key == "paleta_opacidad").unwrap());
        c.read("paleta=actual");
        let few = shown(0, &c);
        // La misma opción, aunque cambie de puesto, y nunca fuera de la lista
        let at = keep_focus(&few, &c, Some(all[last].key), last).unwrap();
        assert_eq!(few[at].key, all[last].key);
        assert!(keep_focus(&few, &c, Some("paleta_opacidad"), last).unwrap() < few.len());
        // Sin barra flotante, en ese puesto quedan las islas, apagadas: el foco no cae ahí
        c.read("flotante=no");
        let at = keep_focus(&few, &c, Some("paleta_opacidad"), opacity).unwrap();
        assert!(few[at].usable(&c) && few[at].key != "islas", "{}", few[at].key);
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
