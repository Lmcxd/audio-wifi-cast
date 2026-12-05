//! Descubrimiento de celulares (anuncios UDP) y emparejamiento por el puerto de control.

use crate::proto;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const BEACON_PORT: u16 = 5003;
/// Un celular se considera "en linea" si su ultimo anuncio es mas reciente que esto.
pub const ONLINE_WINDOW: Duration = Duration::from_secs(4);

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
}

struct Seen {
    info: DeviceInfo,
    at: Instant,
}

pub struct Discovery {
    devices: Arc<Mutex<HashMap<String, Seen>>>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Discovery {
    /// Escucha anuncios en `port` (normalmente 5003). Falla si el puerto esta ocupado.
    pub fn start(port: u16) -> std::io::Result<Self> {
        let sock = UdpSocket::bind(("0.0.0.0", port))?;
        sock.set_read_timeout(Some(Duration::from_millis(300)))?;
        let devices: Arc<Mutex<HashMap<String, Seen>>> = Arc::new(Mutex::new(HashMap::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (d2, s2) = (devices.clone(), stop.clone());
        let join = std::thread::Builder::new().name("awc-discovery".into()).spawn(move || {
            let mut buf = [0u8; 2048];
            while !s2.load(Ordering::Relaxed) {
                let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
                let Ok(v) = serde_json::from_slice::<Value>(&buf[..n]) else { continue };
                if v.get("awc").and_then(|x| x.as_i64()) != Some(1) {
                    continue;
                }
                let Some(id) = v.get("id").and_then(|x| x.as_str()) else { continue };
                let info = DeviceInfo {
                    id: id.to_string(),
                    name: v.get("name").and_then(|x| x.as_str()).unwrap_or("?").to_string(),
                    ip: from.ip().to_string(),
                    audio_port: v.get("audio").and_then(|x| x.as_u64()).unwrap_or(5004) as u16,
                    ctrl_port: v.get("ctrl").and_then(|x| x.as_u64()).unwrap_or(5006) as u16,
                    paired_pc: v.get("paired").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    online: true,
                    last_seen_ms: 0,
                };
                d2.lock().unwrap().insert(info.id.clone(), Seen { info, at: Instant::now() });
            }
        })?;
        Ok(Self { devices, stop, join: Some(join) })
    }

    /// Celulares vistos alguna vez (los que dejaron de anunciar salen con `online = false`).
    pub fn devices(&self) -> Vec<DeviceInfo> {
        let mut v: Vec<DeviceInfo> = self
            .devices
            .lock()
            .unwrap()
            .values()
            .map(|s| {
                let mut i = s.info.clone();
                i.last_seen_ms = s.at.elapsed().as_millis() as u64;
                i.online = s.at.elapsed() < ONLINE_WINDOW;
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

fn request(addr: SocketAddr, msg: &Value, timeout: Duration) -> Result<Value, String> {
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("socket: {e}"))?;
    sock.set_read_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    sock.send_to(msg.to_string().as_bytes(), addr).map_err(|e| format!("envio: {e}"))?;
    let mut buf = [0u8; 2048];
    let (n, _) = sock.recv_from(&mut buf).map_err(|_| "el celular no contesto".to_string())?;
    serde_json::from_slice(&buf[..n]).map_err(|e| format!("respuesta invalida: {e}"))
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
    let r = request(addr, &msg, Duration::from_secs(3))?;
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
    let r = request(addr, &msg, Duration::from_secs(3))?;
    match r.get("t").and_then(|x| x.as_str()) {
        Some("unpaired") => Ok(()),
        _ => Err("el celular rechazo el pedido".into()),
    }
}

/// Estado detallado de un celular (paquetes validos/rechazados, cortes...).
pub fn info(ip: &str, ctrl_port: u16) -> Result<Value, String> {
    let addr: SocketAddr = format!("{ip}:{ctrl_port}").parse().map_err(|e| format!("direccion: {e}"))?;
    request(addr, &json!({"t":"info"}), Duration::from_secs(2))
}
