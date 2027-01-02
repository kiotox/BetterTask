//! Preferencias propias (un .ini junto al .exe) y el tema de Windows.

use crate::comun::paint::Color;
use crate::comun::theme::{self, Appearance, PaletteId, Style, INTENSITIES, OPACITIES};
pub use crate::comun::theme::{rgba, Palette};
use crate::barra::places::{self, Group};

use crate::comun::util::{beside_exe, reg_dword};

const FILE: &str = "BetterTask.ini";
const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThemeMode {
    Auto,
    Light,
    Dark,
}

/// Lo que se elige en la configuración.
#[derive(Clone, PartialEq, Debug)]
pub struct Config {
    pub theme: ThemeMode,
    pub previews: bool,
    pub autohide: bool,
    pub floating: bool,
    pub monitor: bool,
    pub tray: bool,
    pub network: bool,
    pub speed: bool,
    pub player: bool,
    /// La barra flotante se reparte en islas.
    pub islands: bool,
    /// Barra pequeña; si no, la de tamaño normal.
    pub small: bool,
    /// Las islas no se pueden arrastrar.
    pub locked: bool,
    /// Inicio y la tecla Windows abren nuestro menú; si no, el de Windows.
    pub start: bool,
    /// Las carpetas se abren con nuestro explorador; si no, con el de Windows.
    pub files: bool,
    /// Pantalla en la que va la barra, por el identificador del aparato; vacío, en todas.
    pub screen: String,
    /// El calendario enseña el mes entero; si no, siete días.
    pub month: bool,
    /// Apartados extendidos del menú de inicio: todas, anclado y recientes.
    pub sections: [bool; 3],
    /// Las islas se quedan siempre en un borde; si no, donde se suelten.
    pub docked: bool,
    /// Isla con el botón de encendido; nada, en el menú de inicio.
    pub power: Option<Group>,
    /// Isla con el icono de sonido; nada, en el desplegable de la bandeja.
    pub sound: Option<Group>,
    /// Win+E abre nuestro explorador. Cambia una clave del registro mientras la barra está abierta.
    pub win_e: bool,
    /// Permiso para cambiar el ajuste de Windows que hace falta en 26H2. Sin marcarlo no se toca.
    pub win_e26: bool,
    /// La tecla Windows abre nuestro menú también con algo a pantalla completa.
    pub games: bool,
    /// Configuración rápida y notificaciones propias; si no, las de Windows.
    pub quick: bool,
    /// Orden de sus botones; con un guion delante, los escondidos.
    pub tiles: String,
    /// Paleta y estilo visual.
    pub look: Appearance,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Auto,
            previews: true,
            autohide: true,
            floating: true,
            monitor: true,
            tray: true,
            network: true,
            speed: true,
            player: true,
            islands: true,
            small: true,
            locked: false,
            start: true,
            files: true,
            screen: String::new(),
            month: false,
            sections: [true; 3],
            docked: false,
            power: None,
            sound: None,
            win_e: true,
            win_e26: false,
            games: true,
            quick: true,
            tiles: String::new(),
            look: Appearance::default(),
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let text = beside_exe(FILE)
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        Self::parse(&text)
    }

    fn parse(text: &str) -> Self {
        let mut c = Self::default();
        c.read(text);
        c
    }

    /// Cambia solo las opciones que nombra `text`, escritas como en el .ini.
    pub fn read(&mut self, text: &str) {
        let c = self;
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let (value, on) = (value.trim(), value.trim() != "no");
            match key.trim() {
                "tema" => {
                    c.theme = match value {
                        "claro" => ThemeMode::Light,
                        "oscuro" => ThemeMode::Dark,
                        _ => ThemeMode::Auto,
                    }
                }
                "vistas" => c.previews = on,
                "ocultar" => c.autohide = on,
                "flotante" => c.floating = on,
                "monitor" => c.monitor = on,
                "bandeja" => c.tray = on,
                "red" => c.network = on,
                "velocidad" => c.speed = on,
                "reproductor" => c.player = on,
                "islas" => c.islands = on,
                "tamano" => c.small = value != "normal",
                "bloqueada" => c.locked = value == "si",
                "inicio" => c.start = on,
                "archivos" => c.files = on,
                "pantalla" => c.screen = if value == "todas" { String::new() } else { value.into() },
                "calendario" => c.month = value == "mes",
                "todas" => c.sections[0] = on,
                "anclado" => c.sections[1] = on,
                "recientes" => c.sections[2] = on,
                "posicion" => c.docked = value == "bordes",
                "encendido" => c.power = places::named(value).filter(|g| *g != Group::Whole),
                "sonido" => c.sound = places::named(value).filter(|g| *g != Group::Whole),
                "win_e" => c.win_e = on,
                "win_e26" => c.win_e26 = value == "si",
                "juegos" => c.games = on,
                "rapida" => c.quick = on,
                "rapida_orden" => c.tiles = value.into(),
                "paleta" => c.look.palette = PaletteId::named(value),
                "estilo" => c.look.style = Style::named(value),
                "paleta_fondo" => c.look.back = theme::hex(value).unwrap_or(Appearance::default().back),
                "paleta_acento" => c.look.accent = theme::hex(value).unwrap_or(Appearance::default().accent),
                "paleta_intensidad" => c.look.intensity = theme::snap(value, INTENSITIES, Appearance::default().intensity),
                "paleta_opacidad" => c.look.opacity = theme::snap(value, OPACITIES, Appearance::default().opacity),
                _ => {}
            }
        }
    }

    /// Una opción tal como se escribe en el .ini; vacía si no existe.
    pub fn value(&self, key: &str) -> String {
        let text = self.text();
        let found = text.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| *k == key);
        found.map(|(_, v)| v.to_string()).unwrap_or_default()
    }

    fn text(&self) -> String {
        let theme = match self.theme {
            ThemeMode::Auto => "auto",
            ThemeMode::Light => "claro",
            ThemeMode::Dark => "oscuro",
        };
        let b = |on: bool| if on { "si" } else { "no" };
        format!(
            "tema={theme}\nvistas={}\nocultar={}\nflotante={}\nmonitor={}\nbandeja={}\nred={}\nvelocidad={}\nreproductor={}\nislas={}\ntamano={}\nbloqueada={}\ninicio={}\narchivos={}\npantalla={}\ncalendario={}\ntodas={}\nanclado={}\nrecientes={}\nposicion={}\nencendido={}\nsonido={}\nwin_e={}\nwin_e26={}\njuegos={}\nrapida={}\nrapida_orden={}\npaleta={}\nestilo={}\npaleta_fondo=#{:06x}\npaleta_acento=#{:06x}\npaleta_intensidad={}\npaleta_opacidad={}\n",
            b(self.previews), b(self.autohide), b(self.floating), b(self.monitor),
            b(self.tray), b(self.network), b(self.speed), b(self.player), b(self.islands),
            if self.small { "pequeno" } else { "normal" }, b(self.locked), b(self.start), b(self.files),
            if self.screen.is_empty() { "todas" } else { &self.screen }, if self.month { "mes" } else { "semana" },
            b(self.sections[0]), b(self.sections[1]), b(self.sections[2]),
            if self.docked { "bordes" } else { "libre" }, self.power.map_or("inicio", places::name),
            self.sound.map_or("desplegable", places::name), b(self.win_e), b(self.win_e26), b(self.games),
            b(self.quick), self.tiles,
            self.look.palette.key(), self.look.style.key(), self.look.back, self.look.accent,
            self.look.intensity, self.look.opacity,
        )
    }

    /// Devuelve si se ha podido.
    pub fn save(&self) -> bool {
        beside_exe(FILE).is_some_and(|path| std::fs::write(path, self.text()).is_ok())
    }

    /// Hace un cambio, escrito como en el .ini, y lo guarda. Devuelve si se ha podido.
    pub fn put(&mut self, line: &str) -> bool {
        self.read(line);
        self.save()
    }
}

impl ThemeMode {
    pub fn is_light(self) -> bool {
        // La versión de prueba puede fingir que Windows está en claro, sin cambiarlo
        if cfg!(feature = "prueba") && self == Self::Auto && beside_exe("windows-claro").is_some_and(|p| p.exists()) {
            return true;
        }
        match self {
            Self::Light => true,
            Self::Dark => false,
            Self::Auto => reg_dword(PERSONALIZE, "SystemUsesLightTheme") == Some(1),
        }
    }
}

/// Color de énfasis elegido en Windows. El registro lo guarda como 0xAABBGGRR.
pub fn accent() -> Color {
    let abgr = reg_dword(r"Software\Microsoft\Windows\DWM", "AccentColor").unwrap_or(0xFFD47800);
    rgba(abgr_to_rgb(abgr), 1.0)
}

fn abgr_to_rgb(c: u32) -> u32 {
    ((c & 0xff) << 16) | (c & 0xff00) | ((c >> 16) & 0xff)
}

/// Alineación de la barra original: centrada salvo que se haya puesto a la izquierda.
pub fn centered() -> bool {
    reg_dword(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced", "TaskbarAl") != Some(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_on_unless_the_ini_says_no() {
        assert_eq!(Config::parse("tema = claro").theme, ThemeMode::Light);
        assert_eq!(Config::parse("tema=???").theme, ThemeMode::Auto);
        let c = Config::parse("tema=oscuro\r\nvistas=no\nocultar = no\nred=no\n");
        assert_eq!((c.theme, c.previews, c.autohide, c.network), (ThemeMode::Dark, false, false, false));
        assert!(c.floating && c.monitor && c.tray && c.speed && c.player && c.islands && c.small && c.files && !c.locked);
    }

    #[test]
    fn config_survives_a_round_trip() {
        let c = Config { theme: ThemeMode::Light, autohide: false, tray: false, speed: false, small: false, islands: false, locked: true, start: false, files: false, screen: r"\\?\DISPLAY#GSM5B08#5&2a=b&0&UID43#{e6f0}".into(), month: true, sections: [true, false, false], docked: true, power: Some(Group::Left), sound: Some(Group::Apps), win_e: false, games: false, quick: false, tiles: "red,-tema".into(), ..Config::parse("") };
        assert_eq!(Config::parse(&c.text()), c);
        // Con los ajustes de la 0.10 todo sigue como estaba
        let old = Config::parse("tema=auto\ninicio=si\narchivos=si\n");
        assert_eq!((old.screen.as_str(), old.month, old.sections), ("", false, [true; 3]));
        assert_eq!(Config::parse(&old.text()), old);
        // Y con los de la 0.11: islas libres y encendido en Inicio; Win+E, con nuestro explorador
        assert_eq!((old.docked, old.power, old.win_e), (false, None, true));
        // Y con los de la 0.13: el panel propio, con todos sus botones
        assert_eq!((old.quick, old.tiles.as_str()), (true, ""));
        // Y con los de la 0.17: el sonido, en el desplegable
        assert_eq!((old.sound, old.value("sonido").as_str()), (None, "desplegable"));
        for group in [Group::Left, Group::Apps, Group::Status] {
            let c = Config { power: Some(group), ..Config::parse("") };
            assert_eq!(Config::parse(&c.text()).power, Some(group));
        }
        assert_eq!(Config::parse("encendido=entera\nencendido=nada").power, None);
    }

    #[test]
    fn one_option_changes_without_touching_the_rest() {
        let mut c = Config::parse("tema=claro\nislas=no\n");
        c.read("red=no");
        assert_eq!(c, Config { network: false, ..Config::parse("tema=claro\nislas=no\n") });
        assert_eq!((c.value("red").as_str(), c.value("islas").as_str(), c.value("nada").as_str()), ("no", "no", ""));
    }

    #[test]
    fn appearance_is_kept_and_old_files_keep_today_s_look() {
        // Un .ini de la 0.18.2, sin nada de aspecto
        assert_eq!(Config::parse("tema=oscuro\nrapida=si\n").look, Appearance::default());
        let look = Appearance { palette: PaletteId::Custom, style: Style::Glass, back: 0x0a0b0c, accent: 0xfefdfc, intensity: 40, opacity: 85 };
        let c = Config { look, ..Config::parse("") };
        assert_eq!(Config::parse(&c.text()), c);
        assert_eq!(c.value("paleta_fondo"), "#0a0b0c");
        let bad = Config::parse("paleta=rosa\nestilo=3d\npaleta_fondo=rojo\npaleta_acento=#12\npaleta_intensidad=900\npaleta_opacidad=0\n");
        assert_eq!(bad.look, Appearance { intensity: 100, opacity: 70, ..Appearance::default() });
    }

    #[test]
    fn accent_channels_are_swapped() {
        assert_eq!(abgr_to_rgb(0xFFD47800), 0x0078D4);
    }
}
