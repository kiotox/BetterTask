//! Conexión activa (cable, wifi o ninguna) y velocidad de bajada y subida.
//!
//! El tipo de conexión se revisa cuando Windows avisa de un cambio. La velocidad
//! sale de los contadores de una sola interfaz, la física: así una VPN o un
//! adaptador virtual no cuentan el mismo tráfico dos veces.

use std::time::Instant;

use windows::core::{s, w, GUID, HSTRING};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::WiFi::WLAN_CONNECTION_ATTRIBUTES;
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

const ETHERNET: u32 = 6;
const WIFI: u32 = 71;
/// La señal cambia despacio: se lee una de cada tantas medidas.
const SIGNAL_EVERY: u32 = 4;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Link {
    None,
    Cable,
    /// Con el nivel de señal, de 1 a 4.
    Wifi(u8),
}

pub struct Net {
    pub link: Link,
    pub down: HSTRING,
    pub up: HSTRING,
    index: u32,
    guid: GUID,
    last: (u64, u64),
    at: Instant,
    wlan: Option<Wlan>,
    turn: u32,
}

impl Net {
    pub fn new() -> Self {
        let mut net = Self {
            link: Link::None,
            down: rate(0.0).into(),
            up: rate(0.0).into(),
            index: 0,
            guid: GUID::zeroed(),
            last: (0, 0),
            at: Instant::now(),
            wlan: None,
            turn: 0,
        };
        net.refresh();
        net
    }

    /// Averigua por dónde se sale a internet. Devuelve si cambia lo que se ve.
    pub fn refresh(&mut self) -> bool {
        let before = self.link;
        let Some(row) = active() else {
            (self.link, self.index) = (Link::None, 0);
            self.set_rates(0.0, 0.0);
            return before != self.link;
        };
        if row.InterfaceIndex != self.index {
            (self.index, self.guid) = (row.InterfaceIndex, row.InterfaceGuid);
            (self.last, self.at) = ((row.InOctets, row.OutOctets), Instant::now());
        }
        self.link = if row.Type == WIFI { Link::Wifi(self.signal()) } else { Link::Cable };
        before != self.link
    }

    /// Tras una pausa no se promedia el tiempo sin medir.
    pub fn baseline(&mut self) {
        if let Some(row) = read(self.index) {
            self.last = (row.InOctets, row.OutOctets);
        }
        self.at = Instant::now();
    }

    /// Mide la velocidad. Devuelve si cambia algún texto o la señal.
    pub fn sample(&mut self) -> bool {
        let before = self.link;
        if let Link::Wifi(_) = self.link {
            self.turn += 1;
            if self.turn % SIGNAL_EVERY == 0 {
                self.link = Link::Wifi(self.signal());
            }
        }
        let Some(row) = read(self.index) else { return self.set_rates(0.0, 0.0) };
        let secs = self.at.elapsed().as_secs_f64().max(0.001);
        let now = (row.InOctets, row.OutOctets);
        let speed = |now: u64, last: u64| now.saturating_sub(last) as f64 / secs;
        let (down, up) = (speed(now.0, self.last.0), speed(now.1, self.last.1));
        (self.last, self.at) = (now, Instant::now());
        self.set_rates(down, up) | (before != self.link)
    }

    fn set_rates(&mut self, down: f64, up: f64) -> bool {
        let (down, up) = (HSTRING::from(rate(down)), HSTRING::from(rate(up)));
        let changed = down != self.down || up != self.up;
        (self.down, self.up) = (down, up);
        changed
    }

    fn signal(&mut self) -> u8 {
        if self.wlan.is_none() {
            self.wlan = Wlan::open();
        }
        // Sin poder leerla, mejor el icono completo que uno alarmante
        self.wlan.as_ref().and_then(|w| w.quality(&self.guid)).map_or(4, bars)
    }

    pub fn describe(&self) -> &'static str {
        match self.link {
            Link::None => "Sin conexión",
            Link::Cable => "Conectado por cable",
            Link::Wifi(_) => "Conectado por wifi",
        }
    }
}

fn bars(quality: u32) -> u8 {
    (quality.min(100) / 25 + 1).min(4) as u8
}

/// Velocidad en texto corto: el ancho reservado en la barra no cambia.
fn rate(bytes: f64) -> String {
    let short = |v: f64| if v < 9.95 { format!("{v:.1}").replace('.', ",") } else { format!("{v:.0}") };
    if bytes < 999_500.0 {
        format!("{:.0} KB/s", bytes / 1e3)
    } else if bytes < 999.5e6 {
        format!("{} MB/s", short(bytes / 1e6))
    } else {
        format!("{} GB/s", short(bytes / 1e9))
    }
}

fn read(index: u32) -> Option<MIB_IF_ROW2> {
    let mut row = MIB_IF_ROW2 { InterfaceIndex: index, ..Default::default() };
    (index != 0 && unsafe { GetIfEntry2(&mut row) }.is_ok()).then_some(row)
}

/// Adaptador de verdad, no virtual ni un filtro sobre otro.
fn physical(row: &MIB_IF_ROW2) -> bool {
    let flags = row.InterfaceAndOperStatusFlags._bitfield;
    flags & 1 != 0 && flags & 2 == 0 && matches!(row.Type, ETHERNET | WIFI)
}

/// Interfaz por la que sale el tráfico. Solo consulta la tabla de rutas: no envía nada.
fn active() -> Option<MIB_IF_ROW2> {
    let row = read(best_index()?)?;
    if physical(&row) {
        return Some(row);
    }
    // VPN o conmutador virtual: por debajo va una tarjeta física
    let mut found: Option<MIB_IF_ROW2> = None;
    unsafe {
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut table).is_ok() && !table.is_null() {
            let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
            found = rows
                .iter()
                .filter(|r| physical(r) && r.OperStatus.0 == 1)
                .max_by_key(|r| r.InOctets)
                .copied();
            FreeMibTable(table as *const _);
        }
    }
    found.or(Some(row))
}

fn best_index() -> Option<u32> {
    let mut index = 0;
    unsafe {
        let mut v4 = SOCKADDR_IN { sin_family: AF_INET, ..Default::default() };
        v4.sin_addr.S_un.S_addr = u32::from_ne_bytes([8, 8, 8, 8]);
        if GetBestInterfaceEx(&v4 as *const _ as *const _, &mut index) == 0 {
            return Some(index);
        }
        let mut v6 = SOCKADDR_IN6 { sin6_family: AF_INET6, ..Default::default() };
        v6.sin6_addr.u.Byte = [0x20, 0x01, 0x48, 0x60, 0x48, 0x60, 0, 0, 0, 0, 0, 0, 0, 0, 0x88, 0x88];
        (GetBestInterfaceEx(&v6 as *const _ as *const _, &mut index) == 0).then_some(index)
    }
}

/// Pide a Windows que llame a `callback`, desde otro hilo, cuando cambie la red.
pub fn watch(callback: PIPINTERFACE_CHANGE_CALLBACK) -> HANDLE {
    let mut handle = HANDLE::default();
    unsafe {
        let _ = NotifyIpInterfaceChange(AF_UNSPEC, callback, None, false, &mut handle);
    }
    handle
}

pub fn unwatch(handle: HANDLE) {
    if !handle.is_invalid() {
        unsafe {
            let _ = CancelMibChangeNotify2(handle);
        }
    }
}

type OpenFn = unsafe extern "system" fn(u32, *const core::ffi::c_void, *mut u32, *mut HANDLE) -> u32;
type QueryFn = unsafe extern "system" fn(
    HANDLE, *const GUID, i32, *const core::ffi::c_void, *mut u32, *mut *mut core::ffi::c_void, *mut i32,
) -> u32;
type FreeFn = unsafe extern "system" fn(*const core::ffi::c_void);

/// Servicio de wifi. Se carga solo si la conexión es inalámbrica.
struct Wlan {
    handle: HANDLE,
    query: QueryFn,
    free: FreeFn,
}

impl Wlan {
    fn open() -> Option<Self> {
        unsafe {
            let library = LoadLibraryW(w!("wlanapi.dll")).ok()?;
            let open: OpenFn = std::mem::transmute(GetProcAddress(library, s!("WlanOpenHandle"))?);
            let query: QueryFn = std::mem::transmute(GetProcAddress(library, s!("WlanQueryInterface"))?);
            let free: FreeFn = std::mem::transmute(GetProcAddress(library, s!("WlanFreeMemory"))?);
            let (mut version, mut handle) = (0, HANDLE::default());
            (open(2, std::ptr::null(), &mut version, &mut handle) == 0).then_some(Self { handle, query, free })
        }
    }

    fn quality(&self, interface: &GUID) -> Option<u32> {
        const CURRENT_CONNECTION: i32 = 7;
        let (mut size, mut data) = (0u32, std::ptr::null_mut());
        unsafe {
            let failed = (self.query)(
                self.handle, interface, CURRENT_CONNECTION, std::ptr::null(), &mut size, &mut data, std::ptr::null_mut(),
            );
            if failed != 0 || data.is_null() {
                return None;
            }
            let quality = (size as usize >= size_of::<WLAN_CONNECTION_ATTRIBUTES>())
                .then(|| (*(data as *const WLAN_CONNECTION_ATTRIBUTES)).wlanAssociationAttributes.wlanSignalQuality);
            (self.free)(data);
            quality
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_stay_short() {
        assert_eq!(rate(0.0), "0 KB/s");
        assert_eq!(rate(80_300.0), "80 KB/s");
        assert_eq!(rate(1_240_000.0), "1,2 MB/s");
        assert_eq!(rate(45_000_000.0), "45 MB/s");
        assert_eq!(rate(1.25e9), "1,2 GB/s");
        for e in 0..100 {
            assert!(rate(1.26f64.powi(e)).len() <= 8 || e > 89);
        }
    }

    #[test]
    fn signal_has_four_steps() {
        assert_eq!([0, 24, 25, 60, 99, 100].map(bars), [1, 1, 2, 3, 4, 4]);
    }

    /// Con `--nocapture` enseña la conexión y lo que cuesta medirla.
    #[test]
    fn a_real_sample() {
        let mut net = Net::new();
        std::thread::sleep(std::time::Duration::from_millis(1000));
        let start = Instant::now();
        net.sample();
        let cost = start.elapsed();
        let start = Instant::now();
        net.refresh();
        println!("{:?} interfaz {} baja {} sube {}; medir {cost:?}, revisar {:?}", net.link, net.index, net.down, net.up, start.elapsed());
    }
}
