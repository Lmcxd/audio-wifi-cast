//! Persistent store of the PC: identity and paired phones (with their key).
//! File: %APPDATA%\audio-wifi-cast\devices.json
//! It is written atomically (temp file + rename). If it exists but cannot be read, a
//! copy `devices.json.bad` is kept and a warning is raised (`load_warning`).

use crate::proto;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PairedDevice {
    pub name: String,
    /// session key K in hex (32 bytes)
    pub key: String,
    pub last_ip: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Store {
    pub pc_id: String,
    pub pc_name: String,
    /// phone id -> data
    #[serde(default)]
    pub devices: BTreeMap<String, PairedDevice>,
    /// warning for the user if the file existed but could not be read
    #[serde(skip)]
    pub load_warning: Option<String>,
    /// the unreadable file could not be copied: `save` refuses to overwrite it
    #[serde(skip)]
    protected: bool,
}

/// Reads the store: Ok(None) if the file does not exist; Err if it exists but cannot be used.
fn read_store(path: &Path) -> Result<Option<Store>, String> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map(Some).map_err(|e| e.to_string())
}

/// Copies an unreadable file to `<name>.bad` (or `.bad.2`, ...) without overwriting a different copy.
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
    Err(io::Error::other("too many .bad copies"))
}

/// Writes a file completely or not at all: first a temp file next to it, then rename.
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

    /// Loads the store (or creates a new one with a random identity). If the file exists
    /// but cannot be read, leaves the reason in `load_warning`.
    pub fn load(path: &PathBuf) -> Store {
        let mut s = match read_store(path) {
            Ok(s) => s.unwrap_or_default(),
            Err(why) => {
                let mut s = Store::default();
                s.load_warning = Some(match backup_bad(path) {
                    Ok(bad) => format!(
                        "could not read {} ({why}). A copy was left at {}; pairing must be redone.",
                        path.display(),
                        bad.display()
                    ),
                    Err(e) => {
                        s.protected = true;
                        format!(
                            "could not read {} ({why}) nor copy it ({e}). Nothing will be saved so it is not overwritten.",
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
            return Err(io::Error::other("the previous store could not be read or copied: not overwriting"));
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
        let d = dir("new");
        let p = d.join("devices.json");
        let mut s = Store::load(&p);
        assert!(s.load_warning.is_none());
        s.save(&p).unwrap();
        s.pc_name = "other".into();
        s.save(&p).unwrap(); // replaces the existing one
        assert_eq!(Store::load(&p).pc_name, "other");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1); // no stray temp files
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ilegible_deja_copia_y_avisa() {
        let d = dir("broken");
        let p = d.join("devices.json");
        std::fs::write(&p, b"{broken").unwrap();
        let s = Store::load(&p);
        assert!(s.load_warning.is_some());
        assert_eq!(std::fs::read(d.join("devices.json.bad")).unwrap(), b"{broken");
        assert_eq!(std::fs::read(&p).unwrap(), b"{broken"); // loading does not touch the original
        // a second, different broken file does not overwrite the first copy
        std::fs::write(&p, b"{other").unwrap();
        Store::load(&p);
        assert_eq!(std::fs::read(d.join("devices.json.bad")).unwrap(), b"{broken");
        assert_eq!(std::fs::read(d.join("devices.json.bad.2")).unwrap(), b"{other");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sin_copia_posible_no_se_pisa() {
        let d = dir("dir");
        let p = d.join("devices.json");
        std::fs::create_dir_all(&p).unwrap(); // exists but cannot be read as a file
        let s = Store::load(&p);
        assert!(s.load_warning.is_some());
        assert!(s.save(&p).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
