//! awc-core: audio-wifi-cast engine for the PC.
//!
//! Captures audio from specific applications (per-process WASAPI loopback), mixes the
//! sources assigned to each device and sends them over UDP (16-bit stereo PCM, 48 kHz,
//! 5 ms packets). One source can go to several devices and one device can
//! receive several sources (they are summed on the PC).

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

/// Frames per UDP packet (5 ms at 48 kHz).
pub const FRAMES_PER_PKT: usize = 240;
pub const RATE: u32 = 48_000;
