//! Motor: fuentes (capturas por app) -> rutas (buffers) -> mezclador por dispositivo -> UDP.

use crate::capture::{spawn_capture, CaptureHandle, SourceStats, Target};
use crate::proto;
use crate::ring::RouteBuf;
use crate::wav::WavOut;
use crate::{FRAMES_PER_PKT, RATE};
use std::collections::BTreeMap;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};

#[derive(Clone, Debug, PartialEq)]
pub struct SourceSpec {
    pub name: String,
    /// Procesos a capturar (los que realmente reproducen audio). Windows no incluye a los
    /// nietos en el "arbol de procesos", asi que se capturan directamente.
    pub pids: Vec<u32>,
    /// Si esta puesto, la fuente es un dispositivo de entrada (id de endpoint) y `pids` se ignora.
    pub input: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DestSpec {
    pub name: String,
    pub addr: String,
    /// Clave de sesion del emparejamiento: con clave se envia el formato v1 firmado
    /// (docs/protocol-v1.md); sin clave, el formato viejo sin firma (solo pruebas).
    pub key: Option<[u8; 32]>,
}

#[derive(Clone, Debug)]
pub struct RouteSpec {
    pub source: String,
    pub dest: String,
    pub gain: f32,
}

struct SourceEntry {
    pids: Vec<u32>,
    input: Option<String>,
    sinks: Arc<Mutex<Vec<Arc<RouteBuf>>>>,
    stats: Arc<SourceStats>,
    handles: Vec<CaptureHandle>,
}

struct DestEntry {
    addr: String,
    key: Option<[u8; 32]>,
    sock: UdpSocket,
    seq: u32,
    sent: u64,
    routes: Vec<(String, Arc<RouteBuf>)>,
    wav: Option<WavOut>,
}

#[derive(Default)]
struct State {
    sources: BTreeMap<String, SourceEntry>,
    dests: BTreeMap<String, DestEntry>,
}

struct Shared {
    stop: AtomicBool,
    state: Mutex<State>,
    rec_dir: Mutex<Option<String>>,
}

#[derive(Debug, Clone)]
pub struct SourceStat {
    pub name: String,
    pub pid: u32,
    pub running: bool,
    pub failed: bool,
    pub frames: u64,
    /// Pico (0..32767) desde la ultima lectura de estadisticas.
    pub peak: u32,
}

#[derive(Debug, Clone)]
pub struct DestStat {
    pub name: String,
    pub addr: String,
    pub sent_packets: u64,
}

#[derive(Debug, Clone)]
pub struct RouteStat {
    pub source: String,
    pub dest: String,
    pub gain: f32,
    pub underruns: u64,
    pub overflows: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Stats {
    pub sources: Vec<SourceStat>,
    pub dests: Vec<DestStat>,
    pub routes: Vec<RouteStat>,
}

pub struct Engine {
    shared: Arc<Shared>,
    mixer: Mutex<Option<JoinHandle<()>>>,
}

fn now_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

fn sleep_until(t: Instant) {
    loop {
        let now = Instant::now();
        if now >= t {
            return;
        }
        let rem = t - now;
        if rem > Duration::from_micros(1500) {
            std::thread::sleep(rem - Duration::from_micros(1500));
        } else {
            std::hint::spin_loop();
        }
    }
}

fn mixer_loop(shared: Arc<Shared>) {
    unsafe {
        timeBeginPeriod(1);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
    }
    let tick = Duration::from_micros(FRAMES_PER_PKT as u64 * 1_000_000 / RATE as u64);
    let n = FRAMES_PER_PKT * 2;
    let mut tmp = vec![0i16; n];
    let mut acc = vec![0i32; n];
    let mut out = vec![0i16; n];
    let mut pkt: Vec<u8> = Vec::with_capacity(12 + n * 2);
    let mut next = Instant::now() + tick;

    while !shared.stop.load(Ordering::Relaxed) {
        sleep_until(next);
        next += tick;
        let now = Instant::now();
        if now > next + Duration::from_millis(20) {
            next = now + tick; // nos atrasamos mucho: no mandar rafagas para "recuperar"
        }

        let mut st = shared.state.lock().unwrap();
        for d in st.dests.values_mut() {
            if d.routes.is_empty() {
                continue;
            }
            acc.fill(0);
            for (_, buf) in &d.routes {
                buf.pop(FRAMES_PER_PKT, &mut tmp);
                let g = buf.gain();
                for i in 0..n {
                    acc[i] += (tmp[i] as f32 * g) as i32;
                }
            }
            for i in 0..n {
                out[i] = acc[i].clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            }
            if let Some(k) = &d.key {
                proto::build_audio_packet(k, d.seq, now_us(), &out, &mut pkt);
            } else {
                pkt.clear();
                pkt.extend_from_slice(&d.seq.to_le_bytes());
                pkt.extend_from_slice(&now_us().to_le_bytes());
                for v in &out {
                    pkt.extend_from_slice(&v.to_le_bytes());
                }
            }
            let _ = d.sock.send(&pkt);
            d.seq = d.seq.wrapping_add(1);
            d.sent += 1;
            if let Some(w) = d.wav.as_mut() {
                w.write_i16(&out);
            }
        }
    }
    unsafe {
        timeEndPeriod(1);
    }
}

impl Engine {
    pub fn new() -> Self {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            state: Mutex::new(State::default()),
            rec_dir: Mutex::new(None),
        });
        let s = shared.clone();
        let h = std::thread::Builder::new()
            .name("awc-mixer".into())
            .spawn(move || mixer_loop(s))
            .expect("no se pudo crear el hilo mezclador");
        Self { shared, mixer: Mutex::new(Some(h)) }
    }

    /// Carpeta donde grabar (WAV por fuente `src_<nombre>.wav` y por dispositivo
    /// `dest_<nombre>.wav`, este ultimo exactamente lo que se envia). Llamar antes de agregar.
    pub fn set_record_dir(&self, dir: Option<String>) {
        *self.shared.rec_dir.lock().unwrap() = dir;
    }

    /// Reemplaza el conjunto de fuentes (agrega las nuevas, quita las que faltan, reinicia las
    /// que cambiaron de PID). Quitar una fuente quita sus rutas.
    pub fn set_sources(&self, specs: &[SourceSpec]) {
        let rec_dir = self.shared.rec_dir.lock().unwrap().clone();
        let mut st = self.shared.state.lock().unwrap();
        let wanted: Vec<&str> = specs.iter().map(|s| s.name.as_str()).collect();
        let gone: Vec<String> = st
            .sources
            .iter()
            .filter(|(k, v)| {
                !wanted.contains(&k.as_str())
                    || specs.iter().any(|s| &s.name == *k && (s.pids != v.pids || s.input != v.input))
            })
            .map(|(k, _)| k.clone())
            .collect();
        for name in gone {
            if let Some(entry) = st.sources.remove(&name) {
                let sinks = entry.sinks.lock().unwrap().clone();
                for d in st.dests.values_mut() {
                    d.routes.retain(|(src, b)| !(src == &name && sinks.iter().any(|x| Arc::ptr_eq(x, b))));
                }
                for h in entry.handles {
                    h.stop();
                }
            }
        }
        for s in specs {
            if st.sources.contains_key(&s.name) {
                continue;
            }
            let sinks = Arc::new(Mutex::new(Vec::new()));
            let stats = Arc::new(SourceStats::default());
            let mut handles = Vec::new();
            if let Some(id) = &s.input {
                let rec = rec_dir.as_ref().map(|d| format!("{d}\\src_{}.wav", s.name));
                handles.push(spawn_capture(s.name.clone(), Target::Input(id.clone()), sinks.clone(), stats.clone(), rec));
            }
            for (i, pid) in s.pids.iter().enumerate().filter(|_| s.input.is_none()) {
                // la grabacion de diagnostico solo cubre el primer proceso de la fuente
                let rec = if i == 0 { rec_dir.as_ref().map(|d| format!("{d}\\src_{}.wav", s.name)) } else { None };
                handles.push(spawn_capture(s.name.clone(), Target::Process(*pid), sinks.clone(), stats.clone(), rec));
            }
            st.sources.insert(
                s.name.clone(),
                SourceEntry { pids: s.pids.clone(), input: s.input.clone(), sinks, stats, handles },
            );
        }
    }

    /// Reemplaza el conjunto de dispositivos destino (ip:puerto UDP).
    pub fn set_dests(&self, specs: &[DestSpec]) -> Result<(), String> {
        let rec_dir = self.shared.rec_dir.lock().unwrap().clone();
        let mut st = self.shared.state.lock().unwrap();
        let gone: Vec<String> = st
            .dests
            .iter()
            .filter(|(k, v)| !specs.iter().any(|s| &s.name == *k && s.addr == v.addr && s.key == v.key))
            .map(|(k, _)| k.clone())
            .collect();
        for name in gone {
            if let Some(d) = st.dests.remove(&name) {
                for (src, buf) in &d.routes {
                    if let Some(se) = st.sources.get(src) {
                        se.sinks.lock().unwrap().retain(|x| !Arc::ptr_eq(x, buf));
                    }
                }
                if let Some(w) = d.wav {
                    w.finish();
                }
            }
        }
        for s in specs {
            if st.dests.contains_key(&s.name) {
                continue;
            }
            let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("socket: {e}"))?;
            sock.connect(&s.addr).map_err(|e| format!("destino {} invalido: {e}", s.addr))?;
            let wav = rec_dir.as_ref().and_then(|d| WavOut::create(&format!("{d}\\dest_{}.wav", s.name)).ok());
            st.dests.insert(
                s.name.clone(),
                DestEntry { addr: s.addr.clone(), key: s.key, sock, seq: 0, sent: 0, routes: Vec::new(), wav },
            );
        }
        Ok(())
    }

    /// Reemplaza el conjunto de rutas. Devuelve avisos (rutas que apuntan a algo inexistente).
    pub fn set_routes(&self, specs: &[RouteSpec]) -> Vec<String> {
        let mut warn = Vec::new();
        let mut st = self.shared.state.lock().unwrap();
        // quitar rutas que ya no se piden
        let dest_names: Vec<String> = st.dests.keys().cloned().collect();
        for dn in &dest_names {
            let mut removed: Vec<(String, Arc<RouteBuf>)> = Vec::new();
            {
                let d = st.dests.get_mut(dn).unwrap();
                d.routes.retain(|(src, buf)| {
                    let keep = specs.iter().any(|r| &r.dest == dn && &r.source == src);
                    if !keep {
                        removed.push((src.clone(), buf.clone()));
                    }
                    keep
                });
            }
            for (src, buf) in removed {
                if let Some(se) = st.sources.get(&src) {
                    se.sinks.lock().unwrap().retain(|x| !Arc::ptr_eq(x, &buf));
                }
            }
        }
        // agregar / actualizar
        for r in specs {
            if !st.sources.contains_key(&r.source) {
                warn.push(format!("ruta {}->{}: fuente inexistente", r.source, r.dest));
                continue;
            }
            if !st.dests.contains_key(&r.dest) {
                warn.push(format!("ruta {}->{}: dispositivo inexistente", r.source, r.dest));
                continue;
            }
            let exists = st.dests[&r.dest].routes.iter().find(|(s, _)| s == &r.source).map(|(_, b)| b.clone());
            match exists {
                Some(buf) => buf.set_gain(r.gain),
                None => {
                    let buf = RouteBuf::new(r.gain);
                    st.sources[&r.source].sinks.lock().unwrap().push(buf.clone());
                    st.dests.get_mut(&r.dest).unwrap().routes.push((r.source.clone(), buf));
                }
            }
        }
        warn
    }

    pub fn stats(&self) -> Stats {
        let st = self.shared.state.lock().unwrap();
        let mut out = Stats::default();
        for (name, s) in &st.sources {
            out.sources.push(SourceStat {
                name: name.clone(),
                pid: s.pids.first().copied().unwrap_or(0),
                running: s.stats.running.load(Ordering::Relaxed),
                failed: s.stats.failed.load(Ordering::Relaxed),
                frames: s.stats.frames.load(Ordering::Relaxed),
                peak: s.stats.peak.swap(0, Ordering::Relaxed),
            });
        }
        for (name, d) in &st.dests {
            out.dests.push(DestStat { name: name.clone(), addr: d.addr.clone(), sent_packets: d.sent });
            for (src, b) in &d.routes {
                out.routes.push(RouteStat {
                    source: src.clone(),
                    dest: name.clone(),
                    gain: b.gain(),
                    underruns: b.underruns.load(Ordering::Relaxed),
                    overflows: b.overflows.load(Ordering::Relaxed),
                });
            }
        }
        out
    }

    /// Detiene todo y cierra las grabaciones.
    pub fn shutdown(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.mixer.lock().unwrap().take() {
            let _ = h.join();
        }
        let mut st = self.shared.state.lock().unwrap();
        let sources = std::mem::take(&mut st.sources);
        let dests = std::mem::take(&mut st.dests);
        drop(st);
        for (_, s) in sources {
            for h in s.handles {
                h.stop();
            }
        }
        for (_, d) in dests {
            if let Some(w) = d.wav {
                w.finish();
            }
        }
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

