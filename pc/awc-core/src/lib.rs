//! awc-core: motor de audio-wifi-cast para la PC.
//!
//! Captura el audio de aplicaciones concretas (WASAPI loopback por proceso), mezcla las
//! fuentes asignadas a cada dispositivo y las envia por UDP (PCM 16-bit estereo 48 kHz,
//! paquetes de 5 ms). Una fuente puede ir a varios dispositivos y un dispositivo puede
//! recibir varias fuentes (se suman en la PC).

pub mod capture;
pub mod discovery;
pub mod engine;
pub mod proto;
pub mod ring;
pub mod sessions;
pub mod store;
pub mod verify;
pub mod wav;

pub use engine::{DestSpec, Engine, RouteSpec, SourceSpec, Stats};
pub use capture::{list_inputs, InputInfo};
pub use sessions::{list_audio_apps, set_apps_mute, AppInfo};

/// Cuadros por paquete UDP (5 ms a 48 kHz).
pub const FRAMES_PER_PKT: usize = 240;
pub const RATE: u32 = 48_000;
