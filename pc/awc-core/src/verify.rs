//! Verificacion de la direccion de cada celular emparejado (docs/protocol-v1.md, "Alive").
//!
//! Los anuncios no estan autenticados: cualquiera en la red puede anunciar el id de un celular con
//! su propia IP. Por eso solo se manda audio a una direccion que contesto el desafio `alive` con
//! la clave de ese celular. Un anuncio con otra IP no reemplaza a la verificada: solo se prueba
//! otra cuando la verificada deja de anunciarse o de contestar, y solo la reemplaza si pasa.

use crate::discovery::{self, Heard, CTRL_PORT};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Cada cuanto se vuelve a verificar la direccion en uso.
const REVERIFY: Duration = Duration::from_secs(10);
/// Espera para reintentar la direccion en uso cuando no contesto.
const RETRY_VERIFIED: Duration = Duration::from_secs(1);
/// Espera para volver a probar una direccion que no paso.
const RETRY_OTHER: Duration = Duration::from_secs(2);
/// Verificaciones fallidas seguidas para dejar de mandar (si ademas dejo de anunciarse, una).
const MAX_FAILS: u32 = 3;
/// Direcciones sin verificar que se prueban a la vez por celular.
const MAX_PROBES: usize = 8;

#[derive(Debug, Clone, PartialEq)]
pub enum LinkStatus {
    /// hay una direccion por probar y todavia no fallo
    Verifying,
    /// se puede mandar audio a esta IP
    Verified(String),
    /// ninguna direccion paso el desafio (o no hay ninguna)
    Unverified,
}

#[derive(Default)]
struct Try {
    /// None = probar ya
    next_at: Option<Instant>,
    in_flight: bool,
    failed: bool,
}

struct Active {
    ip: String,
    fails: u32,
    /// dejo de anunciarse
    silent: bool,
    /// dejo de anunciarse, o ya no dice estar emparejado con esta PC
    doubt: bool,
}

/// Estado de un celular. Es logica pura (la hora llega por parametro).
#[derive(Default)]
struct Link {
    active: Option<Active>,
    tries: HashMap<String, Try>,
}

impl Link {
    /// `heard`: direcciones que anuncian ahora y si dicen estar emparejadas con esta PC.
    /// Devuelve las que hay que desafiar ahora (quedan marcadas como en curso).
    fn plan(&mut self, now: Instant, heard: &[(String, bool)]) -> Vec<String> {
        let current = self.active.as_ref().map(|a| a.ip.clone());
        self.tries.retain(|ip, t| t.in_flight || current.as_ref() == Some(ip) || heard.iter().any(|(h, _)| h == ip));
        let mut out = Vec::new();
        let mut search = true;
        if let Some(a) = &mut self.active {
            let entry = heard.iter().find(|(h, _)| *h == a.ip);
            a.silent = entry.is_none();
            let doubt = !matches!(entry, Some((_, true)));
            let t = self.tries.entry(a.ip.clone()).or_default();
            if doubt && !a.doubt {
                t.next_at = None; // no esperar a la proxima verificacion
            }
            a.doubt = doubt;
            // mientras la direccion en uso este sana no se prueban otras
            search = doubt || a.fails > 0;
            if !t.in_flight && t.next_at.map_or(true, |n| now >= n) {
                t.in_flight = true;
                out.push(a.ip.clone());
            }
        }
        if search {
            let mut busy = self.tries.iter().filter(|(ip, t)| t.in_flight && current.as_ref() != Some(*ip)).count();
            for (ip, _) in heard {
                if busy >= MAX_PROBES {
                    break;
                }
                if current.as_ref() == Some(ip) {
                    continue;
                }
                let t = self.tries.entry(ip.clone()).or_default();
                if !t.in_flight && t.next_at.map_or(true, |n| now >= n) {
                    t.in_flight = true;
                    busy += 1;
                    out.push(ip.clone());
                }
            }
        }
        out
    }

    /// Resultado de un desafio.
    fn result(&mut self, now: Instant, ip: &str, ok: bool) {
        let Some(t) = self.tries.get_mut(ip) else { return };
        t.in_flight = false;
        t.failed = !ok;
        let is_active = self.active.as_ref().is_some_and(|a| a.ip == ip);
        if ok {
            let replace = self.active.as_ref().map_or(true, |a| a.ip == ip || a.doubt || a.fails > 0);
            t.next_at = Some(now + if replace { REVERIFY } else { RETRY_OTHER });
            if replace {
                let doubt = is_active && self.active.as_ref().is_some_and(|a| a.doubt);
                self.active = Some(Active { ip: ip.to_string(), fails: 0, silent: false, doubt });
            }
            return;
        }
        t.next_at = Some(now + if is_active { RETRY_VERIFIED } else { RETRY_OTHER });
        if is_active {
            let a = self.active.as_mut().expect("hay direccion en uso");
            a.fails += 1;
            if a.fails >= if a.silent { 1 } else { MAX_FAILS } {
                self.active = None;
                t.next_at = Some(now + RETRY_OTHER);
            }
        }
    }

    fn status(&self) -> LinkStatus {
        match &self.active {
            Some(a) => LinkStatus::Verified(a.ip.clone()),
            None if !self.tries.is_empty() && self.tries.values().all(|t| !t.failed) => LinkStatus::Verifying,
            None => LinkStatus::Unverified,
        }
    }
}

struct Entry {
    key: [u8; 32],
    link: Link,
}

#[derive(Default)]
struct Shared {
    links: Mutex<HashMap<String, Entry>>,
    changes: AtomicU64,
}

impl Shared {
    /// Aplica un resultado, salvo que el celular ya no este o haya cambiado su clave.
    fn finish(&self, id: &str, key: &[u8; 32], ip: &str, ok: bool) {
        let mut links = self.links.lock().unwrap();
        let Some(e) = links.get_mut(id).filter(|e| e.key == *key) else { return };
        let before = e.link.status();
        e.link.result(Instant::now(), ip, ok);
        if e.link.status() != before {
            self.changes.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Verifica en segundo plano: ninguna llamada espera a la red.
pub struct Verifier {
    pc_id: String,
    ctrl_port: u16,
    shared: Arc<Shared>,
}

impl Verifier {
    pub fn new(pc_id: &str) -> Self {
        Self::with_ctrl_port(pc_id, CTRL_PORT)
    }

    fn with_ctrl_port(pc_id: &str, ctrl_port: u16) -> Self {
        Self { pc_id: pc_id.to_string(), ctrl_port, shared: Arc::default() }
    }

    /// Llamar periodicamente por cada celular emparejado: lanza los desafios que tocan y devuelve
    /// el estado actual.
    pub fn poll(&self, id: &str, key: &[u8; 32], heard: &[(String, bool)]) -> LinkStatus {
        let (probes, status) = {
            let mut links = self.shared.links.lock().unwrap();
            let e = links.entry(id.to_string()).or_insert_with(|| Entry { key: *key, link: Link::default() });
            if e.key != *key {
                *e = Entry { key: *key, link: Link::default() }; // se emparejo de nuevo
            }
            let probes = e.link.plan(Instant::now(), heard);
            (probes, e.link.status())
        };
        for ip in probes {
            let (shared, id2, ip2, key, pc, port) =
                (self.shared.clone(), id.to_string(), ip.clone(), *key, self.pc_id.clone(), self.ctrl_port);
            let spawned = std::thread::Builder::new().name("awc-alive".into()).spawn(move || {
                let ok = discovery::alive(&ip2, port, &key, &pc).is_ok();
                shared.finish(&id2, &key, &ip2, ok);
            });
            if spawned.is_err() {
                self.shared.finish(id, &key, &ip, false);
            }
        }
        status
    }

    /// Como `poll`, con lo que informa el descubrimiento.
    pub fn poll_heard(&self, id: &str, key: &[u8; 32], addrs: &[Heard]) -> LinkStatus {
        let heard: Vec<(String, bool)> = addrs.iter().map(|h| (h.ip.clone(), h.paired_pc == self.pc_id)).collect();
        self.poll(id, key, &heard)
    }

    pub fn status(&self, id: &str) -> LinkStatus {
        self.shared.links.lock().unwrap().get(id).map_or(LinkStatus::Unverified, |e| e.link.status())
    }

    /// Olvida los celulares que no cumplen `keep`.
    pub fn retain(&self, keep: impl Fn(&str) -> bool) {
        self.shared.links.lock().unwrap().retain(|id, _| keep(id));
    }

    /// Cambia cada vez que un desafio cambia el estado de algun celular.
    pub fn changes(&self) -> u64 {
        self.shared.changes.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto;
    use serde_json::{json, Value};
    use std::net::UdpSocket;

    const REAL: &str = "192.0.2.1";
    const FAKE: &str = "192.0.2.66";

    fn heard(v: &[&str]) -> Vec<(String, bool)> {
        v.iter().map(|ip| (ip.to_string(), true)).collect()
    }

    fn verified(ip: &str) -> LinkStatus {
        LinkStatus::Verified(ip.into())
    }

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    /// Un enlace con REAL ya verificada en `t`.
    fn ready(t: Instant) -> Link {
        let mut l = Link::default();
        assert_eq!(l.plan(t, &heard(&[REAL])), [REAL]);
        assert_eq!(l.status(), LinkStatus::Verifying);
        l.result(t, REAL, true);
        assert_eq!(l.status(), verified(REAL));
        l
    }

    #[test]
    fn un_anuncio_falso_repetido_no_corta_ni_reemplaza() {
        let t0 = Instant::now();
        let mut l = ready(t0);
        for s in 1..60 {
            let now = t0 + secs(s);
            for ip in l.plan(now, &heard(&[FAKE, REAL])) {
                assert_eq!(ip, REAL); // con la direccion sana ni siquiera se prueba la otra
                l.result(now, &ip, true);
            }
            assert_eq!(l.status(), verified(REAL));
        }
    }

    #[test]
    fn el_impostor_solo_nunca_queda_verificado() {
        let t0 = Instant::now();
        let mut l = Link::default();
        assert_eq!(l.plan(t0, &heard(&[FAKE])), [FAKE]);
        assert!(l.plan(t0, &heard(&[FAKE])).is_empty()); // una sola en curso por direccion
        l.result(t0, FAKE, false);
        assert_eq!(l.status(), LinkStatus::Unverified);
        assert!(l.plan(t0 + secs(1), &heard(&[FAKE])).is_empty());
        assert_eq!(l.plan(t0 + RETRY_OTHER, &heard(&[FAKE])), [FAKE]);
    }

    #[test]
    fn se_deja_de_mandar_si_falla_repetidamente() {
        let t0 = Instant::now();
        let mut l = ready(t0);
        let mut now = t0 + REVERIFY;
        for i in 1..=MAX_FAILS {
            assert_eq!(l.plan(now, &heard(&[REAL])), [REAL]);
            l.result(now, REAL, false);
            assert_eq!(l.status(), if i < MAX_FAILS { verified(REAL) } else { LinkStatus::Unverified });
            now += RETRY_VERIFIED;
        }
    }

    #[test]
    fn si_deja_de_anunciarse_se_comprueba_enseguida_y_basta_un_fallo() {
        let t0 = Instant::now();
        let mut l = ready(t0);
        assert_eq!(l.plan(t0 + secs(1), &[]), [REAL]);
        l.result(t0 + secs(1), REAL, false);
        assert_eq!(l.status(), LinkStatus::Unverified);
    }

    #[test]
    fn la_ip_nueva_reemplaza_solo_si_pasa() {
        let t0 = Instant::now();
        let mut l = ready(t0);
        let new = "192.0.2.2";
        let now = t0 + secs(5);
        let mut p = l.plan(now, &heard(&[FAKE, new]));
        p.sort();
        assert_eq!(p, [REAL, new, FAKE]);
        l.result(now, FAKE, false);
        assert_eq!(l.status(), verified(REAL));
        l.result(now, new, true);
        assert_eq!(l.status(), verified(new));
        l.result(now, REAL, false); // resultado tardio de la anterior
        assert_eq!(l.status(), verified(new));
    }

    #[test]
    fn dos_direcciones_validas_no_se_turnan() {
        let t0 = Instant::now();
        let mut l = ready(t0);
        let other = "192.0.2.2";
        l.tries.insert(other.into(), Try { in_flight: true, ..Try::default() });
        l.result(t0, other, true);
        assert_eq!(l.status(), verified(REAL));
    }

    #[test]
    fn si_el_celular_dice_que_olvido_se_comprueba_enseguida() {
        let t0 = Instant::now();
        let mut l = ready(t0);
        let forgot = vec![(REAL.to_string(), false)];
        assert_eq!(l.plan(t0 + secs(1), &forgot), [REAL]);
        l.result(t0 + secs(1), REAL, true); // era un anuncio falso: sigue
        assert_eq!(l.status(), verified(REAL));
        assert!(l.plan(t0 + secs(2), &forgot).is_empty()); // sin insistir en cada vuelta
    }

    #[test]
    fn hay_tope_de_pruebas_a_la_vez() {
        let ips: Vec<String> = (0..50).map(|i| format!("198.51.100.{i}")).collect();
        let h: Vec<(String, bool)> = ips.into_iter().map(|ip| (ip, true)).collect();
        assert_eq!(Link::default().plan(Instant::now(), &h).len(), MAX_PROBES);
    }

    /// Celular de mentira en loopback: contesta el desafio con `key`.
    fn fake_phone(key: [u8; 32]) -> u16 {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.set_read_timeout(Some(secs(10))).unwrap();
        let port = sock.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut buf = [0u8; 2048];
            while let Ok((len, from)) = sock.recv_from(&mut buf) {
                let m: Value = serde_json::from_slice(&buf[..len]).unwrap();
                let n: [u8; 16] = proto::from_hex_fixed(m["n"].as_str().unwrap()).unwrap();
                let ip = m["ip"].as_str().unwrap();
                let req = proto::to_hex(&proto::alive_request_mac(&key, "pc-test", &n, ip));
                if m["t"] != "alive" || m["pc"] != "pc-test" || ip != "127.0.0.1" || m["mac"] != req.as_str() {
                    continue;
                }
                let r = json!({"t":"alive","mac":proto::to_hex(&proto::alive_mac(&key, &n, ip))});
                sock.send_to(r.to_string().as_bytes(), from).unwrap();
            }
        });
        port
    }

    fn settle(v: &Verifier, key: &[u8; 32]) -> LinkStatus {
        let end = Instant::now() + secs(8);
        loop {
            let s = v.poll("cel", key, &heard(&["127.0.0.1"]));
            if s != LinkStatus::Verifying || Instant::now() > end {
                return s;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn desafio_de_punta_a_punta_por_loopback() {
        let key = [7u8; 32];
        let v = Verifier::with_ctrl_port("pc-test", fake_phone(key));
        let start = Instant::now();
        assert_eq!(v.poll("cel", &key, &heard(&["127.0.0.1"])), LinkStatus::Verifying);
        assert!(start.elapsed() < Duration::from_millis(500)); // no espera a la red
        assert_eq!(settle(&v, &key), verified("127.0.0.1"));
        assert!(v.changes() > 0);
        // con otra clave se empieza de cero y el celular no contesta
        assert_eq!(settle(&v, &[8u8; 32]), LinkStatus::Unverified);
        v.retain(|_| false);
        assert_eq!(v.status("cel"), LinkStatus::Unverified);
    }

    #[test]
    fn una_respuesta_con_mac_falso_no_sirve() {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.set_read_timeout(Some(secs(5))).unwrap();
        let port = sock.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let mut buf = [0u8; 2048];
            let (_, from) = sock.recv_from(&mut buf).unwrap();
            let r = json!({"t":"alive","mac":"00".repeat(32)});
            sock.send_to(r.to_string().as_bytes(), from).unwrap();
        });
        assert!(discovery::alive("127.0.0.1", port, &[7u8; 32], "pc-test").is_err());
        t.join().unwrap();
    }
}
