//! Lo que suena: controles multimedia de Windows y volumen de esa aplicación.
//!
//! Todo ocurre en un hilo propio que duerme hasta que Windows avisa de un cambio o la
//! barra pide algo. Preguntar a la aplicación que suena puede tardar, y así la barra
//! nunca la espera.

use std::path::Path;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::core::{Interface, Result, HSTRING};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::{Buffer, DataReader, IRandomAccessStreamReference, InputStreamOptions};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::comun::util::process_aumid;
use crate::barra::winlist;

/// Una carátula de más tamaño no es para una barra de tareas.
const MAX_ART: u64 = 8 << 20;

pub enum Cmd {
    /// Algo ha cambiado: título, estado o aplicación.
    Refresh,
    /// Solo la posición y el volumen, con la tarjeta abierta.
    Look,
    Toggle,
    Previous,
    Next,
    Volume(f32),
    Mute(bool),
    /// Ir a este segundo.
    Seek(f64),
    /// Avisar de los saltos hechos en la propia aplicación, con la tarjeta abierta.
    Watch(bool),
    Quit,
}

/// Carátula ya recortada en cuadrado, en los dos tamaños de uso.
pub struct Art {
    pub small: (Vec<u8>, i32),
    pub big: (Vec<u8>, i32),
}

#[derive(Clone)]
pub struct Song {
    /// Identidad de la aplicación que suena.
    pub source: String,
    /// Su programa, si se ha podido averiguar.
    pub exe: String,
    pub title: HSTRING,
    pub artist: HSTRING,
    pub playing: bool,
    pub can_toggle: bool,
    pub can_previous: bool,
    pub can_next: bool,
    /// La aplicación deja ir a otro punto.
    pub can_seek: bool,
    /// Volumen de la aplicación, de 0 a 1, y si está en silencio.
    pub volume: Option<(f32, bool)>,
    pub art: Option<Arc<Art>>,
    /// Segundos.
    pub length: f64,
    position: f64,
    at: Instant,
    /// Velocidad a la que suena: 1 es la normal.
    rate: f64,
    /// Principio de la pista según la aplicación, y cuándo dijo por dónde iba.
    start: f64,
    told: i64,
}

impl Song {
    /// Por dónde va, calculado aquí sin volver a preguntar.
    pub fn position(&self) -> f64 {
        let run = if self.playing { self.at.elapsed().as_secs_f64() * self.rate } else { 0.0 };
        (self.position + run).clamp(0.0, self.length.max(0.0))
    }

    /// Las emisiones en directo no tienen duración: no hay a dónde ir.
    pub fn seekable(&self) -> bool {
        self.can_seek && self.length >= 1.0
    }

    /// Se coloca ya en ese segundo, sin esperar a que la aplicación lo confirme.
    pub fn jump(&mut self, to: f64) {
        (self.position, self.at) = (to.clamp(0.0, self.length.max(0.0)), Instant::now());
    }
}

pub struct Media {
    tx: Sender<Cmd>,
    news: Arc<Mutex<Option<Option<Song>>>>,
    target: Arc<AtomicIsize>,
    pub sizes: (i32, i32),
}

impl Media {
    /// Arranca el hilo. Avisa con el mensaje `msg` cuando haya novedades.
    pub fn start(hwnd: HWND, msg: u32, sizes: (i32, i32)) -> Self {
        let (tx, rx) = channel();
        let news = Arc::new(Mutex::new(None));
        let target = Arc::new(AtomicIsize::new(hwnd.0 as isize));
        let (tx2, news2, target2) = (tx.clone(), news.clone(), target.clone());
        std::thread::spawn(move || {
            let _ = work(rx, tx2, sizes, |song| {
                if let Ok(mut news) = news2.lock() {
                    *news = Some(song);
                }
                let hwnd = target2.load(Ordering::Relaxed);
                if hwnd != 0 {
                    unsafe {
                        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0));
                    }
                }
            });
        });
        Self { tx, news, target, sizes }
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }

    /// Lo último publicado, si no se había recogido ya.
    pub fn take(&self) -> Option<Option<Song>> {
        self.news.lock().ok()?.take()
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        self.target.store(0, Ordering::Relaxed);
        self.send(Cmd::Quit);
    }
}

/// Sesión vigilada; al soltarla deja de avisar.
struct Watched {
    session: Session,
    tokens: (i64, i64),
    /// Aviso de los cambios de posición: algunas aplicaciones lo dan sin parar.
    timeline: Option<i64>,
}

impl Watched {
    fn new(session: Session, tx: &Sender<Cmd>) -> Result<Self> {
        let (a, b) = (tx.clone(), tx.clone());
        let properties = session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = a.send(Cmd::Refresh);
            Ok(())
        }))?;
        let playback = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            let _ = b.send(Cmd::Refresh);
            Ok(())
        }))?;
        Ok(Self { session, tokens: (properties, playback), timeline: None })
    }

    fn follow(&mut self, on: bool, tx: &Sender<Cmd>) {
        if !on {
            if let Some(token) = self.timeline.take() {
                let _ = self.session.RemoveTimelinePropertiesChanged(token);
            }
        } else if self.timeline.is_none() {
            let tx = tx.clone();
            let handler = TypedEventHandler::new(move |_, _| {
                let _ = tx.send(Cmd::Look);
                Ok(())
            });
            self.timeline = self.session.TimelinePropertiesChanged(&handler).ok();
        }
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        if let Some(token) = self.timeline.take() {
            let _ = self.session.RemoveTimelinePropertiesChanged(token);
        }
        let _ = self.session.RemoveMediaPropertiesChanged(self.tokens.0);
        let _ = self.session.RemovePlaybackInfoChanged(self.tokens.1);
    }
}

fn work(rx: Receiver<Cmd>, tx: Sender<Cmd>, sizes: (i32, i32), publish: impl Fn(Option<Song>)) -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let manager = Manager::RequestAsync()?.join()?;
    let (a, b) = (tx.clone(), tx.clone());
    let tokens = (
        manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
            let _ = a.send(Cmd::Refresh);
            Ok(())
        }))?,
        manager.SessionsChanged(&TypedEventHandler::new(move |_, _| {
            let _ = b.send(Cmd::Refresh);
            Ok(())
        }))?,
    );
    let _ = tx.send(Cmd::Refresh);

    let mut watched: Option<Watched> = None;
    let mut last: Option<Song> = None;
    let mut following = false;
    // Salto pedido: a dónde, cuándo y la fecha de la última posición que dio la aplicación
    let mut sought: Option<(f64, Instant, i64)> = None;
    while let Ok(first) = rx.recv() {
        if matches!(first, Cmd::Refresh) {
            // Un cambio de canción son varios avisos seguidos
            std::thread::sleep(Duration::from_millis(60));
        }
        let (mut refresh, mut volume, mut seek, mut quit) = (false, None, None, false);
        for cmd in std::iter::once(first).chain(rx.try_iter().collect::<Vec<_>>()) {
            let session = watched.as_ref().map(|w| &w.session);
            match cmd {
                Cmd::Refresh => refresh = true,
                Cmd::Look => {}
                Cmd::Toggle => drop(session.map(|s| s.TryTogglePlayPauseAsync())),
                Cmd::Previous => drop(session.map(|s| s.TrySkipPreviousAsync())),
                Cmd::Next => drop(session.map(|s| s.TrySkipNextAsync())),
                // Al arrastrar llegan muchos: vale el último
                Cmd::Volume(v) => volume = Some(v),
                Cmd::Seek(to) => seek = Some(to),
                Cmd::Watch(on) => following = on,
                Cmd::Mute(on) => {
                    for (_, v) in volumes(last.as_ref().map_or("", |s| &s.source)) {
                        unsafe {
                            let _ = v.SetMute(on, std::ptr::null());
                        }
                    }
                }
                Cmd::Quit => quit = true,
            }
        }
        if quit {
            break;
        }
        if let (Some(v), Some(song)) = (volume, &last) {
            for (_, control) in volumes(&song.source) {
                unsafe {
                    let _ = control.SetMasterVolume(v.clamp(0.0, 1.0), std::ptr::null());
                    let _ = control.SetMute(false, std::ptr::null());
                }
            }
        }
        if let (Some(to), Some(song), Some(w)) = (seek, &last, &watched) {
            // Lo que tarda en contestar la aplicación solo lo espera este hilo
            let ticks = ((to + song.start) * 1e7) as i64;
            let done = w.session.TryChangePlaybackPositionAsync(ticks).and_then(|o| o.join()).unwrap_or(false);
            sought = done.then(|| (to, Instant::now(), song.told));
        }
        if refresh {
            let session = manager.GetCurrentSession().ok();
            if watched.as_ref().map(|w| &w.session) != session.as_ref() {
                watched = session.and_then(|s| Watched::new(s, &tx).ok());
            }
        }
        if let Some(w) = &mut watched {
            w.follow(following, &tx);
        }
        let mut song = watched.as_ref().and_then(|w| read(&w.session, last.as_ref(), refresh, sizes).ok());
        if let (Some((to, when, told)), Some(song)) = (sought, &mut song) {
            // Hasta que la aplicación cuente por dónde va, vale lo pedido
            let same = last.as_ref().is_some_and(|l| l.source == song.source && l.title == song.title);
            if same && song.told == told && when.elapsed() < Duration::from_secs(5) {
                let run = if song.playing { when.elapsed().as_secs_f64() * song.rate } else { 0.0 };
                song.jump(to + run);
            } else {
                sought = None;
            }
        }
        last = song.clone();
        publish(song);
    }
    drop(watched);
    let _ = manager.RemoveCurrentSessionChanged(tokens.0);
    let _ = manager.RemoveSessionsChanged(tokens.1);
    Ok(())
}

/// Estado de una sesión. Título y carátula solo se piden si `full`.
fn read(session: &Session, last: Option<&Song>, full: bool, sizes: (i32, i32)) -> Result<Song> {
    let source = session.SourceAppUserModelId()?.to_string();
    let last = last.filter(|l| l.source == source);
    let info = session.GetPlaybackInfo()?;
    let controls = info.Controls()?;
    let (title, artist, art) = match last.filter(|_| !full) {
        Some(l) => (l.title.clone(), l.artist.clone(), l.art.clone()),
        None => {
            let p = session.TryGetMediaPropertiesAsync()?.join()?;
            let (title, artist) = (p.Title().unwrap_or_default(), p.Artist().unwrap_or_default());
            let kept = last.filter(|l| l.title == title && l.artist == artist).and_then(|l| l.art.clone());
            let art = kept.or_else(|| artwork(&p.Thumbnail().ok()?, sizes).ok().map(Arc::new));
            (title, artist, art)
        }
    };
    let time = session.GetTimelineProperties()?;
    let seconds = |t: windows::Foundation::TimeSpan| t.Duration as f64 / 1e7;
    let start = seconds(time.StartTime()?);
    let playing = info.PlaybackStatus()? == Status::Playing;
    // La posición es de cuando la aplicación la dijo, no de ahora
    let told = time.LastUpdatedTime()?.UniversalTime;
    let rate = info.PlaybackRate().and_then(|r| r.Value()).ok().filter(|r| (0.05..=16.0).contains(r)).unwrap_or(1.0);
    let since = if playing { age(told) * rate } else { 0.0 };
    let sessions = volumes(&source);
    let exe = match last.filter(|l| !l.exe.is_empty()) {
        Some(l) => l.exe.clone(),
        None => sessions.first().map(|s| s.0.clone()).or_else(|| winlist::exe_for_aumid(&source)).unwrap_or_default(),
    };
    Ok(Song {
        volume: sessions.first().and_then(|s| level(&s.1)),
        source,
        exe,
        title,
        artist,
        art,
        playing,
        can_toggle: controls.IsPlayPauseToggleEnabled().unwrap_or(false)
            || controls.IsPlayEnabled().unwrap_or(false)
            || controls.IsPauseEnabled().unwrap_or(false),
        can_previous: controls.IsPreviousEnabled().unwrap_or(false),
        can_next: controls.IsNextEnabled().unwrap_or(false),
        can_seek: controls.IsPlaybackPositionEnabled().unwrap_or(false),
        length: seconds(time.EndTime()?) - start,
        position: seconds(time.Position()?) - start + since,
        at: Instant::now(),
        rate,
        start,
        told,
    })
}

/// Segundos desde una fecha de Windows (centenas de nanosegundos desde 1601).
fn age(date: i64) -> f64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64()) + 11_644_473_600.0;
    let age = now - date as f64 / 1e7;
    // Algunas aplicaciones no ponen la fecha
    if (0.0..86_400.0).contains(&age) { age } else { 0.0 }
}

fn artwork(source: &IRandomAccessStreamReference, (small, big): (i32, i32)) -> Result<Art> {
    let stream = source.OpenReadAsync()?.join()?;
    let size = stream.Size()?.min(MAX_ART) as u32;
    let buffer = Buffer::Create(size)?;
    let buffer = stream.ReadAsync(&buffer, size, InputStreamOptions::None)?.join()?;
    let mut bytes = vec![0u8; buffer.Length()? as usize];
    DataReader::FromBuffer(&buffer)?.ReadBytes(&mut bytes)?;
    Ok(Art { small: (square(&bytes, small, 0.15)?, small), big: (square(&bytes, big, 0.09)?, big) })
}

/// Decodifica una imagen, la reduce y se queda con el cuadrado del centro.
fn square(bytes: &[u8], size: i32, radius: f32) -> Result<Vec<u8>> {
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let (w, h) = cover(w, h, size as u32);
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(&frame, w, h, WICBitmapInterpolationModeFant)?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom,
        )?;
        let area = WICRect { X: (w as i32 - size) / 2, Y: (h as i32 - size) / 2, Width: size, Height: size };
        let mut pixels = vec![0u8; (size * size * 4) as usize];
        converter.CopyPixels(&area, size as u32 * 4, &mut pixels)?;
        round(&mut pixels, size as usize, radius * size as f32);
        Ok(pixels)
    }
}

/// Redondea las esquinas en los propios píxeles, una sola vez. El color ya va multiplicado por su opacidad.
fn round(pixels: &mut [u8], side: usize, radius: f32) {
    let edge = |v: usize| {
        let v = v.min(side - 1 - v) as f32 + 0.5;
        (radius - v).max(0.0)
    };
    for y in 0..side {
        for x in 0..side {
            let far = edge(x).hypot(edge(y));
            let keep = (radius - far + 0.5).clamp(0.0, 1.0);
            if keep < 1.0 {
                for c in &mut pixels[(y * side + x) * 4..][..4] {
                    *c = (*c as f32 * keep).round() as u8;
                }
            }
        }
    }
}

/// Tamaño con el que una imagen cubre un cuadrado sin deformarse.
fn cover(w: u32, h: u32, size: u32) -> (u32, u32) {
    let k = size as f64 / w.min(h).max(1) as f64;
    let side = |v: u32| ((v as f64 * k).round() as u32).max(size);
    (side(w), side(h))
}

// ------------------------------------------------------------------- volumen

/// Un programa que suena y su control de volumen.
type Voice = (String, ISimpleAudioVolume);

/// Controles de volumen de la aplicación: nunca el general.
fn volumes(source: &str) -> Vec<Voice> {
    if source.is_empty() {
        return Vec::new();
    }
    unsafe { sessions(source) }.unwrap_or_default()
}

unsafe fn sessions(source: &str) -> Result<Vec<Voice>> {
    let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let manager: IAudioSessionManager2 =
        devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?.Activate(CLSCTX_ALL, None)?;
    let list = manager.GetSessionEnumerator()?;
    let mut all: Vec<(u32, Voice)> = Vec::new();
    for i in 0..list.GetCount()? {
        let Ok(control) = list.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
        let pid = control.GetProcessId().unwrap_or(0);
        if pid != 0 {
            all.push((pid, (winlist::exe_of(pid), control.cast()?)));
        }
    }
    let exact = |exe: &str| {
        all.iter().map(|a| &a.1).filter(|v| v.0.eq_ignore_ascii_case(exe)).cloned().collect()
    };
    let found: Vec<_> = all
        .iter()
        .filter(|(pid, v)| belongs(source, &process_aumid(*pid).unwrap_or_default(), &v.0))
        .map(|a| a.1.clone())
        .collect();
    if !found.is_empty() {
        return Ok(found);
    }
    // Firefox y otros se identifican con un código que solo dicen sus ventanas
    Ok(winlist::exe_for_aumid(source).map(|exe| exact(&exe)).unwrap_or_default())
}

/// ¿Es este proceso de la aplicación que suena?
pub fn belongs(source: &str, aumid: &str, exe: &str) -> bool {
    let (source, exe) = (source.to_lowercase(), exe.to_lowercase());
    if exe.is_empty() {
        return false;
    }
    if source.eq_ignore_ascii_case(aumid) || source == exe {
        return true;
    }
    if let Some((family, _)) = source.split_once('!') {
        // Procesos auxiliares de una aplicación de la Tienda: misma carpeta de paquete
        return family.rsplit_once('_').is_some_and(|(name, publisher)| {
            exe.contains(&format!(r"\{name}_")) && exe.contains(&format!("__{publisher}\\"))
        });
    }
    let stem = Path::new(&exe).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let name = source.rsplit('\\').next().unwrap_or_default();
    let name = name.strip_suffix(".exe").unwrap_or(name);
    // Chrome añade el perfil a su identidad: `Chrome.Perfil1`
    name == stem || name.split('.').next() == Some(stem.as_str())
}

fn level(control: &ISimpleAudioVolume) -> Option<(f32, bool)> {
    unsafe { Some((control.GetMasterVolume().ok()?, control.GetMute().is_ok_and(|m| m.as_bool()))) }
}

/// Minutos y segundos, y horas si hacen falta.
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_app_that_plays_matches() {
        let store = r"C:\Program Files\WindowsApps\SpotifyAB.SpotifyMusic_1.314.0_x64__zpdnekdrzrea0\Spotify.exe";
        let spotify = "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify";
        assert!(belongs(spotify, spotify, store));
        assert!(belongs(spotify, "", store));
        assert!(!belongs(spotify, "", r"C:\Discord\Discord.exe"));
        let chrome = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
        assert!(belongs("Chrome", "", chrome));
        assert!(belongs("Chrome.UserData.Perfil1", "", chrome));
        assert!(belongs("Spotify.exe", "", r"C:\Users\x\Spotify\Spotify.exe"));
        assert!(!belongs("Chrome", "", r"C:\otro\chromium.exe"));
        assert!(!belongs("308046B0AF4A39CB", "", chrome));
        assert!(!belongs("Chrome", "", ""));
    }

    #[test]
    fn pictures_always_cover_the_square() {
        for (w, h) in [(300, 300), (1280, 720), (90, 1000), (1, 1), (33, 32)] {
            let (a, b) = cover(w, h, 26);
            assert!(a >= 26 && b >= 26 && a.min(b) == 26, "{w}x{h}: {a}x{b}");
        }
    }

    #[test]
    fn only_the_corners_are_rounded() {
        let mut p = vec![200u8; 26 * 26 * 4];
        round(&mut p, 26, 4.0);
        let at = |x: usize, y: usize| p[(y * 26 + x) * 4 + 3];
        assert_eq!([at(0, 0), at(25, 0), at(0, 25), at(25, 25)], [0; 4]);
        assert_eq!([at(13, 0), at(0, 13), at(13, 13), at(5, 5)], [200; 4]);
    }

    #[test]
    fn times_are_short() {
        assert_eq!([0.0, 65.4, 3725.0, -3.0].map(clock), ["0:00", "1:05", "1:02:05", "0:00"]);
    }

    /// Con `--nocapture` enseña lo que hay ahora. Solo lee: no toca la reproducción.
    #[test]
    fn a_real_look() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let Ok(manager) = Manager::RequestAsync().and_then(|o| o.join()) else { return };
        let Ok(session) = manager.GetCurrentSession() else {
            println!("sin sesión multimedia");
            return;
        };
        let start = Instant::now();
        if let Ok(song) = read(&session, None, true, (26, 64)) {
            println!(
                "origen {} exe {} suena={} salta={} ritmo {} volumen={:?} carátula={} dura {} leer {:?}",
                song.source, song.exe, song.playing, song.seekable(), song.rate, song.volume, song.art.is_some(), clock(song.length), start.elapsed()
            );
        }
    }
}
