//! Phone discovery (UDP beacons) and pairing over the control port.

use crate::proto;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const BEACON_PORT: u16 = 5003;
/// Phone ports (fixed in the protocol): audio and control.
pub const AUDIO_PORT: u16 = 5004;
pub const CTRL_PORT: u16 = 5006;
/// A phone is considered "online" if its last beacon is more recent than this.
pub const ONLINE_WINDOW: Duration = Duration::from_secs(4);
/// A phone that does not announce itself for this long is removed from the list.
const PURGE_AFTER: Duration = Duration::from_secs(60);
/// Maximum number of phones in the list (beacons are not authenticated).
const MAX_DEVICES: usize = 32;
/// Maximum length (in characters) of the texts that arrive in a beacon.
const MAX_TEXT: usize = 64;
/// Maximum number of distinct addresses remembered per id.
const MAX_ADDRS: usize = 8;
/// Control port: number of times the request is sent, and the wait after each send.
const CTRL_ATTEMPTS: usize = 4;
const CTRL_WAIT: Duration = Duration::from_millis(700);

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub ip: String,
    pub audio_port: u16,
    pub ctrl_port: u16,
    /// id of the PC it is paired with ("" if not paired)
    pub paired_pc: String,
    pub online: bool,
    /// ms since the last beacon
    pub last_seen_ms: u64,
    /// Addresses that announced this id recently (beacons are not authenticated:
    /// there may be more than one, and `ip` is only the latest one)
    pub addrs: Vec<Heard>,
}

/// An address from which an id was announced.
#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    pub ip: String,
    /// PC id stated by the last beacon from that address
    pub paired_pc: String,
}

struct Seen {
    info: DeviceInfo,
    at: Instant,
    /// announced addresses, with the time of the last beacon of each
    addrs: Vec<(Heard, Instant)>,
}

#[derive(Default)]
struct Table {
    seen: HashMap<String, Seen>,
    /// ids paired with this PC: they take priority when the list is full
    known: HashSet<String>,
}

impl Table {
    fn purge(&mut self, now: Instant) {
        self.seen.retain(|_, s| now.saturating_duration_since(s.at) < PURGE_AFTER);
    }

    /// Records a beacon. With the list full, an unknown phone is ignored; a paired one displaces
    /// the unknown one (or, if there is none, the entry) that has been silent the longest.
    fn insert(&mut self, info: DeviceInfo, now: Instant) {
        self.purge(now);
        if !self.seen.contains_key(&info.id) && self.seen.len() >= MAX_DEVICES {
            if !self.known.contains(&info.id) {
                return;
            }
            let victim = self
                .seen
                .iter()
                .min_by_key(|(id, s)| (self.known.contains(*id), s.at))
                .map(|(id, _)| id.clone());
            if let Some(v) = victim {
                self.seen.remove(&v);
            }
        }
        let mut addrs = self.seen.remove(&info.id).map(|s| s.addrs).unwrap_or_default();
        addrs.retain(|(h, at)| h.ip != info.ip && now.saturating_duration_since(*at) < ONLINE_WINDOW);
        if addrs.len() >= MAX_ADDRS {
            // the one that has been silent the longest is evicted
            if let Some(i) = (0..addrs.len()).min_by_key(|i| addrs[*i].1) {
                addrs.remove(i);
            }
        }
        addrs.push((Heard { ip: info.ip.clone(), paired_pc: info.paired_pc.clone() }, now));
        self.seen.insert(info.id.clone(), Seen { info, at: now, addrs });
    }
}

/// Strips control characters and truncates to `MAX_TEXT` characters.
fn clean_text(s: &str) -> String {
    let t: String = s.chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect();
    t.trim().to_string()
}

/// Parses a beacon; None if it is not a valid beacon (the id is 16 hex digits).
fn parse_beacon(data: &[u8], ip: String) -> Option<DeviceInfo> {
    let v: Value = serde_json::from_slice(data).ok()?;
    if v.get("awc").and_then(|x| x.as_i64()) != Some(1) {
        return None;
    }
    let id = v.get("id").and_then(|x| x.as_str())?;
    if id.len() != 16 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut name = clean_text(v.get("name").and_then(|x| x.as_str()).unwrap_or(""));
    if name.is_empty() {
        name = "?".into();
    }
    Some(DeviceInfo {
        id: id.to_string(),
        name,
        ip,
        audio_port: v.get("audio").and_then(|x| x.as_u64()).unwrap_or(5004) as u16,
        ctrl_port: v.get("ctrl").and_then(|x| x.as_u64()).unwrap_or(5006) as u16,
        paired_pc: clean_text(v.get("paired").and_then(|x| x.as_str()).unwrap_or("")),
        online: true,
        last_seen_ms: 0,
        addrs: Vec::new(),
    })
}

pub struct Discovery {
    devices: Arc<Mutex<Table>>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Discovery {
    /// Listens for beacons on `port` (normally 5003). Fails if the port is in use.
    pub fn start(port: u16) -> std::io::Result<Self> {
        let sock = UdpSocket::bind(("0.0.0.0", port))?;
        sock.set_read_timeout(Some(Duration::from_millis(300)))?;
        let devices: Arc<Mutex<Table>> = Arc::new(Mutex::new(Table::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (d2, s2) = (devices.clone(), stop.clone());
        let join = std::thread::Builder::new().name("awc-discovery".into()).spawn(move || {
            let mut buf = [0u8; 2048];
            while !s2.load(Ordering::Relaxed) {
                let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
                if let Some(info) = parse_beacon(&buf[..n], from.ip().to_string()) {
                    d2.lock().unwrap().insert(info, Instant::now());
                }
            }
        })?;
        Ok(Self { devices, stop, join: Some(join) })
    }

    /// Ids of the paired phones: they take priority when the list is full.
    pub fn set_known<I: IntoIterator<Item = String>>(&self, ids: I) {
        self.devices.lock().unwrap().known = ids.into_iter().collect();
    }

    /// Phones seen in the last minute (those that stopped announcing show up with `online = false`).
    pub fn devices(&self) -> Vec<DeviceInfo> {
        let mut t = self.devices.lock().unwrap();
        t.purge(Instant::now());
        let mut v: Vec<DeviceInfo> = t
            .seen
            .values()
            .map(|s| {
                let mut i = s.info.clone();
                i.last_seen_ms = s.at.elapsed().as_millis() as u64;
                i.online = s.at.elapsed() < ONLINE_WINDOW;
                i.addrs = s.addrs.iter().filter(|(_, at)| at.elapsed() < ONLINE_WINDOW).map(|(h, _)| h.clone()).collect();
                i
            })
            .collect();
        v.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        v
    }

    pub fn find(&self, id: &str) -> Option<DeviceInfo> {
        self.devices().into_iter().find(|d| d.id == id)
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// Request to the control port. UDP can lose datagrams: the same one is resent (the phone
/// repeats the response) and only responses from the destination address are accepted.
fn request(addr: SocketAddr, msg: &Value) -> Result<Value, String> {
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("socket: {e}"))?;
    let data = msg.to_string();
    let mut buf = [0u8; 2048];
    for _ in 0..CTRL_ATTEMPTS {
        sock.send_to(data.as_bytes(), addr).map_err(|e| format!("send: {e}"))?;
        let end = Instant::now() + CTRL_WAIT;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            sock.set_read_timeout(Some(left)).map_err(|e| e.to_string())?;
            match sock.recv_from(&mut buf) {
                Ok((n, from)) if from == addr => {
                    return serde_json::from_slice(&buf[..n]).map_err(|e| format!("invalid response: {e}"));
                }
                Ok(_) => {} // from another address: ignored
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break,
                // e.g. Windows reports an "unreachable port" this way: keep waiting
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }
    Err("the phone did not respond".to_string())
}

/// Pairs with a phone using the 6-digit code shown on its screen.
/// Returns the session key K (32 bytes).
pub fn pair(
    ip: &str,
    ctrl_port: u16,
    code: &str,
    pc_id: &str,
    pc_name: &str,
) -> Result<[u8; 32], String> {
    let addr: SocketAddr = format!("{ip}:{ctrl_port}").parse().map_err(|e| format!("address: {e}"))?;
    let n1: [u8; 16] = proto::random_bytes();
    let proof = proto::pair_proof(code, pc_id, &n1);
    let msg = json!({"t":"pair","pc":pc_id,"pcname":pc_name,"n1":proto::to_hex(&n1),"proof":proto::to_hex(&proof)});
    let r = request(addr, &msg)?;
    match r.get("t").and_then(|x| x.as_str()) {
        Some("paired") => {
            let n2: [u8; 16] = r
                .get("n2")
                .and_then(|x| x.as_str())
                .and_then(proto::from_hex_fixed)
                .ok_or("invalid n2")?;
            let k = proto::derive_key(code, &n1, &n2);
            let expect = proto::to_hex(&proto::phone_proof(&k, &n1, &n2));
            if r.get("proof").and_then(|x| x.as_str()) != Some(expect.as_str()) {
                return Err("the phone proof does not match".into());
            }
            Ok(k)
        }
        Some("error") => Err(match r.get("e").and_then(|x| x.as_str()) {
            Some("code") => "incorrect code".to_string(),
            Some("already") => "the phone is already paired (forget it first)".to_string(),
            Some(e) => format!("phone error: {e}"),
            None => "phone error".to_string(),
        }),
        _ => Err("unexpected response".into()),
    }
}

/// Asks the phone to forget this PC.
pub fn unpair(ip: &str, ctrl_port: u16, key: &[u8; 32], pc_id: &str) -> Result<(), String> {
    let addr: SocketAddr = format!("{ip}:{ctrl_port}").parse().map_err(|e| format!("address: {e}"))?;
    let mac = proto::unpair_mac(key, pc_id);
    let msg = json!({"t":"unpair","pc":pc_id,"mac":proto::to_hex(&mac)});
    let r = request(addr, &msg)?;
    match r.get("t").and_then(|x| x.as_str()) {
        Some("unpaired") => Ok(()),
        // no longer paired (e.g. the first response was lost and this one answers a resend)
        Some("error") if r.get("e").and_then(|x| x.as_str()) == Some("unpaired") => Ok(()),
        _ => Err("the phone rejected the request".into()),
    }
}

/// Address challenge: checks that whoever is at `ip` is the phone that holds the key and that
/// `ip` is an address of its own (an intermediary that forwards the challenge does not work). Apps
/// older than this message do not respond.
pub fn alive(ip: &str, ctrl_port: u16, key: &[u8; 32], pc_id: &str) -> Result<(), String> {
    let addr: SocketAddr = format!("{ip}:{ctrl_port}").parse().map_err(|e| format!("address: {e}"))?;
    let n: [u8; 16] = proto::random_bytes();
    let mac = proto::alive_request_mac(key, pc_id, &n, ip);
    let r = request(addr, &json!({"t":"alive","pc":pc_id,"ip":ip,"n":proto::to_hex(&n),"mac":proto::to_hex(&mac)}))?;
    let expect = proto::to_hex(&proto::alive_mac(key, &n, ip));
    if r.get("t").and_then(|x| x.as_str()) == Some("alive") && r.get("mac").and_then(|x| x.as_str()) == Some(expect.as_str()) {
        Ok(())
    } else {
        Err("invalid verification response".into())
    }
}

/// Detailed status of a phone (valid/rejected packets, dropouts...).
pub fn info(ip: &str, ctrl_port: u16) -> Result<Value, String> {
    let addr: SocketAddr = format!("{ip}:{ctrl_port}").parse().map_err(|e| format!("address: {e}"))?;
    request(addr, &json!({"t":"info"}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beacon(id: &str, name: &str) -> Option<DeviceInfo> {
        let m = json!({"awc":1,"id":id,"name":name,"paired":""});
        parse_beacon(m.to_string().as_bytes(), "127.0.0.1".into())
    }

    fn id(i: usize) -> String {
        format!("{i:016x}")
    }

    #[test]
    fn anuncio_valida_id_y_limpia_nombre() {
        assert!(beacon("a1b2c3d4e5f60718", "x").is_some());
        assert!(beacon("a1b2", "x").is_none());
        assert!(beacon("a1b2c3d4e5f6071z", "x").is_none());
        assert!(beacon("a1b2c3d4e5f607181", "x").is_none());
        let long = format!("ph\n\u{7}o{}", "x".repeat(200));
        let n = beacon(&id(1), &long).unwrap().name;
        assert_eq!(n.chars().count(), MAX_TEXT);
        assert!(n.starts_with("pho"));
        assert_eq!(beacon(&id(1), "\n").unwrap().name, "?");
    }

    #[test]
    fn la_lista_tiene_tope_y_prioriza_emparejados() {
        let mut t = Table::default();
        let t0 = Instant::now();
        t.known.insert(id(1000));
        for i in 0..MAX_DEVICES + 10 {
            t.insert(beacon(&id(i), "x").unwrap(), t0 + Duration::from_millis(i as u64));
        }
        assert_eq!(t.seen.len(), MAX_DEVICES);
        assert!(!t.seen.contains_key(&id(MAX_DEVICES)));
        t.insert(beacon(&id(1000), "mine").unwrap(), t0 + Duration::from_secs(1));
        assert_eq!(t.seen.len(), MAX_DEVICES);
        assert!(t.seen.contains_key(&id(1000)));
        assert!(!t.seen.contains_key(&id(0))); // the oldest one was evicted
    }

    #[test]
    fn se_recuerdan_las_direcciones_de_cada_id() {
        let mut t = Table::default();
        let t0 = Instant::now();
        let from = |ip: &str| DeviceInfo { ip: ip.into(), ..beacon(&id(1), "x").unwrap() };
        t.insert(from("192.0.2.1"), t0);
        t.insert(from("192.0.2.2"), t0 + Duration::from_millis(10));
        t.insert(from("192.0.2.1"), t0 + Duration::from_millis(20));
        let ips = |t: &Table| t.seen[&id(1)].addrs.iter().map(|(h, _)| h.ip.clone()).collect::<Vec<_>>();
        assert_eq!(ips(&t), ["192.0.2.2", "192.0.2.1"]); // no duplicates, they do not overwrite each other
        for i in 0..MAX_ADDRS * 2 {
            t.insert(from(&format!("198.51.100.{i}")), t0 + Duration::from_millis(100 + i as u64));
        }
        assert_eq!(ips(&t).len(), MAX_ADDRS);
        t.insert(from("192.0.2.1"), t0 + Duration::from_secs(20));
        assert_eq!(ips(&t), ["192.0.2.1"]); // the old ones expire
    }

    /// All over loopback: a "phone" that drops the first two requests, and an intruder.
    #[test]
    fn control_reenvia_y_solo_acepta_al_destino() {
        let phone = UdpSocket::bind("127.0.0.1:0").unwrap();
        phone.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let addr = phone.local_addr().unwrap();
        let t = std::thread::spawn(move || {
            let intruder = UdpSocket::bind("127.0.0.1:0").unwrap();
            let mut buf = [0u8; 2048];
            let mut got = Vec::new();
            for i in 0..3 {
                let (n, from) = phone.recv_from(&mut buf).unwrap();
                got.push(buf[..n].to_vec());
                if i == 2 {
                    intruder.send_to(br#"{"t":"intruder"}"#, from).unwrap();
                    std::thread::sleep(Duration::from_millis(50));
                    phone.send_to(br#"{"t":"unpaired"}"#, from).unwrap();
                }
            }
            got
        });
        let r = request(addr, &json!({"t":"unpair"})).unwrap();
        assert_eq!(r["t"], "unpaired");
        let got = t.join().unwrap();
        assert!(got.iter().all(|d| d == &got[0])); // always the same datagram
    }

    #[test]
    fn se_purgan_los_no_vistos() {
        let mut t = Table::default();
        let t0 = Instant::now();
        t.insert(beacon(&id(1), "x").unwrap(), t0);
        t.insert(beacon(&id(2), "y").unwrap(), t0 + Duration::from_secs(30));
        t.purge(t0 + PURGE_AFTER);
        assert!(!t.seen.contains_key(&id(1)));
        assert!(t.seen.contains_key(&id(2)));
    }
}
