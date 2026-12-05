//! Descubrimiento de celulares (anuncios UDP) y emparejamiento por el puerto de control.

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
/// Puertos del celular (fijos en el protocolo): audio y control.
pub const AUDIO_PORT: u16 = 5004;
pub const CTRL_PORT: u16 = 5006;
/// Un celular se considera "en linea" si su ultimo anuncio es mas reciente que esto.
pub const ONLINE_WINDOW: Duration = Duration::from_secs(4);
/// Un celular que no anuncia durante este tiempo se borra de la lista.
const PURGE_AFTER: Duration = Duration::from_secs(60);
/// Maximo de celulares en la lista (los anuncios no estan autenticados).
const MAX_DEVICES: usize = 32;
/// Largo maximo (en caracteres) de los textos que llegan en un anuncio.
const MAX_TEXT: usize = 64;
/// Maximo de direcciones distintas que se recuerdan por id.
const MAX_ADDRS: usize = 8;
/// Puerto de control: veces que se manda el pedido y espera por cada envio.
const CTRL_ATTEMPTS: usize = 4;
const CTRL_WAIT: Duration = Duration::from_millis(700);

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub ip: String,
    pub audio_port: u16,
    pub ctrl_port: u16,
    /// id de la PC con la que esta emparejado ("" si no lo esta)
    pub paired_pc: String,
    pub online: bool,
    /// ms desde el ultimo anuncio
    pub last_seen_ms: u64,
    /// Direcciones que anunciaron este id hace poco (los anuncios no estan autenticados:
    /// puede haber mas de una, y `ip` es solo la del ultimo)
    pub addrs: Vec<Heard>,
}

/// Una direccion desde la que se anuncio un id.
#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    pub ip: String,
    /// id de PC que decia el ultimo anuncio desde esa direccion
    pub paired_pc: String,
}

struct Seen {
    info: DeviceInfo,
    at: Instant,
    /// direcciones anunciadas, con la hora del ultimo anuncio de cada una
    addrs: Vec<(Heard, Instant)>,
}

#[derive(Default)]
struct Table {
    seen: HashMap<String, Seen>,
    /// ids emparejados con esta PC: tienen prioridad cuando la lista esta llena
    known: HashSet<String>,
}

impl Table {
    fn purge(&mut self, now: Instant) {
        self.seen.retain(|_, s| now.saturating_duration_since(s.at) < PURGE_AFTER);
    }

    /// Anota un anuncio. Con la lista llena, un desconocido se ignora; un emparejado desplaza
    /// al desconocido (o, si no hay, a la entrada) que hace mas que no anuncia.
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
            // sale la que hace mas que no anuncia
            if let Some(i) = (0..addrs.len()).min_by_key(|i| addrs[*i].1) {
                addrs.remove(i);
            }
        }
        addrs.push((Heard { ip: info.ip.clone(), paired_pc: info.paired_pc.clone() }, now));
        self.seen.insert(info.id.clone(), Seen { info, at: now, addrs });
    }
}

/// Quita caracteres de control y recorta a `MAX_TEXT` caracteres.
fn clean_text(s: &str) -> String {
    let t: String = s.chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect();
    t.trim().to_string()
}

/// Interpreta un anuncio; None si no es un anuncio valido (el id son 16 digitos hex).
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
    /// Escucha anuncios en `port` (normalmente 5003). Falla si el puerto esta ocupado.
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

    /// Ids de los celulares emparejados: tienen prioridad cuando la lista esta llena.
    pub fn set_known<I: IntoIterator<Item = String>>(&self, ids: I) {
        self.devices.lock().unwrap().known = ids.into_iter().collect();
    }

    /// Celulares vistos en el ultimo minuto (los que dejaron de anunciar salen con `online = false`).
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

/// Pedido al puerto de control. UDP puede perder datagramas: se reenvia el mismo (el celular
/// repite la respuesta) y solo se aceptan respuestas desde la direccion destino.
fn request(addr: SocketAddr, msg: &Value) -> Result<Value, String> {
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("socket: {e}"))?;
    let data = msg.to_string();
    let mut buf = [0u8; 2048];
    for _ in 0..CTRL_ATTEMPTS {
        sock.send_to(data.as_bytes(), addr).map_err(|e| format!("envio: {e}"))?;
        let end = Instant::now() + CTRL_WAIT;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            sock.set_read_timeout(Some(left)).map_err(|e| e.to_string())?;
            match sock.recv_from(&mut buf) {
                Ok((n, from)) if from == addr => {
                    return serde_json::from_slice(&buf[..n]).map_err(|e| format!("respuesta invalida: {e}"));
                }
                Ok(_) => {} // de otra direccion: se ignora
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break,
                // p. ej. Windows avisa asi un "puerto inalcanzable": se sigue esperando
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }
    Err("el celular no contesto".to_string())
}

/// Empareja con un celular usando el codigo de 6 digitos que muestra su pantalla.
/// Devuelve la clave de sesion K (32 bytes).
pub fn pair(
    ip: &str,
    ctrl_port: u16,
    code: &str,
    pc_id: &str,
    pc_name: &str,
) -> Result<[u8; 32], String> {
    let addr: SocketAddr = format!("{ip}:{ctrl_port}").parse().map_err(|e| format!("direccion: {e}"))?;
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
                .ok_or("n2 invalido")?;
            let k = proto::derive_key(code, &n1, &n2);
            let expect = proto::to_hex(&proto::phone_proof(&k, &n1, &n2));
            if r.get("proof").and_then(|x| x.as_str()) != Some(expect.as_str()) {
                return Err("la prueba del celular no coincide".into());
            }
            Ok(k)
        }
        Some("error") => Err(match r.get("e").and_then(|x| x.as_str()) {
            Some("code") => "codigo incorrecto".to_string(),
            Some("already") => "el celular ya esta emparejado (olvidalo primero)".to_string(),
            Some(e) => format!("error del celular: {e}"),
            None => "error del celular".to_string(),
        }),
        _ => Err("respuesta inesperada".into()),
    }
}

/// Pide al celular que olvide esta PC.
pub fn unpair(ip: &str, ctrl_port: u16, key: &[u8; 32], pc_id: &str) -> Result<(), String> {
    let addr: SocketAddr = format!("{ip}:{ctrl_port}").parse().map_err(|e| format!("direccion: {e}"))?;
    let mac = proto::unpair_mac(key, pc_id);
    let msg = json!({"t":"unpair","pc":pc_id,"mac":proto::to_hex(&mac)});
    let r = request(addr, &msg)?;
    match r.get("t").and_then(|x| x.as_str()) {
        Some("unpaired") => Ok(()),
        // ya no esta emparejado (p. ej. se perdio la primera respuesta y esta es a un reenvio)
        Some("error") if r.get("e").and_then(|x| x.as_str()) == Some("unpaired") => Ok(()),
        _ => Err("el celular rechazo el pedido".into()),
    }
}

/// Desafio de direccion: comprueba que quien esta en `ip` es el celular que tiene la clave y que
/// `ip` es una direccion suya (un intermediario que reenvie el desafio no sirve). Las apps
/// anteriores a este mensaje no contestan.
pub fn alive(ip: &str, ctrl_port: u16, key: &[u8; 32], pc_id: &str) -> Result<(), String> {
    let addr: SocketAddr = format!("{ip}:{ctrl_port}").parse().map_err(|e| format!("direccion: {e}"))?;
    let n: [u8; 16] = proto::random_bytes();
    let mac = proto::alive_request_mac(key, pc_id, &n, ip);
    let r = request(addr, &json!({"t":"alive","pc":pc_id,"ip":ip,"n":proto::to_hex(&n),"mac":proto::to_hex(&mac)}))?;
    let expect = proto::to_hex(&proto::alive_mac(key, &n, ip));
    if r.get("t").and_then(|x| x.as_str()) == Some("alive") && r.get("mac").and_then(|x| x.as_str()) == Some(expect.as_str()) {
        Ok(())
    } else {
        Err("respuesta de verificacion invalida".into())
    }
}

/// Estado detallado de un celular (paquetes validos/rechazados, cortes...).
pub fn info(ip: &str, ctrl_port: u16) -> Result<Value, String> {
    let addr: SocketAddr = format!("{ip}:{ctrl_port}").parse().map_err(|e| format!("direccion: {e}"))?;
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
        let largo = format!("ce\n\u{7}l{}", "x".repeat(200));
        let n = beacon(&id(1), &largo).unwrap().name;
        assert_eq!(n.chars().count(), MAX_TEXT);
        assert!(n.starts_with("cel"));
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
        t.insert(beacon(&id(1000), "mio").unwrap(), t0 + Duration::from_secs(1));
        assert_eq!(t.seen.len(), MAX_DEVICES);
        assert!(t.seen.contains_key(&id(1000)));
        assert!(!t.seen.contains_key(&id(0))); // salio el mas viejo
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
        assert_eq!(ips(&t), ["192.0.2.2", "192.0.2.1"]); // sin repetidos, no se pisan entre si
        for i in 0..MAX_ADDRS * 2 {
            t.insert(from(&format!("198.51.100.{i}")), t0 + Duration::from_millis(100 + i as u64));
        }
        assert_eq!(ips(&t).len(), MAX_ADDRS);
        t.insert(from("192.0.2.1"), t0 + Duration::from_secs(20));
        assert_eq!(ips(&t), ["192.0.2.1"]); // las viejas vencen
    }

    /// Todo por loopback: un "celular" que pierde los dos primeros pedidos y un intruso.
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
                    intruder.send_to(br#"{"t":"intruso"}"#, from).unwrap();
                    std::thread::sleep(Duration::from_millis(50));
                    phone.send_to(br#"{"t":"unpaired"}"#, from).unwrap();
                }
            }
            got
        });
        let r = request(addr, &json!({"t":"unpair"})).unwrap();
        assert_eq!(r["t"], "unpaired");
        let got = t.join().unwrap();
        assert!(got.iter().all(|d| d == &got[0])); // siempre el mismo datagrama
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
