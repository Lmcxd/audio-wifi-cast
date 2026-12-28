//! awc-cli: console tool for testing the engine.
//!
//!   awc-cli list                               apps with audio
//!   awc-cli inputs                             audio inputs (microphones, line-in, USB cards)
//!   awc-cli mute <app> on|off                  mute/unmute an app on the PC
//!   awc-cli discover [--secs N]                phones that announce themselves (port 5003)
//!   awc-cli pair <id|ip> <code>                pair using the code shown on the phone
//!   awc-cli unpair <id>                        forget a paired phone
//!   awc-cli devices                            saved paired phones
//!   awc-cli info <ip>                          phone status (control 5006)
//!   awc-cli run <config.json> [--secs N] [--rec-dir DIR]
//!
//! Config (reloaded automatically when the file is saved):
//! {
//!   "sources": { "music": {"match": "Player"}, "tone": {"pid": 1234},
//!                "voice": {"input": "Microphone"} },     // input: part of the name, id or "default"
//!   "devices": {
//!     "test":   "127.0.0.1:5005",                       // unsigned (testing only)
//!     "phone":  {"id": "a1b2c3d4e5f60718"},             // paired: key from the store + discovered IP
//!                                                       // (with "id", audio is only sent if the IP passes the "alive" challenge)
//!     "other":  {"addr": "192.168.1.9:5004", "key": "<64 hex>"}
//!   },
//!   "routes":  [ {"source": "music", "device": "phone", "gain": 1.0} ]
//! }

use awc_core::discovery::{self, Discovery, AUDIO_PORT, BEACON_PORT};
use awc_core::store::{PairedDevice, Store};
use awc_core::verify::{LinkStatus, Verifier};
use awc_core::{list_audio_apps, list_inputs, proto, DestSpec, Engine, RouteSpec, SourceSpec};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::net::{SocketAddr, ToSocketAddrs};
use std::time::{Duration, Instant, SystemTime};

#[derive(Deserialize, Default)]
struct Config {
    #[serde(default)]
    sources: BTreeMap<String, SourceDef>,
    #[serde(default)]
    devices: BTreeMap<String, DeviceDef>,
    #[serde(default)]
    routes: Vec<RouteDef>,
}

#[derive(Deserialize)]
struct SourceDef {
    #[serde(rename = "match")]
    match_name: Option<String>,
    pid: Option<u32>,
    /// input device: part of the name, exact id or "default"
    input: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum DeviceDef {
    Addr(String),
    Full { addr: Option<String>, key: Option<String>, id: Option<String> },
}

#[derive(Deserialize)]
struct RouteDef {
    source: String,
    device: String,
    #[serde(default = "one")]
    gain: f32,
}

fn one() -> f32 {
    1.0
}

/// Loads the PC store and shows the warning if the file was unreadable.
fn load_store(path: &std::path::PathBuf) -> Store {
    let s = Store::load(path);
    if let Some(w) = &s.load_warning {
        eprintln!("warning: {w}");
    }
    s
}

fn cmd_list() {
    match list_audio_apps() {
        Ok(apps) if apps.is_empty() => println!("(no app with an audio session)"),
        Ok(apps) => {
            println!("{:<8} {:<22} {:<7} {:>6}  PIDs with audio", "Root PID", "App", "Active", "Peak");
            for a in apps {
                println!(
                    "{:<8} {:<22} {:<7} {:>6.3}  {:?}",
                    a.root_pid,
                    a.name,
                    if a.active { "yes" } else { "no" },
                    a.peak,
                    a.audio_pids
                );
            }
        }
        Err(e) => eprintln!("error: {e}"),
    }
}

fn cmd_inputs() {
    match list_inputs() {
        Ok(v) if v.is_empty() => println!("(no active audio input)"),
        Ok(v) => {
            println!("{:<4} {:<44} {:>6}  id", "", "Input", "Peak");
            for i in v {
                println!("{:<4} {:<44} {:>6.3}  {}", if i.is_default { "*" } else { "" }, i.name, i.peak, i.id);
            }
            println!("(* = Windows default; in the config: {{\"input\": \"part of the name\"}} or \"default\")");
        }
        Err(e) => eprintln!("error: {e}"),
    }
}

/// awc-cli mute <part-of-name> on|off
fn cmd_mute(args: &[String]) {
    let (Some(name), Some(state)) = (args.first(), args.get(1)) else {
        eprintln!("usage: awc-cli mute <app> on|off");
        return;
    };
    let mute = state == "on";
    let apps = list_audio_apps().unwrap_or_default();
    let m = name.to_lowercase();
    let pids: Vec<u32> = apps
        .iter()
        .filter(|a| a.name.to_lowercase().contains(&m))
        .flat_map(|a| a.audio_pids.clone())
        .collect();
    match awc_core::set_apps_mute(&pids, mute) {
        Ok(n) => println!("{} session(s) of {:?}: muted={}", n, pids, mute),
        Err(e) => eprintln!("error: {e}"),
    }
}

fn flag(args: &[String], n: &str) -> Option<String> {
    args.iter().position(|a| a == n).and_then(|i| args.get(i + 1)).cloned()
}

fn print_devices(d: &Discovery, store: &Store) {
    let list = d.devices();
    if list.is_empty() {
        println!("(no phone is announcing itself; open the receiver app and check the PC Firewall for UDP {BEACON_PORT})");
        return;
    }
    println!("{:<18} {:<22} {:<16} {:<8} {}", "id", "name", "IP", "online", "status");
    for i in list {
        let status = if i.paired_pc.is_empty() {
            "unpaired".to_string()
        } else if i.paired_pc == store.pc_id && store.devices.contains_key(&i.id) {
            "paired with this PC".to_string()
        } else if i.paired_pc == store.pc_id {
            "paired with this PC (key missing here)".to_string()
        } else {
            format!("paired with another PC ({})", i.paired_pc)
        };
        println!("{:<18} {:<22} {:<16} {:<8} {}", i.id, i.name, i.ip, if i.online { "yes" } else { "no" }, status);
    }
}

fn cmd_discover(args: &[String]) {
    let secs: u64 = flag(args, "--secs").and_then(|s| s.parse().ok()).unwrap_or(5);
    let d = match Discovery::start(BEACON_PORT) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("could not listen on port {BEACON_PORT}: {e}");
            return;
        }
    };
    let store = load_store(&Store::default_path());
    d.set_known(store.devices.keys().cloned());
    println!("listening for beacons for {secs} s on UDP {BEACON_PORT}...");
    std::thread::sleep(Duration::from_secs(secs));
    print_devices(&d, &store);
}

fn cmd_pair(args: &[String]) {
    let (Some(target), Some(code)) = (args.first(), args.get(1)) else {
        eprintln!("usage: awc-cli pair <id|ip> <6-digit code>");
        return;
    };
    let path = Store::default_path();
    let mut store = load_store(&path);
    // direct ip or discovered id
    let (id, name, ip, ctrl) = if target.contains('.') {
        let info = match discovery::info(target, 5006) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("could not query {target}: {e}");
                return;
            }
        };
        let id = info.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let name = info.get("name").and_then(|x| x.as_str()).unwrap_or("?").to_string();
        (id, name, target.clone(), 5006u16)
    } else {
        let d = match Discovery::start(BEACON_PORT) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("could not listen on port {BEACON_PORT}: {e}");
                return;
            }
        };
        d.set_known(store.devices.keys().cloned());
        let mut found = None;
        for _ in 0..30 {
            if let Some(i) = d.find(target) {
                found = Some(i);
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let Some(i) = found else {
            eprintln!("cannot see phone {target} (open the app and check the Firewall)");
            return;
        };
        (i.id, i.name, i.ip, i.ctrl_port)
    };
    if id.is_empty() {
        eprintln!("the phone did not report its id");
        return;
    }
    match discovery::pair(&ip, ctrl, code, &store.pc_id, &store.pc_name) {
        Ok(k) => {
            store.devices.insert(
                id.clone(),
                PairedDevice { name: name.clone(), key: proto::to_hex(&k), last_ip: ip.clone() },
            );
            match store.save(&path) {
                Ok(_) => println!("PAIRED with {name} ({id}) at {ip}. Saved to {}", path.display()),
                Err(e) => eprintln!("paired but could not save: {e}"),
            }
        }
        Err(e) => eprintln!("could not pair: {e}"),
    }
}

fn cmd_unpair(args: &[String]) {
    let Some(id) = args.first() else {
        eprintln!("usage: awc-cli unpair <id>");
        return;
    };
    let path = Store::default_path();
    let mut store = load_store(&path);
    let Some(dev) = store.devices.get(id).cloned() else {
        eprintln!("that id is not in the store");
        return;
    };
    let key = store.key_of(id).expect("invalid key in the store");
    match discovery::unpair(&dev.last_ip, 5006, &key, &store.pc_id) {
        Ok(_) => println!("the phone forgot this PC"),
        Err(e) => eprintln!("the phone did not confirm ({e}); it is removed from the local store anyway"),
    }
    store.devices.remove(id);
    if let Err(e) = store.save(&path) {
        eprintln!("could not save the store: {e}");
    }
}

fn cmd_devices() {
    let store = load_store(&Store::default_path());
    println!("this PC: {} ({})", store.pc_name, store.pc_id);
    if store.devices.is_empty() {
        println!("(no paired phones)");
    }
    for (id, d) in &store.devices {
        println!("{id}  {:<22} last IP {}", d.name, d.last_ip);
    }
}

fn cmd_info(args: &[String]) {
    let Some(ip) = args.first() else {
        eprintln!("usage: awc-cli info <ip>");
        return;
    };
    match discovery::info(ip, 5006) {
        Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap()),
        Err(e) => eprintln!("error: {e}"),
    }
}

/// Resolves the config sources to real PIDs (by fixed pid or by app name).
fn resolve_sources(cfg: &Config) -> (Vec<SourceSpec>, Vec<String>) {
    let apps = list_audio_apps().unwrap_or_default();
    let inputs = if cfg.sources.values().any(|d| d.input.is_some()) { list_inputs().unwrap_or_default() } else { Vec::new() };
    let mut ok = Vec::new();
    let mut missing = Vec::new();
    for (name, def) in &cfg.sources {
        if let Some(want) = &def.input {
            let w = want.to_lowercase();
            let hit = inputs.iter().find(|i| i.id == *want)
                .or_else(|| inputs.iter().find(|i| w == "default" && i.is_default))
                .or_else(|| inputs.iter().find(|i| i.name.to_lowercase().contains(&w)));
            match hit {
                Some(i) => ok.push(SourceSpec { name: name.clone(), pids: Vec::new(), input: Some(i.id.clone()) }),
                None => missing.push(name.clone()),
            }
            continue;
        }
        // fixed pid, or the processes with an audio session of the app that matches by name
        let pids: Vec<u32> = if let Some(p) = def.pid {
            vec![p]
        } else {
            let m = def.match_name.as_deref().unwrap_or("").to_lowercase();
            let mut v: Vec<u32> = apps
                .iter()
                .filter(|a| !m.is_empty() && a.name.to_lowercase().contains(&m))
                .flat_map(|a| a.audio_pids.clone())
                .collect();
            v.sort();
            v.dedup();
            v
        };
        if pids.is_empty() {
            missing.push(name.clone());
        } else {
            ok.push(SourceSpec { name: name.clone(), pids, input: None });
        }
    }
    (ok, missing)
}

/// Resolves the config devices (fixed address, hex key or paired id). With an id,
/// audio is only sent to an address that has passed the "alive" challenge (it does not wait for the network: until
/// then it is listed as unresolved).
fn resolve_devices(cfg: &Config, store: &Store, disc: Option<&Discovery>, verifier: &Verifier) -> (Vec<DestSpec>, Vec<String>) {
    let mut ok = Vec::new();
    let mut missing = Vec::new();
    for (name, def) in &cfg.devices {
        let (addr, key, id) = match def {
            DeviceDef::Addr(a) => {
                ok.push(DestSpec { name: name.clone(), addr: a.clone(), key: None });
                continue;
            }
            DeviceDef::Full { addr, key, id } => (addr.as_deref(), key.as_deref(), id.as_deref()),
        };
        let key_b: Option<[u8; 32]> =
            key.and_then(proto::from_hex_fixed).or_else(|| id.and_then(|i| store.key_of(i)));
        let Some(k) = key_b else {
            missing.push(name.clone());
            continue;
        };
        let Some(id) = id else {
            // address and key set by hand: not from any beacon
            match addr {
                Some(a) => ok.push(DestSpec { name: name.clone(), addr: a.to_string(), key: Some(k) }),
                None => missing.push(name.clone()),
            }
            continue;
        };
        let (status, port) = match addr {
            Some(a) => {
                let fixed = a.to_socket_addrs().ok().and_then(|mut it| it.find(SocketAddr::is_ipv4));
                let Some(sa) = fixed else {
                    missing.push(name.clone());
                    continue;
                };
                let ip = sa.ip().to_string();
                (verifier.poll(&format!("{id}@{ip}"), &k, &[(ip.clone(), true)]), sa.port())
            }
            None => {
                let addrs = disc.and_then(|d| d.find(id)).map(|i| i.addrs).unwrap_or_default();
                (verifier.poll_heard(id, &k, &addrs), AUDIO_PORT)
            }
        };
        match status {
            LinkStatus::Verified(ip) => ok.push(DestSpec { name: name.clone(), addr: format!("{ip}:{port}"), key: Some(k) }),
            LinkStatus::Verifying => missing.push(format!("{name} (verifying)")),
            LinkStatus::Unverified => missing.push(format!("{name} (not verified)")),
        }
    }
    (ok, missing)
}

fn apply(engine: &Engine, cfg: &Config, store: &Store, disc: Option<&Discovery>, verifier: &Verifier) -> Vec<String> {
    let (sources, mut missing) = resolve_sources(cfg);
    engine.set_sources(&sources);
    let (dests, miss_d) = resolve_devices(cfg, store, disc, verifier);
    missing.extend(miss_d);
    if let Err(e) = engine.set_dests(&dests) {
        eprintln!("devices: {e}");
    }
    let routes: Vec<RouteSpec> = cfg
        .routes
        .iter()
        .map(|r| RouteSpec { source: r.source.clone(), dest: r.device.clone(), gain: r.gain })
        .collect();
    for w in engine.set_routes(&routes) {
        eprintln!("warning: {w}");
    }
    missing
}

fn load(path: &str) -> Result<Config, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("could not read {path}: {e}"))?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("invalid config: {e}"))
}

fn mtime(path: &str) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn cmd_run(args: &[String]) {
    let Some(path) = args.first() else {
        eprintln!("usage: awc-cli run <config.json> [--secs N] [--rec-dir DIR]");
        return;
    };
    let secs: Option<u64> = flag(args, "--secs").and_then(|s| s.parse().ok());
    let rec_dir = flag(args, "--rec-dir");
    if let Some(d) = &rec_dir {
        let _ = std::fs::create_dir_all(d);
    }

    let engine = Engine::new();
    engine.set_record_dir(rec_dir);
    let started = Instant::now();
    let mut last_m = mtime(path);
    let mut cfg = match load(path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return;
        }
    };
    let store = load_store(&Store::default_path());
    // discovery is only needed if some device is requested by id
    let needs_disc = cfg.devices.values().any(|d| matches!(d, DeviceDef::Full { id: Some(_), addr: None, .. }));
    let disc = if needs_disc {
        match Discovery::start(BEACON_PORT) {
            Ok(d) => Some(d),
            Err(e) => {
                eprintln!("discovery not available: {e}");
                None
            }
        }
    } else {
        None
    };
    if let Some(d) = &disc {
        d.set_known(store.devices.keys().cloned());
    }
    let verifier = Verifier::new(&store.pc_id);
    let mut seen_changes = verifier.changes();
    let mut missing = apply(&engine, &cfg, &store, disc.as_ref(), &verifier);
    println!("[{:>5.1}s] config loaded", started.elapsed().as_secs_f32());
    let mut last_stats = Instant::now();
    let mut last_retry = Instant::now();

    loop {
        std::thread::sleep(Duration::from_millis(250));
        let t = started.elapsed().as_secs_f32();
        if let Some(s) = secs {
            if started.elapsed() >= Duration::from_secs(s) {
                break;
            }
        }
        let m = mtime(path);
        if m != last_m {
            last_m = m;
            std::thread::sleep(Duration::from_millis(100)); // let it finish being written
            match load(path) {
                Ok(c) => {
                    cfg = c;
                    missing = apply(&engine, &cfg, &store, disc.as_ref(), &verifier);
                    println!("[{t:>5.1}s] config RELOADED");
                }
                Err(e) => eprintln!("[{t:>5.1}s] {e} (keeping the previous one)"),
            }
        }
        // also right away when a verification changes the state of a phone
        if last_retry.elapsed() >= Duration::from_secs(2) || verifier.changes() != seen_changes {
            last_retry = Instant::now();
            seen_changes = verifier.changes();
            missing = apply(&engine, &cfg, &store, disc.as_ref(), &verifier);
        }
        if last_stats.elapsed() >= Duration::from_secs(2) {
            last_stats = Instant::now();
            let s = engine.stats();
            let mut line = format!("[{t:>5.1}s] ");
            for src in &s.sources {
                line += &format!(
                    "{}(pid {}{}) peak {:.2} | ",
                    src.name,
                    src.pid,
                    if src.failed { " FAILED" } else if src.partial { " PARTIALLY FAILED" } else if src.running { "" } else { " starting" },
                    src.peak as f32 / 32767.0
                );
            }
            for d in &s.dests {
                line += &format!("{}: {} pkts | ", d.name, d.sent_packets);
            }
            for r in &s.routes {
                line += &format!("{}->{} x{:.1} dropouts {} overflows {} | ", r.source, r.dest, r.gain, r.underruns, r.overflows);
            }
            if !missing.is_empty() {
                line += &format!("UNRESOLVED: {:?}", missing);
            }
            println!("{line}");
        }
    }
    engine.shutdown();
    println!("finished");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        Some("list") => cmd_list(),
        Some("inputs") => cmd_inputs(),
        Some("mute") => cmd_mute(&args[1..]),
        Some("discover") => cmd_discover(&args[1..]),
        Some("pair") => cmd_pair(&args[1..]),
        Some("unpair") => cmd_unpair(&args[1..]),
        Some("devices") => cmd_devices(),
        Some("info") => cmd_info(&args[1..]),
        Some("run") => cmd_run(&args[1..]),
        _ => eprintln!(
            "usage: awc-cli list | mute | discover | pair | unpair | devices | info | run <config.json> [--secs N] [--rec-dir DIR]"
        ),
    }
}
