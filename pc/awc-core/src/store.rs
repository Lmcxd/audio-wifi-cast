//! Almacen persistente de la PC: identidad y celulares emparejados (con su clave).
//! Archivo: %APPDATA%\audio-wifi-cast\devices.json
//! Se escribe de forma atomica (temporal + rename). Si existe pero no se puede leer, se guarda
//! una copia `devices.json.bad` y se avisa (`load_warning`).

use crate::proto;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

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
    /// aviso para el usuario si el archivo existia pero no se pudo leer
    #[serde(skip)]
    pub load_warning: Option<String>,
    /// el archivo ilegible no se pudo copiar: `save` se niega a pisarlo
    #[serde(skip)]
    protected: bool,
}

/// Lee el almacen: Ok(None) si el archivo no existe; Err si existe pero no se puede usar.
fn read_store(path: &Path) -> Result<Option<Store>, String> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map(Some).map_err(|e| e.to_string())
}

/// Copia un archivo ilegible a `<nombre>.bad` (o `.bad.2`, ...) sin pisar una copia distinta.
fn backup_bad(path: &Path) -> io::Result<PathBuf> {
    let data = std::fs::read(path)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    for i in 1..100 {
        let suffix = if i == 1 { ".bad".to_string() } else { format!(".bad.{i}") };
        let bad = path.with_file_name(format!("{name}{suffix}"));
        match std::fs::read(&bad) {
            Ok(old) if old == data => return Ok(bad),
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                write_atomic(&bad, &data)?;
                return Ok(bad);
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("hay demasiadas copias .bad"))
}

/// Escribe un archivo completo o nada: primero un temporal al lado y despues rename.
pub fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!("{name}.{}-{n}.tmp", std::process::id()));
    let done = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

impl Store {
    pub fn default_path() -> PathBuf {
        let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
        PathBuf::from(base).join("audio-wifi-cast").join("devices.json")
    }

    /// Carga el almacen (o crea uno nuevo con una identidad aleatoria). Si el archivo existe
    /// pero no se puede leer, deja el motivo en `load_warning`.
    pub fn load(path: &PathBuf) -> Store {
        let mut s = match read_store(path) {
            Ok(s) => s.unwrap_or_default(),
            Err(why) => {
                let mut s = Store::default();
                s.load_warning = Some(match backup_bad(path) {
                    Ok(bad) => format!(
                        "no se pudo leer {} ({why}). Quedo una copia en {}; hay que emparejar de nuevo.",
                        path.display(),
                        bad.display()
                    ),
                    Err(e) => {
                        s.protected = true;
                        format!(
                            "no se pudo leer {} ({why}) ni copiarlo ({e}). No se va a guardar nada para no pisarlo.",
                            path.display()
                        )
                    }
                });
                s
            }
        };
        if s.pc_id.is_empty() {
            s.pc_id = proto::to_hex(&proto::random_bytes::<8>());
        }
        if s.pc_name.is_empty() {
            s.pc_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into());
        }
        s
    }

    pub fn save(&self, path: &PathBuf) -> std::io::Result<()> {
        if self.protected {
            return Err(io::Error::other("el almacen anterior no se pudo leer ni copiar: no se pisa"));
        }
        write_atomic(path, serde_json::to_string_pretty(self).unwrap().as_bytes())
    }

    pub fn key_of(&self, device_id: &str) -> Option<[u8; 32]> {
        self.devices.get(device_id).and_then(|d| proto::from_hex_fixed(&d.key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("awc-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn inexistente_no_avisa_y_guardar_reemplaza() {
        let d = dir("nuevo");
        let p = d.join("devices.json");
        let mut s = Store::load(&p);
        assert!(s.load_warning.is_none());
        s.save(&p).unwrap();
        s.pc_name = "otra".into();
        s.save(&p).unwrap(); // reemplaza el existente
        assert_eq!(Store::load(&p).pc_name, "otra");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1); // sin temporales sueltos
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ilegible_deja_copia_y_avisa() {
        let d = dir("roto");
        let p = d.join("devices.json");
        std::fs::write(&p, b"{roto").unwrap();
        let s = Store::load(&p);
        assert!(s.load_warning.is_some());
        assert_eq!(std::fs::read(d.join("devices.json.bad")).unwrap(), b"{roto");
        assert_eq!(std::fs::read(&p).unwrap(), b"{roto"); // cargar no toca el original
        // un segundo archivo roto distinto no pisa la primera copia
        std::fs::write(&p, b"{otro").unwrap();
        Store::load(&p);
        assert_eq!(std::fs::read(d.join("devices.json.bad")).unwrap(), b"{roto");
        assert_eq!(std::fs::read(d.join("devices.json.bad.2")).unwrap(), b"{otro");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sin_copia_posible_no_se_pisa() {
        let d = dir("dir");
        let p = d.join("devices.json");
        std::fs::create_dir_all(&p).unwrap(); // existe pero no se puede leer como archivo
        let s = Store::load(&p);
        assert!(s.load_warning.is_some());
        assert!(s.save(&p).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
