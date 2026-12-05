//! Almacen persistente de la PC: identidad y celulares emparejados (con su clave).
//! Archivo: %APPDATA%\audio-wifi-cast\devices.json

use crate::proto;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PairedDevice {
    pub name: String,
    /// clave de sesion K en hex (32 bytes)
    pub key: String,
    pub last_ip: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Store {
    pub pc_id: String,
    pub pc_name: String,
    /// id del celular -> datos
    #[serde(default)]
    pub devices: BTreeMap<String, PairedDevice>,
}

impl Store {
    pub fn default_path() -> PathBuf {
        let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
        PathBuf::from(base).join("audio-wifi-cast").join("devices.json")
    }

    /// Carga el almacen (o crea uno nuevo con una identidad aleatoria).
    pub fn load(path: &PathBuf) -> Store {
        let mut s: Store = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default();
        if s.pc_id.is_empty() {
            s.pc_id = proto::to_hex(&proto::random_bytes::<8>());
        }
        if s.pc_name.is_empty() {
            s.pc_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into());
        }
        s
    }

    pub fn save(&self, path: &PathBuf) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self).unwrap())
    }

    pub fn key_of(&self, device_id: &str) -> Option<[u8; 32]> {
        self.devices.get(device_id).and_then(|d| proto::from_hex_fixed(&d.key))
    }
}
