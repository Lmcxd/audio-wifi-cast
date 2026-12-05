#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Panel de control de audio-wifi-cast (Tauri 2).
//! Columnas = celulares, tarjetas = apps con audio y entradas de audio (microfonos, linea). Arrastrar una tarjeta a una columna crea
//! la ruta app -> celular; cada ruta tiene su volumen. El motor (`awc-core`) hace el resto.

use awc_core::discovery::{self, Discovery, BEACON_PORT};
use awc_core::store::{PairedDevice, Store};
use awc_core::{list_audio_apps, list_inputs, proto, AppInfo, InputInfo, DestSpec, Engine, RouteSpec, SourceSpec};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::State;

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Route {
    /// nombre de la app (ejecutable sin .exe), p. ej. "Reproductor"
    source: String,
    /// id del celular
    device: String,
    gain: f32,
}

struct Hub {
    engine: Engine,
    disc: Option<Discovery>,
    disc_error: Option<String>,
    store: Mutex<Store>,
    store_path: PathBuf,
    routes: Mutex<Vec<Route>>,
    routes_path: PathBuf,
    apps: Mutex<Vec<AppInfo>>,
    /// entradas de audio activas (la ruta usa su nombre visible como fuente)
    inputs: Mutex<Vec<InputInfo>>,
    /// pico (0..1) por fuente, de la captura del motor
    peaks: Mutex<BTreeMap<String, f32>>,
}

impl Hub {
    fn new() -> Self {
        let store_path = Store::default_path();
        let routes_path = store_path.with_file_name("routes.json");
        let store = Store::load(&store_path);
        let _ = store.save(&store_path); // fija la identidad de esta PC
        let routes: Vec<Route> = std::fs::read_to_string(&routes_path)
            .ok()
            .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default();
        let (disc, disc_error) = match Discovery::start(BEACON_PORT) {
            Ok(d) => (Some(d), None),
            Err(e) => (None, Some(format!("no se pudo escuchar el puerto UDP {BEACON_PORT}: {e}"))),
        };
        Hub {
            engine: Engine::new(),
            disc,
            disc_error,
            store: Mutex::new(store),
            store_path,
            routes: Mutex::new(routes),
            routes_path,
            apps: Mutex::new(Vec::new()),
            inputs: Mutex::new(Vec::new()),
            peaks: Mutex::new(BTreeMap::new()),
        }
    }

    fn save_routes(&self) {
        let r = self.routes.lock().unwrap().clone();
        if let Some(dir) = self.routes_path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&self.routes_path, serde_json::to_string_pretty(&r).unwrap());
    }
}

/// Lleva al motor al estado que piden las rutas, segun las apps y celulares que hay ahora.
fn sync(h: &Hub) {
    // el panel no se ofrece a si mismo (su WebView2 tambien tiene una sesion de audio)
    let mut apps = list_audio_apps().unwrap_or_default();
    apps.retain(|a| !a.name.eq_ignore_ascii_case("awc-panel"));
    *h.apps.lock().unwrap() = apps.clone();
    let inputs = list_inputs().unwrap_or_default();
    *h.inputs.lock().unwrap() = inputs.clone();
    let store = h.store.lock().unwrap().clone();
    let routes = h.routes.lock().unwrap().clone();
    let devs = h.disc.as_ref().map(|d| d.devices()).unwrap_or_default();

    let mut names: Vec<String> = routes.iter().map(|r| r.source.clone()).collect();
    names.sort();
    names.dedup();
    let mut srcs = Vec::new();
    for n in &names {
        if let Some(i) = inputs.iter().find(|i| &i.name == n) {
            srcs.push(SourceSpec { name: n.clone(), pids: Vec::new(), input: Some(i.id.clone()) });
            continue;
        }
        let mut pids: Vec<u32> = apps
            .iter()
            .filter(|a| a.name.eq_ignore_ascii_case(n))
            .flat_map(|a| a.audio_pids.clone())
            .collect();
        pids.sort();
        pids.dedup();
        if !pids.is_empty() {
            srcs.push(SourceSpec { name: n.clone(), pids, input: None });
        }
    }
    h.engine.set_sources(&srcs);

    let mut dev_ids: Vec<String> = routes.iter().map(|r| r.device.clone()).collect();
    dev_ids.sort();
    dev_ids.dedup();
    let mut dests = Vec::new();
    for id in &dev_ids {
        let (Some(key), Some(info)) = (store.key_of(id), devs.iter().find(|d| &d.id == id)) else { continue };
        if info.online && info.paired_pc == store.pc_id {
            dests.push(DestSpec { name: id.clone(), addr: format!("{}:{}", info.ip, info.audio_port), key: Some(key) });
        }
    }
    let _ = h.engine.set_dests(&dests);

    let specs: Vec<RouteSpec> = routes
        .iter()
        .map(|r| RouteSpec { source: r.source.clone(), dest: r.device.clone(), gain: r.gain })
        .collect();
    let _ = h.engine.set_routes(&specs);
}

#[tauri::command]
fn get_state(hub: State<'_, Arc<Hub>>) -> Value {
    let store = hub.store.lock().unwrap().clone();
    let routes = hub.routes.lock().unwrap().clone();
    let apps = hub.apps.lock().unwrap().clone();
    let inputs = hub.inputs.lock().unwrap().clone();
    let stats = hub.engine.stats();
    {
        let mut p = hub.peaks.lock().unwrap();
        for s in &stats.sources {
            // el motor entrega el pico desde la ultima lectura; se mantiene el mayor reciente
            let v = s.peak as f32 / 32767.0;
            let e = p.entry(s.name.clone()).or_insert(0.0);
            *e = if v > *e { v } else { *e * 0.85 + v * 0.15 };
        }
    }
    let peaks = hub.peaks.lock().unwrap().clone();

    // celulares: los que anuncian + los emparejados que no se ven ahora
    let seen = hub.disc.as_ref().map(|d| d.devices()).unwrap_or_default();
    let mut devices = Vec::new();
    for i in &seen {
        let has_key = store.devices.contains_key(&i.id);
        let state = if !i.online {
            if has_key { "offline" } else { "gone" }
        } else if i.paired_pc.is_empty() {
            "unpaired"
        } else if i.paired_pc == store.pc_id && has_key {
            "paired"
        } else if i.paired_pc == store.pc_id {
            "nokey"
        } else {
            "other"
        };
        if state == "gone" {
            continue; // celular no emparejado que dejo de anunciar: se oculta
        }
        devices.push(json!({"id": i.id, "name": i.name, "ip": i.ip, "online": i.online, "state": state}));
    }
    for (id, d) in &store.devices {
        if !seen.iter().any(|i| &i.id == id) {
            devices.push(json!({"id": id, "name": d.name, "ip": d.last_ip, "online": false, "state": "offline"}));
        }
    }

    let mut app_list: Vec<Value> = apps
        .iter()
        .map(|a| {
            json!({"name": a.name, "kind": "app", "pid": a.root_pid, "active": a.active, "peak": a.peak, "present": true})
        })
        .collect();
    for i in &inputs {
        // Windows solo mide la entrada mientras alguien captura: se usa el mayor de los dos picos
        let pk = i.peak.max(peaks.get(&i.name).copied().unwrap_or(0.0));
        app_list.push(json!({"name": i.name, "kind": "input", "default": i.is_default, "pid": 0,
            "active": pk > 0.01, "peak": pk, "present": true}));
    }
    for r in &routes {
        if !apps.iter().any(|a| a.name.eq_ignore_ascii_case(&r.source))
            && !inputs.iter().any(|i| i.name == r.source)
            && !app_list.iter().any(|v| v["name"] == r.source)
        {
            app_list.push(json!({"name": r.source, "pid": 0, "active": false, "peak": 0.0, "present": false}));
        }
    }

    let route_list: Vec<Value> = routes
        .iter()
        .map(|r| {
            let st = stats.routes.iter().find(|x| x.source.eq_ignore_ascii_case(&r.source) && x.dest == r.device);
            json!({
                "source": r.source, "device": r.device, "gain": r.gain,
                "live": st.is_some(),
                "underruns": st.map(|s| s.underruns).unwrap_or(0),
                "level": peaks.get(&r.source).copied().unwrap_or(0.0),
            })
        })
        .collect();

    json!({
        "pc": {"id": store.pc_id, "name": store.pc_name},
        "discovery_error": hub.disc_error,
        "apps": app_list,
        "devices": devices,
        "routes": route_list,
    })
}

#[tauri::command]
fn set_route(hub: State<'_, Arc<Hub>>, source: String, device: String, gain: f32) {
    {
        let mut r = hub.routes.lock().unwrap();
        let g = gain.clamp(0.0, 2.0);
        match r.iter_mut().find(|x| x.source == source && x.device == device) {
            Some(x) => x.gain = g,
            None => r.push(Route { source, device, gain: g }),
        }
    }
    hub.save_routes();
    sync(&hub);
}

#[tauri::command]
fn remove_route(hub: State<'_, Arc<Hub>>, source: String, device: String) {
    hub.routes.lock().unwrap().retain(|x| !(x.source == source && x.device == device));
    hub.save_routes();
    sync(&hub);
}

/// Empareja con el codigo que muestra la pantalla del celular.
#[tauri::command]
async fn pair_device(hub: State<'_, Arc<Hub>>, id: String, code: String) -> Result<String, String> {
    let info = hub
        .disc
        .as_ref()
        .and_then(|d| d.find(&id))
        .filter(|i| i.online)
        .ok_or("no veo a ese celular ahora (abri la app receptora)")?;
    let (pc_id, pc_name) = {
        let s = hub.store.lock().unwrap();
        (s.pc_id.clone(), s.pc_name.clone())
    };
    let key = discovery::pair(&info.ip, info.ctrl_port, code.trim(), &pc_id, &pc_name)?;
    {
        let mut s = hub.store.lock().unwrap();
        s.devices.insert(
            id.clone(),
            PairedDevice { name: info.name.clone(), key: proto::to_hex(&key), last_ip: info.ip.clone() },
        );
        let _ = s.save(&hub.store_path);
    }
    Ok(format!("Emparejado con {}", info.name))
}

/// Pide al celular que olvide esta PC (si esta en linea) y borra su clave y sus rutas.
#[tauri::command]
async fn forget_device(hub: State<'_, Arc<Hub>>, id: String) -> Result<(), String> {
    let (key, pc_id, last_ip) = {
        let s = hub.store.lock().unwrap();
        (s.key_of(&id), s.pc_id.clone(), s.devices.get(&id).map(|d| d.last_ip.clone()))
    };
    if let (Some(k), Some(ip)) = (key, last_ip) {
        let ip = hub.disc.as_ref().and_then(|d| d.find(&id)).map(|i| i.ip).unwrap_or(ip);
        let _ = discovery::unpair(&ip, 5006, &k, &pc_id);
    }
    {
        let mut s = hub.store.lock().unwrap();
        s.devices.remove(&id);
        let _ = s.save(&hub.store_path);
    }
    hub.routes.lock().unwrap().retain(|x| x.device != id);
    hub.save_routes();
    sync(&hub);
    Ok(())
}

fn main() {
    let hub = Arc::new(Hub::new());
    let hub_exit = hub.clone();
    tauri::Builder::default()
        .manage(hub.clone())
        .setup(move |_app| {
            let h = hub.clone();
            std::thread::Builder::new()
                .name("awc-sync".into())
                .spawn(move || loop {
                    sync(&h);
                    std::thread::sleep(Duration::from_millis(500));
                })
                .expect("no se pudo crear el hilo de sincronizacion");
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![get_state, set_route, remove_route, pair_device, forget_device])
        .build(tauri::generate_context!())
        .expect("error al construir la app Tauri")
        .run(move |_app, event| {
            if let tauri::RunEvent::Exit = event {
                hub_exit.engine.shutdown();
            }
        });
}
