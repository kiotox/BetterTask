//! CPU, GPU y memoria, leídas con las llamadas más baratas que hay.
//!
//! La GPU se saca de los contadores del planificador gráfico, los mismos que usa
//! el Administrador de tareas: los contadores de rendimiento (PDH) cargarían
//! varios MB y tardan milisegundos en cada lectura.

use std::collections::VecDeque;
use std::time::Instant;

use windows::Wdk::Graphics::Direct3D::*;
use windows::Win32::Foundation::{FILETIME, LUID};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

pub const NAMES: [&str; 3] = ["CPU", "GPU", "RAM"];
pub const EVERY_MS: u32 = 3_000;
/// Tres minutos de historial.
pub const SAMPLES: usize = 60;

/// Un motor de una tarjeta gráfica: 3D, copia, vídeo...
struct Node {
    luid: LUID,
    id: u32,
    /// Tiempo ocupado en la última lectura, en unidades de 100 ns.
    time: i64,
    at: Instant,
    /// Uso entre las dos últimas lecturas, de 0 a 1.
    used: f64,
}

impl Node {
    fn read(&mut self) {
        let time = node_time(self.luid, self.id);
        let elapsed = (self.at.elapsed().as_nanos() / 100).max(1) as f64;
        self.used = ((time - self.time) as f64 / elapsed).clamp(0.0, 1.0);
        (self.time, self.at) = (time, Instant::now());
    }
}

pub struct Perf {
    /// (inactivo, total)
    cpu: (u64, u64),
    /// Motores que se han usado alguna vez, el más usado primero.
    nodes: Vec<Node>,
    turn: usize,
    pub now: [u8; 3],
    pub history: VecDeque<[u8; 3]>,
}

impl Perf {
    pub fn new() -> Self {
        Self {
            cpu: (0, 0),
            nodes: Vec::new(),
            turn: 0,
            now: [0, 0, memory()],
            history: VecDeque::with_capacity(SAMPLES),
        }
    }

    /// Punto de partida: tras una pausa no se promedia el tiempo sin medir.
    pub fn baseline(&mut self) {
        self.cpu = cpu_times();
        self.nodes = nodes();
    }

    /// Mide y devuelve si ha cambiado algún porcentaje.
    pub fn sample(&mut self) -> bool {
        let cpu = cpu_times();
        let used = busy(self.cpu, cpu);
        self.cpu = cpu;

        // Cada lectura cuesta unos 0,4 ms de controlador: se leen siempre los motores
        // con trabajo y los demás por turnos, dos cada vez.
        let rest = self.nodes.len().saturating_sub(1).max(1);
        let turns = [1 + self.turn % rest, 1 + (self.turn + 1) % rest];
        self.turn = (self.turn + 2) % rest;
        for (i, node) in self.nodes.iter_mut().enumerate() {
            if i == 0 || node.used > 0.03 || turns.contains(&i) {
                node.read();
            }
        }
        // Como el Administrador de tareas: manda el motor más ocupado.
        let gpu = self.nodes.iter().map(|n| n.used).fold(0.0, f64::max);
        let now = [used, (gpu * 100.0).round() as u8, memory()];
        if self.history.len() == SAMPLES {
            self.history.pop_front();
        }
        self.history.push_back(now);
        let changed = now != self.now;
        self.now = now;
        changed
    }
}

fn busy(before: (u64, u64), after: (u64, u64)) -> u8 {
    let total = after.1.saturating_sub(before.1);
    if total == 0 {
        return 0;
    }
    let idle = after.0.saturating_sub(before.0).min(total);
    ((total - idle) as f64 * 100.0 / total as f64).round() as u8
}

fn cpu_times() -> (u64, u64) {
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    let _ = unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) };
    let n = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    // El tiempo de núcleo ya incluye el inactivo
    (n(idle), n(kernel) + n(user))
}

fn memory() -> u8 {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let _ = unsafe { GlobalMemoryStatusEx(&mut status) };
    status.dwMemoryLoad.min(100) as u8
}

fn node_time(luid: LUID, node: u32) -> i64 {
    let mut q = D3DKMT_QUERYSTATISTICS { Type: D3DKMT_QUERYSTATISTICS_NODE, AdapterLuid: luid, ..Default::default() };
    q.Anonymous.QueryNode = D3DKMT_QUERYSTATISTICS_QUERY_NODE { NodeId: node };
    unsafe {
        if D3DKMTQueryStatistics(&mut q).is_err() {
            return 0;
        }
        q.QueryResult.NodeInformation.GlobalInformation.RunningTime
    }
}

fn nodes() -> Vec<Node> {
    let mut list = [D3DKMT_ADAPTERINFO::default(); 16];
    let mut all = D3DKMT_ENUMADAPTERS2 { NumAdapters: list.len() as u32, pAdapters: list.as_mut_ptr() };
    if unsafe { D3DKMTEnumAdapters2(&mut all) }.is_err() {
        return Vec::new();
    }
    let mut nodes: Vec<Node> = list
        .iter()
        .take(all.NumAdapters as usize)
        .flat_map(|a| unsafe {
            let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: a.hAdapter });
            let mut q = D3DKMT_QUERYSTATISTICS {
                Type: D3DKMT_QUERYSTATISTICS_ADAPTER,
                AdapterLuid: a.AdapterLuid,
                ..Default::default()
            };
            let count = if D3DKMTQueryStatistics(&mut q).is_ok() {
                q.QueryResult.AdapterInformation.NodeCount.min(64)
            } else {
                0
            };
            let luid = a.AdapterLuid;
            (0..count).map(move |id| Node { luid, id, time: node_time(luid, id), at: Instant::now(), used: 0.0 })
        })
        .filter(|n| n.time > 0)
        .collect();
    nodes.sort_by_key(|n| std::cmp::Reverse(n.time));
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_is_the_share_that_was_not_idle() {
        assert_eq!(busy((0, 0), (75, 100)), 25);
        assert_eq!(busy((10, 10), (10, 10)), 0);
        assert_eq!(busy((0, 0), (120, 100)), 0);
    }

    /// Con `--nocapture` enseña lo que mide y lo que cuesta medirlo.
    #[test]
    fn a_real_sample_is_cheap() {
        let mut perf = Perf::new();
        let start = Instant::now();
        perf.baseline();
        let first = start.elapsed();
        for _ in 0..3 {
            std::thread::sleep(std::time::Duration::from_millis(1000));
            let start = Instant::now();
            perf.sample();
            println!("{:?}, medir cuesta {:?} (preparar: {first:?})", perf.now, start.elapsed());
        }
        println!("motores: {:?}", perf.nodes.len());
        assert!(perf.now[2] > 0 && perf.history.len() == 3);
    }
}
