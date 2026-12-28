//! Engine: sources (per-app captures) -> routes (buffers) -> per-device mixer -> UDP.

use crate::capture::{spawn_capture, CaptureHandle, SourceStats, Target};
use crate::proto;
use crate::ring::{saturate, RouteBuf, RouteMix};
use crate::wav::WavOut;
use crate::{FRAMES_PER_PKT, RATE};
use std::collections::{BTreeMap, BTreeSet};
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
    /// Processes to capture (the ones that actually play audio). Windows does not include
    /// grandchildren in the "process tree", so they are captured directly.
    pub pids: Vec<u32>,
    /// If set, the source is an input device (endpoint id) and `pids` is ignored.
    pub input: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DestSpec {
    pub name: String,
    pub addr: String,
    /// Pairing session key: with a key, the signed v1 format is sent
    /// (docs/protocol-v1.md); without a key, the old unsigned format (testing only).
    pub key: Option<[u8; 32]>,
}

#[derive(Clone, Debug)]
pub struct RouteSpec {
    pub source: String,
    pub dest: String,
    pub gain: f32,
}

/// Wait before recreating a failed capture (the last one repeats).
const RETRY_DELAYS: [Duration; 3] = [Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(5)];
/// A capture that ran for this long starts over with the shortest wait.
const STABLE_AFTER: Duration = Duration::from_secs(10);

/// Increasing wait between retries.
#[derive(Default)]
struct Retry {
    attempts: usize,
    next_at: Option<Instant>,
}

impl Retry {
    /// Called while the capture is down; true when it is time to recreate it.
    fn due(&mut self, now: Instant) -> bool {
        match self.next_at {
            None => {
                self.next_at = Some(now + RETRY_DELAYS[self.attempts.min(RETRY_DELAYS.len() - 1)]);
                false
            }
            Some(t) if now >= t => {
                self.next_at = None;
                self.attempts += 1;
                true
            }
            Some(_) => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum CapState {
    Starting,
    Running,
    /// down, or being recreated after a failure
    Failed,
}

/// A capture (a process or an input device) of a source.
struct Capture {
    /// identifies its buffers within each route
    id: u64,
    target: Target,
    sinks: Arc<Mutex<Vec<Arc<RouteBuf>>>>,
    stats: Arc<SourceStats>,
    handle: CaptureHandle,
    started: Instant,
    retry: Retry,
}

impl Capture {
    fn is_dead(&self) -> bool {
        self.stats.failed.load(Ordering::Relaxed) || self.handle.is_finished()
    }

    fn state(&self) -> CapState {
        if self.is_dead() {
            CapState::Failed
        } else if self.stats.running.load(Ordering::Relaxed) {
            CapState::Running
        } else if self.retry.attempts > 0 {
            CapState::Failed
        } else {
            CapState::Starting
        }
    }
}

#[derive(Default)]
struct SourceEntry {
    caps: Vec<Capture>,
}

struct Route {
    source: String,
    mix: RouteMix,
}

struct DestEntry {
    addr: String,
    key: Option<[u8; 32]>,
    sock: UdpSocket,
    seq: u32,
    sent: u64,
    routes: Vec<Route>,
    wav: Option<WavOut>,
}

#[derive(Default)]
struct State {
    sources: BTreeMap<String, SourceEntry>,
    dests: BTreeMap<String, DestEntry>,
    next_capture: u64,
}

struct Shared {
    stop: AtomicBool,
    state: Mutex<State>,
    rec_dir: Mutex<Option<String>>,
}

/// Removes a route's buffers from the source's captures.
fn detach(sources: &BTreeMap<String, SourceEntry>, route: &Route) {
    let Some(se) = sources.get(&route.source) else { return };
    for c in &se.caps {
        c.sinks.lock().unwrap().retain(|x| !route.mix.parts().iter().any(|(_, b)| Arc::ptr_eq(x, b)));
    }
}

/// What has to be captured for a source (without duplicates).
fn targets_of(s: &SourceSpec) -> Vec<Target> {
    match &s.input {
        Some(id) => vec![Target::Input(id.clone())],
        None => s.pids.iter().copied().collect::<BTreeSet<u32>>().into_iter().map(Target::Process).collect(),
    }
}

/// Compares what is already being captured with what is requested: (indices to stop, targets to start).
fn diff_targets(have: &[Target], want: &[Target]) -> (Vec<usize>, Vec<Target>) {
    let stop = (0..have.len()).filter(|i| !want.contains(&have[*i])).collect();
    let start = want.iter().filter(|t| !have.contains(t)).cloned().collect();
    (stop, start)
}

/// Diagnostic file of a capture (only with the `rec` feature).
fn rec_path(dir: Option<&str>, name: &str, target: &Target, retry_id: Option<u64>) -> Option<String> {
    let dir = dir?;
    let pid = match target {
        Target::Process(p) => format!("_{p}"),
        Target::Input(_) => String::new(),
    };
    // a retry records to another file so as not to overwrite the previous one
    let again = retry_id.map(|i| format!("_r{i}")).unwrap_or_default();
    Some(format!("{dir}\\src_{name}{pid}{again}.wav"))
}

#[derive(Debug, Clone)]
pub struct SourceStat {
    pub name: String,
    pub pid: u32,
    /// at least one of its captures is running
    pub running: bool,
    /// none is running and at least one failed (it retries on its own)
    pub failed: bool,
    /// some are running and others failed
    pub partial: bool,
    pub frames: u64,
    /// Peak (0..32767) since the last stats read.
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

/// ts_us of the next round: the wall clock, but never going backwards. The phone rejects audio
/// with a timestamp earlier than one already accepted, so if Windows sets the clock back (e.g. when syncing the
/// time) it advances half a step per round until the clock catches up, and the audio does not cut out.
fn next_ts(last: u64, now: u64, tick_us: u64) -> u64 {
    now.max(last.saturating_add(tick_us / 2))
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
    let tick_us = FRAMES_PER_PKT as u64 * 1_000_000 / RATE as u64;
    let tick = Duration::from_micros(tick_us);
    let mut ts = 0u64; // lives as long as the engine: survives a destination being removed and re-added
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
            next = now + tick; // we fell far behind: do not send bursts to "catch up"
        }

        ts = next_ts(ts, now_us(), tick_us);
        let mut st = shared.state.lock().unwrap();
        for d in st.dests.values_mut() {
            if d.routes.is_empty() {
                continue;
            }
            acc.fill(0);
            for r in &d.routes {
                r.mix.mix_into(FRAMES_PER_PKT, &mut tmp, &mut acc);
            }
            saturate(&acc, &mut out);
            if let Some(k) = &d.key {
                proto::build_audio_packet(k, d.seq, ts, &out, &mut pkt);
            } else {
                pkt.clear();
                pkt.extend_from_slice(&d.seq.to_le_bytes());
                pkt.extend_from_slice(&ts.to_le_bytes());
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
            .expect("could not create the mixer thread");
        Self { shared, mixer: Mutex::new(Some(h)) }
    }

    /// Folder to record into (one WAV per capture `src_<name>[_<pid>].wav` and per device
    /// `dest_<name>.wav`, the latter being exactly what is sent). Call before adding.
    #[cfg(feature = "rec")]
    pub fn set_record_dir(&self, dir: Option<String>) {
        *self.shared.rec_dir.lock().unwrap() = dir;
    }

    /// Replaces the set of sources. Only starts the new captures and stops the ones that are
    /// no longer requested (the rest keep going without dropouts) and recreates, with increasing wait, the ones that
    /// failed: it must be called periodically. Removing a source removes its routes.
    pub fn set_sources(&self, specs: &[SourceSpec]) {
        let rec_dir = self.shared.rec_dir.lock().unwrap().clone();
        // the captures that leave are only stopped after releasing the lock (waiting for their thread
        // with the lock held would stall the mixer)
        let mut old: Vec<CaptureHandle> = Vec::new();
        {
            let mut guard = self.shared.state.lock().unwrap();
            let State { sources, dests, next_capture } = &mut *guard;
            let gone: Vec<String> =
                sources.keys().filter(|k| !specs.iter().any(|s| &s.name == *k)).cloned().collect();
            for name in gone {
                if let Some(entry) = sources.remove(&name) {
                    for d in dests.values_mut() {
                        d.routes.retain(|r| r.source != name);
                    }
                    old.extend(entry.caps.into_iter().map(|c| c.handle));
                }
            }
            let now = Instant::now();
            for (i, s) in specs.iter().enumerate() {
                if specs[..i].iter().any(|x| x.name == s.name) {
                    continue;
                }
                let entry = sources.entry(s.name.clone()).or_default();
                let have: Vec<Target> = entry.caps.iter().map(|c| c.target.clone()).collect();
                let (stop, start) = diff_targets(&have, &targets_of(s));
                for idx in stop.into_iter().rev() {
                    let c = entry.caps.remove(idx);
                    for d in dests.values_mut() {
                        for r in d.routes.iter_mut().filter(|r| r.source == s.name) {
                            r.mix.remove(c.id);
                        }
                    }
                    old.push(c.handle);
                }
                // recreate the failed ones: they keep their buffers
                for c in &mut entry.caps {
                    if !c.is_dead() {
                        if c.stats.running.load(Ordering::Relaxed) && now.duration_since(c.started) >= STABLE_AFTER {
                            c.retry = Retry::default();
                        }
                        continue;
                    }
                    if !c.retry.due(now) {
                        continue;
                    }
                    *next_capture += 1;
                    let rec = rec_path(rec_dir.as_deref(), &s.name, &c.target, Some(*next_capture));
                    c.stats = Arc::new(SourceStats::default());
                    let handle = spawn_capture(s.name.clone(), c.target.clone(), c.sinks.clone(), c.stats.clone(), rec);
                    old.push(std::mem::replace(&mut c.handle, handle));
                    c.started = now;
                }
                for target in start {
                    *next_capture += 1;
                    let id = *next_capture;
                    let mut bufs = Vec::new();
                    for d in dests.values_mut() {
                        for r in d.routes.iter_mut().filter(|r| r.source == s.name) {
                            bufs.push(r.mix.add(id));
                        }
                    }
                    let sinks = Arc::new(Mutex::new(bufs));
                    let stats = Arc::new(SourceStats::default());
                    let rec = rec_path(rec_dir.as_deref(), &s.name, &target, None);
                    let handle = spawn_capture(s.name.clone(), target.clone(), sinks.clone(), stats.clone(), rec);
                    entry.caps.push(Capture { id, target, sinks, stats, handle, started: now, retry: Retry::default() });
                }
            }
        }
        stop_all(old);
    }

    /// Replaces the set of destination devices (UDP ip:port).
    pub fn set_dests(&self, specs: &[DestSpec]) -> Result<(), String> {
        let rec_dir = self.shared.rec_dir.lock().unwrap().clone();
        let mut removed: Vec<DestEntry> = Vec::new();
        {
            let mut guard = self.shared.state.lock().unwrap();
            let st = &mut *guard;
            let gone: Vec<String> = st
                .dests
                .iter()
                .filter(|(k, v)| !specs.iter().any(|s| &s.name == *k && s.addr == v.addr && s.key == v.key))
                .map(|(k, _)| k.clone())
                .collect();
            for name in gone {
                if let Some(d) = st.dests.remove(&name) {
                    for r in &d.routes {
                        detach(&st.sources, r);
                    }
                    removed.push(d);
                }
            }
        }
        // closing their recordings waits for the disk: do it outside the lock
        drop(removed);
        let mut st = self.shared.state.lock().unwrap();
        for s in specs {
            if st.dests.contains_key(&s.name) {
                continue;
            }
            let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("socket: {e}"))?;
            sock.connect(&s.addr).map_err(|e| format!("invalid destination {}: {e}", s.addr))?;
            let wav = rec_dir.as_ref().and_then(|d| WavOut::start(format!("{d}\\dest_{}.wav", s.name)));
            st.dests.insert(
                s.name.clone(),
                DestEntry { addr: s.addr.clone(), key: s.key, sock, seq: 0, sent: 0, routes: Vec::new(), wav },
            );
        }
        Ok(())
    }

    /// Replaces the set of routes. Returns warnings (routes that point to something nonexistent).
    pub fn set_routes(&self, specs: &[RouteSpec]) -> Vec<String> {
        let mut warn = Vec::new();
        let mut guard = self.shared.state.lock().unwrap();
        let State { sources, dests, .. } = &mut *guard;
        // remove routes that are no longer requested
        for (dn, d) in dests.iter_mut() {
            d.routes.retain(|route| {
                let keep = specs.iter().any(|r| &r.dest == dn && r.source == route.source);
                if !keep {
                    detach(sources, route);
                }
                keep
            });
        }
        // add / update
        for r in specs {
            let Some(source) = sources.get(&r.source) else {
                warn.push(format!("route {}->{}: nonexistent source", r.source, r.dest));
                continue;
            };
            let Some(d) = dests.get_mut(&r.dest) else {
                warn.push(format!("route {}->{}: nonexistent device", r.source, r.dest));
                continue;
            };
            match d.routes.iter_mut().find(|x| x.source == r.source) {
                Some(x) => x.mix.gain = r.gain,
                None => {
                    let mut mix = RouteMix::new(r.gain);
                    for c in &source.caps {
                        c.sinks.lock().unwrap().push(mix.add(c.id));
                    }
                    d.routes.push(Route { source: r.source.clone(), mix });
                }
            }
        }
        warn
    }

    pub fn stats(&self) -> Stats {
        let st = self.shared.state.lock().unwrap();
        let mut out = Stats::default();
        for (name, s) in &st.sources {
            let states: Vec<CapState> = s.caps.iter().map(Capture::state).collect();
            let running = states.contains(&CapState::Running);
            let failed = states.contains(&CapState::Failed);
            out.sources.push(SourceStat {
                name: name.clone(),
                pid: match s.caps.first().map(|c| &c.target) {
                    Some(Target::Process(p)) => *p,
                    _ => 0,
                },
                running,
                failed: failed && !running,
                partial: failed && running,
                frames: s.caps.iter().map(|c| c.stats.frames.load(Ordering::Relaxed)).sum(),
                peak: s.caps.iter().map(|c| c.stats.peak.swap(0, Ordering::Relaxed)).max().unwrap_or(0),
            });
        }
        for (name, d) in &st.dests {
            out.dests.push(DestStat { name: name.clone(), addr: d.addr.clone(), sent_packets: d.sent });
            for r in &d.routes {
                out.routes.push(RouteStat {
                    source: r.source.clone(),
                    dest: name.clone(),
                    gain: r.mix.gain,
                    underruns: r.mix.underruns(),
                    overflows: r.mix.overflows(),
                });
            }
        }
        out
    }

    /// Stops everything and closes the recordings.
    pub fn shutdown(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.mixer.lock().unwrap().take() {
            let _ = h.join();
        }
        let mut st = self.shared.state.lock().unwrap();
        let sources = std::mem::take(&mut st.sources);
        let dests = std::mem::take(&mut st.dests);
        drop(st);
        stop_all(sources.into_values().flat_map(|s| s.caps).map(|c| c.handle).collect());
        drop(dests);
    }
}

/// Notifies all of them first and then waits: this way they stop in parallel.
fn stop_all(handles: Vec<CaptureHandle>) {
    for h in &handles {
        h.signal_stop();
    }
    for h in handles {
        h.stop();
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


#[cfg(test)]
mod tests {
    use super::*;

    fn procs(v: &[u32]) -> Vec<Target> {
        v.iter().map(|p| Target::Process(*p)).collect()
    }

    #[test]
    fn solo_cambian_los_pids_que_entran_o_salen() {
        let (stop, start) = diff_targets(&procs(&[1, 2, 3]), &procs(&[2, 3, 4]));
        assert_eq!(stop, vec![0]);
        assert_eq!(start, procs(&[4]));
        let (stop, start) = diff_targets(&procs(&[2, 3]), &procs(&[2, 3]));
        assert!(stop.is_empty() && start.is_empty());
    }

    #[test]
    fn objetivos_sin_repetidos_y_la_entrada_ignora_pids() {
        let mut s = SourceSpec { name: "x".into(), pids: vec![5, 1, 5], input: None };
        assert_eq!(targets_of(&s), procs(&[1, 5]));
        s.input = Some("mic".into());
        assert_eq!(targets_of(&s), vec![Target::Input("mic".into())]);
    }

    #[test]
    fn el_ts_no_retrocede_y_vuelve_al_reloj() {
        let t = 1_000_000_000u64;
        assert_eq!(next_ts(0, t, 5000), t);
        assert_eq!(next_ts(t, t + 5000, 5000), t + 5000);
        // the clock goes back 1 s
        let (mut ts, mut now) = (t, t - 1_000_000);
        for _ in 0..400 {
            now += 5000;
            let n = next_ts(ts, now, 5000);
            assert!(n > ts);
            ts = n;
        }
        assert_eq!(ts, now); // the clock has caught up
    }

    #[test]
    fn reintentos_con_espera_creciente() {
        let mut r = Retry::default();
        let mut now = Instant::now();
        for secs in [1u64, 2, 5, 5] {
            assert!(!r.due(now)); // it gets scheduled
            assert!(!r.due(now + Duration::from_millis(secs * 1000 - 1)));
            now += Duration::from_secs(secs);
            assert!(r.due(now));
        }
    }
}
