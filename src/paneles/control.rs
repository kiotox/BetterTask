//! Lo que se puede cambiar desde el panel propio: volumen, salida de audio, micrófono y brillo.
//!
//! Vive mientras el panel está abierto. El audio y las pantallas van en hilos aparte porque
//! preguntar a un monitor tarda decenas de milisegundos, y ninguno pregunta de continuo:
//! Windows avisa de los cambios de volumen, de aparatos y de modo de energía.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::comun::icons;
use crate::paneles::notices::{self, Notice};

#[cfg_attr(feature = "prueba", allow(dead_code))]
pub enum Cmd {
    /// Aparatos, programas que suenan y volumen.
    Audio,
    /// Solo el volumen general.
    Level,
    Volume(f32),
    Mute(bool),
    /// Salida por la que suena todo.
    Output(String),
    /// Micrófono que se usa.
    Input(String),
    App(String, f32),
    AppMute(String, bool),
    Mic(bool),
    Power(i32),
    /// Cómo se reparten las pantallas: 1 solo la del PC, 2 duplicar, 4 extender, 8 solo la segunda.
    Project(u32),
    Quit,
}

/// Salida de audio, o micrófono.
#[derive(Clone, PartialEq, Debug)]
pub struct Output {
    pub id: String,
    pub name: String,
    pub current: bool,
}

/// Programa que suena. Los que tienen varios procesos se mueven a la vez.
#[derive(Clone, PartialEq, Debug)]
pub struct Voice {
    /// Ruta de su .exe; vacía para los sonidos del sistema.
    pub key: String,
    pub name: String,
    pub level: f32,
    pub muted: bool,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Audio {
    /// De 0 a 1, y si está en silencio. `None` si no hay por dónde sonar.
    pub volume: Option<(f32, bool)>,
    pub outputs: Vec<Output>,
    pub inputs: Vec<Output>,
    pub apps: Vec<Voice>,
    /// Si el micrófono está en silencio. `None` si no hay micrófono.
    pub mic: Option<bool>,
}

/// Monitor que deja cambiar su brillo.
#[derive(Clone, PartialEq, Debug)]
pub struct Light {
    pub name: String,
    pub level: f32,
}

#[cfg_attr(feature = "prueba", allow(dead_code))]
pub enum News {
    Audio(Audio),
    Level(Option<(f32, bool)>),
    /// Solo si el micrófono está en silencio.
    Mic(Option<bool>),
    Lights(Vec<Light>),
    /// `None` si Windows no deja leerlas.
    Notices(Option<Vec<Notice>>),
    /// Proyectando ahora mismo, y subtítulos en directo abiertos.
    /// `screens` es el reparto de las pantallas, como en `Cmd::Project`; 0 si no se sabe.
    Extras { projecting: bool, captions: bool, screens: u32 },
    Power(&'static str),
    Icons(Vec<(String, Option<icons::Image>)>),
    /// Windows no ha hecho caso al cambiar de salida, o de micrófono.
    Refused { mic: bool },
}

/// Lleva las novedades hasta la ventana, y deja de hacerlo al cerrarse el panel.
#[derive(Clone)]
struct Post {
    tx: Sender<News>,
    target: Arc<AtomicIsize>,
    msg: u32,
}

impl Post {
    fn send(&self, news: News) {
        let hwnd = self.target.load(Ordering::Relaxed);
        if hwnd != 0 && self.tx.send(news).is_ok() {
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), self.msg, WPARAM(0), LPARAM(0));
            }
        }
    }
}

pub struct Control {
    audio: Sender<Cmd>,
    light: Sender<(usize, f32)>,
    news: Receiver<News>,
    post: Post,
}

impl Control {
    /// Avisa con el mensaje `msg` cuando haya novedades.
    pub fn start(hwnd: HWND, msg: u32) -> Self {
        let (tx, news) = channel();
        let post = Post { tx, target: Arc::new(AtomicIsize::new(hwnd.0 as isize)), msg };
        let (audio, orders) = channel();
        let (light, levels) = channel();
        let (own, to) = (audio.clone(), post.clone());
        std::thread::spawn(move || real::audio(orders, own, &|n| to.send(n)));
        let to = post.clone();
        std::thread::spawn(move || real::lights(levels, &|n| to.send(n)));
        let me = Self { audio, light, news, post };
        me.read_notices();
        me
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.audio.send(cmd);
    }

    pub fn brightness(&self, screen: usize, level: f32) {
        let _ = self.light.send((screen, level));
    }

    pub fn take(&self) -> Option<News> {
        self.news.try_recv().ok()
    }

    pub fn read_notices(&self) {
        let to = self.post.clone();
        std::thread::spawn(move || to.send(News::Notices(notices::list())));
    }

    /// Las cierra de verdad y vuelve a preguntar cuáles quedan.
    pub fn close_notices(&self, ids: Vec<u32>) {
        let to = self.post.clone();
        std::thread::spawn(move || {
            notices::close(&ids);
            to.send(News::Notices(notices::list()));
        });
    }

    /// Cada uno por su identidad o por la ruta de su .exe.
    pub fn read_icons(&self, wanted: Vec<String>, side: i32) {
        let to = self.post.clone();
        std::thread::spawn(move || {
            let list: Vec<_> = wanted
                .iter()
                .map(|key| {
                    let exe = key.contains('\\') && key.to_lowercase().ends_with(".exe");
                    let (aumid, exe) = if exe { (String::new(), key.clone()) } else { (key.clone(), String::new()) };
                    icons::Request { id: 0, aumid, exe, link: String::new() }
                })
                .collect();
            let found = icons::fetch(&list, (side, side)).unwrap_or_default();
            to.send(News::Icons(wanted.into_iter().zip(found).map(|(key, f)| (key, f.map(|f| f.small))).collect()));
        });
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        // Lo pedido antes de cerrar se hace; lo que contesten ya no le interesa a nadie
        self.post.target.store(0, Ordering::Relaxed);
        self.send(Cmd::Quit);
    }
}

/// De una ráfaga al arrastrar solo cuenta el último valor de cada control.
fn latest(cmds: Vec<Cmd>) -> Vec<Cmd> {
    let same = |a: &Cmd, b: &Cmd| match (a, b) {
        (Cmd::App(a, _), Cmd::App(b, _)) => a == b,
        (Cmd::Volume(_), Cmd::Volume(_)) | (Cmd::Audio, Cmd::Audio) | (Cmd::Level, Cmd::Level) => true,
        _ => false,
    };
    let mut out: Vec<Cmd> = Vec::new();
    for cmd in cmds {
        out.retain(|c| !same(c, &cmd));
        out.push(cmd);
    }
    out
}

/// El modo de energía que Windows está aplicando.
fn power_name(mode: i32) -> &'static str {
    match mode {
        0 => "Ahorro de batería",
        1 => "Mejor eficiencia",
        3 => "Mejor rendimiento",
        4 => "Máximo rendimiento",
        5 => "Modo de juego",
        6 => "Realidad mixta",
        _ => "Equilibrado",
    }
}

#[cfg(not(feature = "prueba"))]
mod real {
    use std::ffi::c_void;
    use std::sync::mpsc::{Receiver, Sender};

    use windows::core::{implement, w, Interface, Ref, Result, GUID, HRESULT, HSTRING, PCWSTR};
    use windows::Win32::Devices::Display::*;
    use windows::Win32::Foundation::{CloseHandle, PROPERTYKEY};
    use windows::Win32::Media::Audio::Endpoints::*;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    use windows::Win32::System::Power::*;

    use super::{latest, power_name, Audio, Cmd, Light, News, Output, Voice};
    use crate::comun::util::{from_wide, take_pwstr, wide};
    use crate::barra::{screens, winlist};

    const NAME: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };
    /// Firma nuestros cambios de volumen, para no contestarnos a nosotros mismos.
    const OURS: GUID = GUID::from_u128(0x5f1c4a0e_7d52_4b0a_9c3e_be77e47a5c14);

    /// Windows no documenta cómo cambiar la salida predeterminada; es lo que usan los demás
    /// programas que lo hacen. Si un día deja de existir, se abre la página de Sonido.
    #[windows_core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    unsafe trait IPolicyConfig: windows_core::IUnknown {
        fn mix_format(&self, id: PCWSTR, a: *mut c_void) -> HRESULT;
        fn device_format(&self, id: PCWSTR, a: i32, b: *mut c_void) -> HRESULT;
        fn reset_format(&self, id: PCWSTR) -> HRESULT;
        fn set_format(&self, id: PCWSTR, a: *mut c_void, b: *mut c_void) -> HRESULT;
        fn period(&self, id: PCWSTR, a: i32, b: *mut c_void, c: *mut c_void) -> HRESULT;
        fn set_period(&self, id: PCWSTR, a: *mut c_void) -> HRESULT;
        fn share_mode(&self, id: PCWSTR, a: *mut c_void) -> HRESULT;
        fn set_share_mode(&self, id: PCWSTR, a: *mut c_void) -> HRESULT;
        fn property(&self, id: PCWSTR, a: i32, b: *mut c_void, c: *mut c_void) -> HRESULT;
        fn set_property(&self, id: PCWSTR, a: i32, b: *mut c_void, c: *mut c_void) -> HRESULT;
        fn set_default(&self, id: PCWSTR, role: ERole) -> HRESULT;
    }
    const POLICY: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

    /// Oye los cambios hechos fuera del panel.
    #[implement(IAudioEndpointVolumeCallback, IMMNotificationClient, IAudioSessionNotification)]
    struct Ear {
        tx: Sender<Cmd>,
        /// El micrófono se vuelve a leer con todo lo demás.
        mic: bool,
    }

    impl IAudioEndpointVolumeCallback_Impl for Ear_Impl {
        fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
            if !data.is_null() && unsafe { (*data).guidEventContext } != OURS {
                let _ = self.tx.send(if self.mic { Cmd::Audio } else { Cmd::Level });
            }
            Ok(())
        }
    }

    impl IMMNotificationClient_Impl for Ear_Impl {
        fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
            let _ = self.tx.send(Cmd::Audio);
            Ok(())
        }
        fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
            Ok(())
        }
        fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
            Ok(())
        }
        fn OnDefaultDeviceChanged(&self, _: EDataFlow, _: ERole, _: &PCWSTR) -> Result<()> {
            let _ = self.tx.send(Cmd::Audio);
            Ok(())
        }
        fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
            Ok(())
        }
    }

    impl IAudioSessionNotification_Impl for Ear_Impl {
        fn OnSessionCreated(&self, _: Ref<IAudioSessionControl>) -> Result<()> {
            let _ = self.tx.send(Cmd::Audio);
            Ok(())
        }
    }

    /// Volumen de un aparato, con el oído puesto. Al soltarlo deja de avisar.
    struct Knob {
        id: String,
        volume: IAudioEndpointVolume,
        ear: IAudioEndpointVolumeCallback,
    }

    impl Knob {
        unsafe fn new(device: &IMMDevice, tx: &Sender<Cmd>, mic: bool) -> Result<Self> {
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            let ear: IAudioEndpointVolumeCallback = Ear { tx: tx.clone(), mic }.into();
            volume.RegisterControlChangeNotify(&ear)?;
            Ok(Self { id: take_pwstr(device.GetId()?), volume, ear })
        }

        fn level(&self) -> Option<(f32, bool)> {
            unsafe { Some((self.volume.GetMasterVolumeLevelScalar().ok()?, self.volume.GetMute().is_ok_and(|m| m.as_bool()))) }
        }
    }

    impl Drop for Knob {
        fn drop(&mut self) {
            unsafe {
                let _ = self.volume.UnregisterControlChangeNotify(&self.ear);
            }
        }
    }

    /// Los programas de la salida actual, y el aviso de que empieza a sonar otro.
    struct Mixer {
        manager: IAudioSessionManager2,
        ear: IAudioSessionNotification,
        voices: Vec<(Voice, Vec<ISimpleAudioVolume>)>,
    }

    impl Mixer {
        unsafe fn new(device: &IMMDevice, tx: &Sender<Cmd>) -> Result<Self> {
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            let ear: IAudioSessionNotification = Ear { tx: tx.clone(), mic: false }.into();
            manager.RegisterSessionNotification(&ear)?;
            Ok(Self { manager, ear, voices: Vec::new() })
        }

        unsafe fn read(&mut self) -> Result<()> {
            self.voices.clear();
            let list = self.manager.GetSessionEnumerator()?;
            for i in 0..list.GetCount()? {
                let Ok(control) = list.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
                if control.GetState().is_ok_and(|s| s == AudioSessionStateExpired) {
                    continue;
                }
                let system = control.IsSystemSoundsSession().0 == 0;
                let key = if system { String::new() } else { winlist::exe_of(control.GetProcessId().unwrap_or(0)) };
                if key.is_empty() && !system {
                    continue;
                }
                let Ok(volume) = control.cast::<ISimpleAudioVolume>() else { continue };
                if let Some(same) = self.voices.iter_mut().find(|v| v.0.key.eq_ignore_ascii_case(&key)) {
                    same.1.push(volume);
                    continue;
                }
                let name = if system { "Sonidos del sistema".into() } else { called(&key) };
                let level = volume.GetMasterVolume().unwrap_or(1.0);
                let muted = volume.GetMute().is_ok_and(|m| m.as_bool());
                self.voices.push((Voice { key, name, level, muted }, vec![volume]));
            }
            // Los del sistema, al final
            self.voices.sort_by_key(|v| (v.0.key.is_empty(), v.0.name.to_lowercase()));
            Ok(())
        }

        fn each(&self, key: &str, f: impl Fn(&ISimpleAudioVolume)) {
            self.voices.iter().filter(|v| v.0.key == key).flat_map(|v| &v.1).for_each(f);
        }
    }

    impl Drop for Mixer {
        fn drop(&mut self) {
            unsafe {
                let _ = self.manager.UnregisterSessionNotification(&self.ear);
            }
        }
    }

    /// Nombre del programa según su ficha, o el del archivo.
    fn called(exe: &str) -> String {
        let name = unsafe { description(exe) }.filter(|n| !n.trim().is_empty());
        name.unwrap_or_else(|| {
            let stem = std::path::Path::new(exe).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let mut letters = stem.chars();
            letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect()
        })
    }

    unsafe fn description(exe: &str) -> Option<String> {
        let path = HSTRING::from(exe);
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, data.as_mut_ptr() as *mut _).ok()?;
        let query = |what: PCWSTR| {
            let (mut at, mut len) = (std::ptr::null_mut::<c_void>(), 0u32);
            let found = VerQueryValueW(data.as_ptr() as *const _, what, &mut at, &mut len).as_bool();
            (found && !at.is_null() && len > 0).then_some((at, len as usize))
        };
        let (at, len) = query(w!("\\VarFileInfo\\Translation"))?;
        if len < 4 {
            return None;
        }
        let [lang, page] = std::ptr::read_unaligned(at as *const [u16; 2]);
        let what = wide(&format!("\\StringFileInfo\\{lang:04x}{page:04x}\\FileDescription"));
        let (at, len) = query(PCWSTR(what.as_ptr()))?;
        Some(from_wide(std::slice::from_raw_parts(at as *const u16, len)))
    }

    struct Work<'a> {
        devices: IMMDeviceEnumerator,
        tx: Sender<Cmd>,
        out: Option<Knob>,
        mic: Option<Knob>,
        mixer: Option<Mixer>,
        publish: &'a dyn Fn(News),
    }

    impl Work<'_> {
        unsafe fn read(&mut self) {
            let find = |flow| self.devices.GetDefaultAudioEndpoint(flow, eConsole).ok();
            let id = |d: &Option<IMMDevice>| d.as_ref().and_then(|d| d.GetId().ok()).map(|p| take_pwstr(p));
            let (out, mic) = (find(eRender), find(eCapture));
            let (now, mic_now) = (id(&out), id(&mic));
            if self.out.as_ref().map(|k| &k.id) != now.as_ref() {
                (self.out, self.mixer) = (None, None);
                self.out = out.as_ref().and_then(|d| Knob::new(d, &self.tx, false).ok());
                self.mixer = out.as_ref().and_then(|d| Mixer::new(d, &self.tx).ok());
            }
            if self.mic.as_ref().map(|k| &k.id) != mic_now.as_ref() {
                self.mic = None;
                self.mic = mic.as_ref().and_then(|d| Knob::new(d, &self.tx, true).ok());
            }
            if let Some(mixer) = &mut self.mixer {
                let _ = mixer.read();
            }
            (self.publish)(News::Audio(Audio {
                volume: self.out.as_ref().and_then(Knob::level),
                outputs: self.list(eRender, now.as_deref()).unwrap_or_default(),
                inputs: self.list(eCapture, mic_now.as_deref()).unwrap_or_default(),
                apps: self.mixer.iter().flat_map(|m| &m.voices).map(|v| v.0.clone()).collect(),
                mic: self.mic.as_ref().and_then(Knob::level).map(|l| l.1),
            }));
        }

        unsafe fn list(&self, flow: EDataFlow, current: Option<&str>) -> Result<Vec<Output>> {
            let list = self.devices.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
            let mut found = Vec::new();
            for i in 0..list.GetCount()? {
                let device = list.Item(i)?;
                let id = take_pwstr(device.GetId()?);
                let name = device
                    .OpenPropertyStore(STGM_READ)
                    .and_then(|s| s.GetValue(&NAME))
                    .and_then(|v| PropVariantToStringAlloc(&v))
                    .map(|p| take_pwstr(p))
                    .unwrap_or_default();
                found.push(Output { current: current == Some(id.as_str()), name, id });
            }
            Ok(found)
        }

        /// Lo hace aparato de siempre, para `flow`. Lo que va por otro para las llamadas sigue igual.
        unsafe fn choose(&mut self, flow: EDataFlow, id: &str) {
            let default = |role| self.devices.GetDefaultAudioEndpoint(flow, role).and_then(|d| d.GetId()).map(|p| take_pwstr(p)).unwrap_or_default();
            let (now, calls) = (default(eConsole), default(eCommunications));
            if let Ok(policy) = CoCreateInstance::<_, IPolicyConfig>(&POLICY, None, CLSCTX_ALL) {
                let to = HSTRING::from(id);
                let to = PCWSTR(to.as_ptr());
                let _ = policy.set_default(to, eConsole);
                let _ = policy.set_default(to, eMultimedia);
                // Quien hable por otros auriculares los sigue teniendo para las llamadas
                if calls == now {
                    let _ = policy.set_default(to, eCommunications);
                }
            }
            if default(eConsole) != id {
                (self.publish)(News::Refused { mic: flow == eCapture });
            }
            self.read();
        }

        unsafe fn obey(&mut self, cmd: Cmd) {
            match cmd {
                Cmd::Audio => self.read(),
                Cmd::Level => (self.publish)(News::Level(self.out.as_ref().and_then(Knob::level))),
                Cmd::Volume(v) => {
                    if let Some(k) = &self.out {
                        let _ = k.volume.SetMasterVolumeLevelScalar(v.clamp(0.0, 1.0), &OURS);
                    }
                }
                Cmd::Mute(on) => {
                    if let Some(k) = &self.out {
                        let _ = k.volume.SetMute(on, &OURS);
                    }
                }
                Cmd::Mic(on) => {
                    if let Some(k) = &self.mic {
                        let _ = k.volume.SetMute(on, &OURS);
                    }
                    // Lo último que llegue al panel es cómo ha quedado: puede haber una lectura
                    // anterior en camino, y de este cambio Windows no vuelve a avisar. Solo el
                    // micrófono: leerlo todo pisaría lo que se esté cambiando del sonido
                    (self.publish)(News::Mic(self.mic.as_ref().and_then(Knob::level).map(|l| l.1)));
                }
                Cmd::App(key, v) => self.mixer.iter().for_each(|m| {
                    m.each(&key, |c| {
                        let _ = c.SetMasterVolume(v.clamp(0.0, 1.0), &OURS);
                    })
                }),
                Cmd::AppMute(key, on) => self.mixer.iter().for_each(|m| {
                    m.each(&key, |c| {
                        let _ = c.SetMute(on, &OURS);
                    })
                }),
                Cmd::Output(id) => self.choose(eRender, &id),
                Cmd::Input(id) => self.choose(eCapture, &id),
                Cmd::Power(mode) => (self.publish)(News::Power(power_name(mode))),
                Cmd::Project(how) => {
                    // Lo mismo que hace Windows con Win+P, sin abrir su panel
                    let _ = SetDisplayConfig(None, None, SDC_APPLY | SET_DISPLAY_CONFIG_FLAGS(how));
                    (self.publish)(extras());
                }
                Cmd::Quit => {}
            }
        }
    }

    unsafe extern "system" fn power_changed(mode: EFFECTIVE_POWER_MODE, context: *const c_void) {
        let _ = (*(context as *const Sender<Cmd>)).send(Cmd::Power(mode.0));
    }

    pub fn audio(rx: Receiver<Cmd>, tx: Sender<Cmd>, publish: &dyn Fn(News)) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            publish(extras());
            let mut power = std::ptr::null_mut();
            let watched = PowerRegisterForEffectivePowerModeNotifications(
                EFFECTIVE_POWER_MODE_V2, Some(power_changed), Some(&tx as *const _ as *const _), &mut power,
            );
            if let Ok(devices) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) {
                let ear: IMMNotificationClient = Ear { tx: tx.clone(), mic: false }.into();
                let listening = devices.RegisterEndpointNotificationCallback(&ear).is_ok();
                let mut work = Work { devices, tx: tx.clone(), out: None, mic: None, mixer: None, publish };
                work.read();
                'open: while let Ok(first) = rx.recv() {
                    if matches!(first, Cmd::Audio) {
                        // Enchufar un aparato son varios avisos seguidos
                        std::thread::sleep(std::time::Duration::from_millis(60));
                    }
                    for cmd in latest(std::iter::once(first).chain(rx.try_iter()).collect()) {
                        if matches!(cmd, Cmd::Quit) {
                            break 'open;
                        }
                        work.obey(cmd);
                    }
                }
                if listening {
                    let _ = work.devices.UnregisterEndpointNotificationCallback(&ear);
                }
            }
            // Antes de soltar `tx`, que es lo que usa el aviso
            if watched.is_ok() {
                let _ = PowerUnregisterFromEffectivePowerModeNotifications(power);
            }
        }
    }

    /// Los que no contestan (algunos televisores y adaptadores) no salen.
    pub fn lights(rx: Receiver<(usize, f32)>, publish: &dyn Fn(News)) {
        let every = screens::monitors();
        let names = screens::names(&every);
        let mut open: Vec<(PHYSICAL_MONITOR, u32, u32)> = Vec::new();
        let mut found = Vec::new();
        unsafe {
            for (screen, name) in every.iter().zip(names) {
                let mut count = 0;
                if GetNumberOfPhysicalMonitorsFromHMONITOR(screen.monitor, &mut count).is_err() {
                    continue;
                }
                let mut list = vec![PHYSICAL_MONITOR::default(); count as usize];
                if list.is_empty() || GetPhysicalMonitorsFromHMONITOR(screen.monitor, &mut list).is_err() {
                    continue;
                }
                for monitor in list {
                    let (mut min, mut now, mut max) = (0, 0, 0);
                    if GetMonitorBrightness(monitor.hPhysicalMonitor, &mut min, &mut now, &mut max) != 0 && max > min {
                        let level = now.saturating_sub(min) as f32 / (max - min) as f32;
                        found.push(Light { name: name.clone(), level });
                        open.push((monitor, min, max));
                    } else {
                        let _ = DestroyPhysicalMonitors(&[monitor]);
                    }
                }
            }
            publish(News::Lights(found));
            while let Ok(first) = rx.recv() {
                let mut last: Vec<Option<f32>> = vec![None; open.len()];
                for (i, v) in std::iter::once(first).chain(rx.try_iter()) {
                    if let Some(l) = last.get_mut(i) {
                        *l = Some(v.clamp(0.0, 1.0));
                    }
                }
                for ((monitor, min, max), v) in open.iter().zip(last) {
                    if let Some(v) = v {
                        SetMonitorBrightness(monitor.hPhysicalMonitor, min + ((max - min) as f32 * v).round() as u32);
                    }
                }
            }
            for (monitor, ..) in open {
                let _ = DestroyPhysicalMonitors(&[monitor]);
            }
        }
    }

    unsafe fn extras() -> News {
        News::Extras { projecting: projecting(), captions: running("LiveCaptions.exe"), screens: screens() }
    }

    /// El reparto de pantallas que se está usando.
    unsafe fn screens() -> u32 {
        let (mut paths, mut modes) = (0, 0);
        if GetDisplayConfigBufferSizes(QDC_DATABASE_CURRENT, &mut paths, &mut modes).is_err() {
            return 0;
        }
        let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        let mut topology = DISPLAYCONFIG_TOPOLOGY_ID(0);
        let asked = QueryDisplayConfig(QDC_DATABASE_CURRENT, &mut paths, path.as_mut_ptr(), &mut modes, mode.as_mut_ptr(), Some(&mut topology));
        if asked.is_ok() { topology.0 as u32 } else { 0 }
    }

    unsafe fn projecting() -> bool {
        let (mut paths, mut modes) = (0, 0);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes).is_err() {
            return false;
        }
        let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, path.as_mut_ptr(), &mut modes, mode.as_mut_ptr(), None).is_ok()
            && path.iter().take(paths as usize).any(|p| p.targetInfo.outputTechnology == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_MIRACAST)
    }

    unsafe fn running(name: &str) -> bool {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(list, &mut entry).is_ok();
        let mut found = false;
        while more && !found {
            found = from_wide(&entry.szExeFile).eq_ignore_ascii_case(name);
            more = Process32NextW(list, &mut entry).is_ok();
        }
        let _ = CloseHandle(list);
        found
    }
}

/// En las pruebas nada llega a Windows: ni se leen ni se cambian los ajustes de la persona.
#[cfg(feature = "prueba")]
mod real {
    use std::sync::mpsc::{Receiver, Sender};

    use super::{latest, power_name, Audio, Cmd, Light, News, Output, Voice};
    use crate::barra::app::note;

    fn invented() -> Audio {
        let out = |id: &str, name: &str, current| Output { id: id.into(), name: name.into(), current };
        let app = |key: &str, name: &str, level, muted| Voice { key: key.into(), name: name.into(), level, muted };
        Audio {
            volume: Some((0.42, false)),
            outputs: vec![
                out("a", "Altavoces (Audio de ejemplo)", true),
                out("b", "Auriculares de prueba", false),
                out("c", "Monitor inventado (HDMI)", false),
            ],
            apps: vec![
                app(r"C:\Windows\explorer.exe", "Música de ejemplo", 0.8, false),
                app(r"C:\Windows\System32\notepad.exe", "Navegador inventado", 0.35, true),
                app("", "Sonidos del sistema", 1.0, false),
            ],
            inputs: vec![out("m", "Micrófono (Audio de ejemplo)", true), out("n", "Micrófono de los auriculares", false)],
            mic: Some(false),
        }
    }

    pub fn audio(rx: Receiver<Cmd>, _: Sender<Cmd>, publish: &dyn Fn(News)) {
        let mut now = invented();
        publish(News::Extras { projecting: true, captions: false, screens: 4 });
        publish(News::Power(power_name(3)));
        publish(News::Audio(now.clone()));
        while let Ok(first) = rx.recv() {
            for cmd in latest(std::iter::once(first).chain(rx.try_iter()).collect()) {
                match cmd {
                    Cmd::Quit => return note("panel cerrado"),
                    Cmd::Volume(v) => {
                        note(&format!("volumen {:.0}", v * 100.0));
                        now.volume = now.volume.map(|o| (v, o.1));
                    }
                    Cmd::Mute(on) => {
                        note(&format!("silencio {on}"));
                        now.volume = now.volume.map(|o| (o.0, on));
                    }
                    Cmd::Mic(on) => {
                        note(&format!("micrófono en silencio {on}"));
                        now.mic = Some(on);
                        publish(News::Mic(now.mic));
                    }
                    Cmd::Output(id) => {
                        note(&format!("salida {id}"));
                        // El monitor hace de salida que Windows no deja elegir
                        if id == "c" {
                            publish(News::Refused { mic: false });
                            continue;
                        }
                        now.outputs.iter_mut().for_each(|o| o.current = o.id == id);
                        publish(News::Audio(now.clone()));
                    }
                    Cmd::Input(id) => {
                        note(&format!("micrófono {id}"));
                        now.inputs.iter_mut().for_each(|o| o.current = o.id == id);
                        publish(News::Audio(now.clone()));
                    }
                    Cmd::App(key, v) => note(&format!("volumen de {key} {:.0}", v * 100.0)),
                    Cmd::AppMute(key, on) => note(&format!("silencio de {key} {on}")),
                    Cmd::Project(how) => {
                        note(&format!("pantallas {how}"));
                        publish(News::Extras { projecting: false, captions: false, screens: how });
                    }
                    Cmd::Audio | Cmd::Level | Cmd::Power(_) => {}
                }
            }
        }
    }

    pub fn lights(rx: Receiver<(usize, f32)>, publish: &dyn Fn(News)) {
        let light = |name: &str, level| Light { name: name.into(), level };
        publish(News::Lights(vec![light("Monitor A (principal)", 0.75), light("Monitor B", 0.5)]));
        while let Ok((i, v)) = rx.recv() {
            note(&format!("brillo {i} {:.0}", v * 100.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_only_sends_the_last_value() {
        let burst = vec![
            Cmd::Volume(0.1),
            Cmd::App("a".into(), 0.2),
            Cmd::Volume(0.3),
            Cmd::App("b".into(), 0.4),
            Cmd::App("a".into(), 0.5),
            Cmd::Mute(true),
            Cmd::Mute(false),
        ];
        let left = latest(burst);
        let text: Vec<String> = left
            .iter()
            .map(|c| match c {
                Cmd::Volume(v) => format!("v{v}"),
                Cmd::App(k, v) => format!("{k}{v}"),
                Cmd::Mute(m) => format!("{m}"),
                _ => String::new(),
            })
            .collect();
        // Los interruptores van todos, y en su orden
        assert_eq!(text, ["v0.3", "b0.4", "a0.5", "true", "false"]);
    }

    /// Solo lee, y solo dice cuántos hay: `cargo test lee_de_verdad -- --ignored --nocapture`.
    #[cfg(not(feature = "prueba"))]
    #[test]
    #[ignore = "lee el audio y las pantallas de este PC"]
    fn lee_de_verdad() {
        let (tx, rx) = channel();
        let (news, got) = channel();
        let own = tx.clone();
        let audio = std::thread::spawn(move || real::audio(rx, own, &|n| news.send(n).unwrap()));
        std::thread::sleep(std::time::Duration::from_millis(1500));
        tx.send(Cmd::Quit).unwrap();
        audio.join().unwrap();
        for n in got {
            match n {
                News::Audio(a) => println!(
                    "volumen {}, salidas {} (con nombre {}, actual {}), programas {}, micrófono {}",
                    a.volume.is_some(), a.outputs.len(), a.outputs.iter().filter(|o| !o.name.is_empty()).count(),
                    a.outputs.iter().filter(|o| o.current).count(), a.apps.len(), a.mic.is_some()
                ),
                News::Power(p) => println!("energía {p}"),
                News::Extras { projecting, captions, screens } => println!("proyectando {projecting}, subtítulos {captions}, pantallas {screens}"),
                _ => println!("otra cosa"),
            }
        }
        let (light, levels) = channel::<(usize, f32)>();
        drop(light);
        real::lights(levels, &|n| {
            if let News::Lights(l) = n {
                println!("monitores con brillo: {}", l.len());
            }
        });
    }
}
