#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! audio-wifi-cast control panel (Tauri 2).
//! Columns = phones, cards = apps with audio and audio inputs (microphones, line-in). Dragging a card onto a column creates
//! the app -> phone route; each route has its own volume. The engine (`awc-core`) does the rest.

use awc_core::discovery::{self, Discovery, AUDIO_PORT, BEACON_PORT, CTRL_PORT};
use awc_core::store::{write_atomic, PairedDevice, Store};
use awc_core::verify::{LinkStatus, Verifier};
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
    /// app name (executable without .exe), e.g. "Player"
    source: String,
    /// phone id
    device: String,
    gain: f32,
}

struct Hub {
    engine: Engine,
    disc: Option<Discovery>,
    disc_error: Option<String>,
    /// verified addresses of paired phones: audio is only sent to these
    verifier: Verifier,
    store: Mutex<Store>,
    store_path: PathBuf,
    /// warning if the store could not be read or saved at startup
    store_warning: Option<String>,
    routes: Mutex<Vec<Route>>,
    routes_path: PathBuf,
    apps: Mutex<Vec<AppInfo>>,
    /// active audio inputs (the route uses its display name as the source)
    inputs: Mutex<Vec<InputInfo>>,
    /// peak (0..1) per source, from the engine capture
    peaks: Mutex<BTreeMap<String, f32>>,
}

impl Hub {
    fn new() -> Self {
        let store_path = Store::default_path();
        let routes_path = store_path.with_file_name("routes.json");
        let store = Store::load(&store_path);
        let store_warning = match &store.load_warning {
            // unreadable file: not rewritten on its own; only when pairing again
            Some(w) => Some(w.clone()),
            // pins this PC's identity
            None => store.save(&store_path).err().map(|e| format!("could not save {}: {e}", store_path.display())),
        };
        let routes: Vec<Route> = std::fs::read_to_string(&routes_path)
            .ok()
            .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default();
        let (disc, disc_error) = match Discovery::start(BEACON_PORT) {
            Ok(d) => {
                d.set_known(store.devices.keys().cloned());
                (Some(d), None)
            }
            Err(e) => (None, Some(format!("could not listen on UDP port {BEACON_PORT}: {e}"))),
        };
        Hub {
            engine: Engine::new(),
            disc,
            disc_error,
            verifier: Verifier::new(&store.pc_id),
            store: Mutex::new(store),
            store_path,
            store_warning,
            routes: Mutex::new(routes),
            routes_path,
            apps: Mutex::new(Vec::new()),
            inputs: Mutex::new(Vec::new()),
            peaks: Mutex::new(BTreeMap::new()),
        }
    }

    fn save_routes(&self) {
        let r = self.routes.lock().unwrap().clone();
        if let Err(e) = write_atomic(&self.routes_path, serde_json::to_string_pretty(&r).unwrap().as_bytes()) {
            eprintln!("could not save routes: {e}");
        }
    }
}

/// Brings the engine to the state the routes ask for, given the apps and phones present now.
fn sync(h: &Hub) {
    // the panel does not offer itself (its WebView2 also has an audio session)
    let mut apps = list_audio_apps().unwrap_or_default();
    apps.retain(|a| !a.name.eq_ignore_ascii_case("awc-panel"));
    *h.apps.lock().unwrap() = apps.clone();
    let inputs = list_inputs().unwrap_or_default();
    *h.inputs.lock().unwrap() = inputs.clone();
    let store = h.store.lock().unwrap().clone();
    let routes = h.routes.lock().unwrap().clone();
    if let Some(d) = &h.disc {
        d.set_known(store.devices.keys().cloned());
    }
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

    // challenge the addresses of paired phones (in the background: does not block this thread)
    h.verifier.retain(|id| store.devices.contains_key(id));
    for id in store.devices.keys() {
        let Some(key) = store.key_of(id) else { continue };
        let addrs = devs.iter().find(|d| &d.id == id).map(|d| d.addrs.as_slice()).unwrap_or_default();
        h.verifier.poll_heard(id, &key, addrs);
    }

    let mut dev_ids: Vec<String> = routes.iter().map(|r| r.device.clone()).collect();
    dev_ids.sort();
    dev_ids.dedup();
    let mut dests = Vec::new();
    for id in &dev_ids {
        let (Some(key), LinkStatus::Verified(ip)) = (store.key_of(id), h.verifier.status(id)) else { continue };
        dests.push(DestSpec { name: id.clone(), addr: format!("{ip}:{AUDIO_PORT}"), key: Some(key) });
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
            // the engine reports the peak since the last read; the recent maximum is kept
            let v = s.peak as f32 / 32767.0;
            let e = p.entry(s.name.clone()).or_insert(0.0);
            *e = if v > *e { v } else { *e * 0.85 + v * 0.15 };
        }
    }
    let peaks = hub.peaks.lock().unwrap().clone();

    // phones: those advertising + paired ones not seen now
    let seen = hub.disc.as_ref().map(|d| d.devices()).unwrap_or_default();
    let mut devices = Vec::new();
    for i in &seen {
        let has_key = store.devices.contains_key(&i.id);
        let link = if has_key { hub.verifier.status(&i.id) } else { LinkStatus::Unverified };
        let verified_ip = match &link {
            LinkStatus::Verified(ip) => Some(ip.clone()),
            _ => None,
        };
        // a forged announcement cannot mask another address that claims to be paired
        let claims_us = i.addrs.iter().any(|a| a.paired_pc == store.pc_id);
        let state = if verified_ip.is_some() {
            "paired"
        } else if !i.online {
            if has_key { "offline" } else { "gone" }
        } else if has_key && claims_us {
            "paired"
        } else if i.paired_pc.is_empty() {
            "unpaired"
        } else if i.paired_pc == store.pc_id {
            "nokey"
        } else {
            "other"
        };
        if state == "gone" {
            continue; // unpaired phone that stopped advertising: hidden
        }
        // "link": whether audio can be sent yet (paired phones only)
        let link = (state == "paired").then(|| match link {
            LinkStatus::Verified(_) => "verified",
            LinkStatus::Verifying => "verifying",
            LinkStatus::Unverified => "unverified",
        });
        let online = i.online || verified_ip.is_some();
        let ip = verified_ip.unwrap_or_else(|| i.ip.clone());
        devices.push(json!({"id": i.id, "name": i.name, "ip": ip, "online": online, "state": state, "link": link}));
    }
    for (id, d) in &store.devices {
        if !seen.iter().any(|i| &i.id == id) {
            // no announcements for a while (the network may filter broadcast) but answering the challenge:
            // audio keeps being sent, so it cannot show as offline
            devices.push(match hub.verifier.status(id) {
                LinkStatus::Verified(ip) => {
                    json!({"id": id, "name": d.name, "ip": ip, "online": true, "state": "paired", "link": "verified"})
                }
                _ => json!({"id": id, "name": d.name, "ip": d.last_ip, "online": false, "state": "offline"}),
            });
        }
    }

    let mut app_list: Vec<Value> = apps
        .iter()
        .map(|a| {
            json!({"name": a.name, "kind": "app", "pid": a.root_pid, "active": a.active, "peak": a.peak, "present": true})
        })
        .collect();
    for i in &inputs {
        // Windows only meters the input while someone is capturing: the larger of the two peaks is used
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
            let capture = stats.sources.iter().find(|x| x.name.eq_ignore_ascii_case(&r.source)).map(|x| {
                if x.failed {
                    "failed"
                } else if x.partial {
                    "partial"
                } else if x.running {
                    "ok"
                } else {
                    "starting"
                }
            });
            json!({
                "source": r.source, "device": r.device, "gain": r.gain,
                // capture state of the source; null if the engine is not capturing it
                "capture": capture,
                // actually sending audio: the route exists in the engine and capture is running
                "live": st.is_some() && matches!(capture, Some("ok") | Some("partial")),
                "underruns": st.map(|s| s.underruns).unwrap_or(0),
                "level": peaks.get(&r.source).copied().unwrap_or(0.0),
            })
        })
        .collect();

    json!({
        "pc": {"id": store.pc_id, "name": store.pc_name},
        "discovery_error": hub.disc_error,
        "store_warning": hub.store_warning,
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

/// Pairs using the code shown on the phone screen.
#[tauri::command]
async fn pair_device(hub: State<'_, Arc<Hub>>, id: String, code: String) -> Result<String, String> {
    let info = hub
        .disc
        .as_ref()
        .and_then(|d| d.find(&id))
        .filter(|i| i.online)
        .ok_or("cannot see that phone right now (open the receiver app)")?;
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
        if let Err(e) = s.save(&hub.store_path) {
            return Ok(format!("Paired with {}, but could not save: {e}", info.name));
        }
    }
    Ok(format!("Paired with {}", info.name))
}

/// Asks the phone to forget this PC and deletes its key and routes. Deletion always happens; if the
/// phone did not confirm, returns a warning to display.
#[tauri::command]
async fn forget_device(hub: State<'_, Arc<Hub>>, id: String) -> Result<Option<String>, String> {
    let (key, pc_id, last_ip) = {
        let s = hub.store.lock().unwrap();
        (s.key_of(&id), s.pc_id.clone(), s.devices.get(&id).map(|d| d.last_ip.clone()))
    };
    let told = match (key, last_ip) {
        (Some(k), Some(ip)) => {
            // the verified address takes priority over what announcements say
            let (ip, port) = match hub.verifier.status(&id) {
                LinkStatus::Verified(v) => (v, CTRL_PORT),
                _ => hub.disc.as_ref().and_then(|d| d.find(&id)).map(|i| (i.ip, i.ctrl_port)).unwrap_or((ip, CTRL_PORT)),
            };
            discovery::unpair(&ip, port, &k, &pc_id)
        }
        _ => Err("key missing on this PC".to_string()),
    };
    let mut aviso = told.err().map(|e| {
        format!("Removed from this PC, but the phone did not confirm ({e}). If it is still paired, tap \"Forget PC\" on the phone.")
    });
    {
        let mut s = hub.store.lock().unwrap();
        s.devices.remove(&id);
        if let Err(e) = s.save(&hub.store_path) {
            aviso = Some(format!("Could not save the store: {e}"));
        }
    }
    hub.routes.lock().unwrap().retain(|x| x.device != id);
    hub.save_routes();
    sync(&hub);
    Ok(aviso)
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
                .expect("could not create the sync thread");
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![get_state, set_route, remove_route, pair_device, forget_device])
        .build(tauri::generate_context!())
        .expect("error building the Tauri app")
        .run(move |_app, event| {
            if let tauri::RunEvent::Exit = event {
                hub_exit.engine.shutdown();
            }
        });
}
