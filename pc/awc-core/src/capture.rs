//! WASAPI capture: the audio of ONE process (per-process loopback) or a Windows
//! input device (microphone, line-in, USB card), always at 48 kHz stereo.

use crate::ring::RouteBuf;
use crate::wav::WavOut;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::core::{implement, Error, IUnknown, Interface, Ref, Result, HRESULT, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    eCapture, eConsole, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};
use windows::Win32::Foundation::{CloseHandle, ERROR_TIMEOUT, HANDLE, S_OK, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
    VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use windows::Win32::System::Com::{CoInitializeEx, BLOB, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;

/// Counters of a source, readable from outside.
#[derive(Default)]
pub struct SourceStats {
    pub frames: AtomicU64,
    /// Peak (0..32767) since the last read.
    pub peak: AtomicU32,
    pub failed: AtomicBool,
    pub running: AtomicBool,
}

pub struct CaptureHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl CaptureHandle {
    /// Asks the thread to finish, without waiting for it.
    pub fn signal_stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// The capture thread has already finished (error or panic, if nobody asked to stop it).
    pub fn is_finished(&self) -> bool {
        self.join.as_ref().map_or(true, |j| j.is_finished())
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// What to capture.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// process tree of this PID (per-process loopback)
    Process(u32),
    /// Windows input device, by endpoint id
    Input(String),
}

/// Active audio input device.
#[derive(Clone, Debug)]
pub struct InputInfo {
    /// Windows endpoint id (stable as long as the device exists)
    pub id: String,
    /// display name, e.g. "Microphone (Sound card)"
    pub name: String,
    /// is the Windows default input
    pub is_default: bool,
    /// instantaneous peak 0..1 (Windows only measures it if some app is capturing)
    pub peak: f32,
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
    }
}

/// Lists the active audio inputs (microphones, line-ins, USB cards...).
pub fn list_inputs() -> Result<Vec<InputInfo>> {
    let en = enumerator()?;
    let def_id = unsafe { en.GetDefaultAudioEndpoint(eCapture, eConsole) }
        .ok()
        .and_then(|d| unsafe { d.GetId() }.ok())
        .map(|p| unsafe { let s = p.to_string().unwrap_or_default(); CoTaskMemFree(Some(p.0 as _)); s })
        .unwrap_or_default();
    let col = unsafe { en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)? };
    let n = unsafe { col.GetCount()? };
    let mut out = Vec::new();
    for i in 0..n {
        let Ok(dev) = (unsafe { col.Item(i) }) else { continue };
        let Ok(p) = (unsafe { dev.GetId() }) else { continue };
        let id = unsafe { let s = p.to_string().unwrap_or_default(); CoTaskMemFree(Some(p.0 as _)); s };
        let name = unsafe { dev.OpenPropertyStore(STGM_READ) }
            .and_then(|ps| unsafe { ps.GetValue(&PKEY_Device_FriendlyName) })
            .map(|v| v.to_string())
            .unwrap_or_else(|_| "Audio input".into());
        let peak = unsafe { dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None) }
            .and_then(|m| unsafe { m.GetPeakValue() })
            .unwrap_or(0.0);
        out.push(InputInfo { is_default: id == def_id, id, name, peak });
    }
    Ok(out)
}

fn activate_input(id: &str) -> Result<IAudioClient> {
    let en = enumerator()?;
    let w: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
    let dev = unsafe { en.GetDevice(PCWSTR(w.as_ptr()))? };
    unsafe { dev.Activate::<IAudioClient>(CLSCTX_ALL, None) }
}

/// Windows event that closes itself.
struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Handler {
    /// shared: if the wait times out, the late notification must not land on an already closed handle
    event: Arc<Event>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for Handler_Impl {
    fn ActivateCompleted(&self, _op: Ref<'_, IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        unsafe { SetEvent(self.event.0)? };
        Ok(())
    }
}

fn activate_process_loopback(pid: u32) -> Result<IAudioClient> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    // ManuallyDrop: the blob points to the stack; PropVariantClear must not free it.
    let prop = std::mem::ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                        pBlobData: &mut params as *mut _ as *mut u8,
                    },
                },
            }),
        },
    });
    let event = Arc::new(Event(unsafe { CreateEventW(None, true, false, None)? }));
    let handler: IActivateAudioInterfaceCompletionHandler = Handler { event: event.clone() }.into();
    let op = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*prop),
            &handler,
        )?
    };
    let wait = unsafe { WaitForSingleObject(event.0, 5000) };
    if wait == WAIT_TIMEOUT {
        return Err(Error::new(
            HRESULT::from_win32(ERROR_TIMEOUT.0),
            "Windows did not complete the loopback activation within 5 s",
        ));
    }
    if wait != WAIT_OBJECT_0 {
        return Err(Error::from_win32());
    }
    let mut hr = HRESULT(0);
    let mut unk: Option<IUnknown> = None;
    unsafe { op.GetActivateResult(&mut hr, &mut unk)? };
    if hr != S_OK {
        return Err(hr.into());
    }
    unk.ok_or_else(|| Error::new(HRESULT(0x8000_4005u32 as i32), "the activation did not return an audio client"))?
        .cast::<IAudioClient>()
}

fn capture_loop(
    target: Target,
    sinks: Arc<Mutex<Vec<Arc<RouteBuf>>>>,
    stats: Arc<SourceStats>,
    rec_path: Option<String>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let (client, flags) = match &target {
        Target::Process(pid) => (activate_process_loopback(*pid)?, AUDCLNT_STREAMFLAGS_LOOPBACK),
        // the input may be mono or at another rate: Windows converts it to what is requested
        Target::Input(id) => (
            activate_input(id)?,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
        ),
    };
    // Explicit format: 48 kHz, stereo, float32 (process loopback requires it).
    let wfx = WAVEFORMATEX {
        wFormatTag: 3,
        nChannels: 2,
        nSamplesPerSec: 48_000,
        nAvgBytesPerSec: 48_000 * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    unsafe {
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 200_000, 0, &wfx, None)?;
    }
    let capture: IAudioCaptureClient = unsafe { client.GetService()? };
    unsafe { client.Start()? };
    stats.running.store(true, Ordering::Relaxed);

    // the recording is only opened now: a capture that fails to start does not overwrite a previous file
    let mut rec = rec_path.and_then(WavOut::start);
    let mut pcm: Vec<i16> = Vec::with_capacity(4096);
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(1));
        loop {
            let size = unsafe { capture.GetNextPacketSize()? };
            if size == 0 {
                break;
            }
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut frames: u32 = 0;
            let mut flags: u32 = 0;
            unsafe { capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)? };
            let n = frames as usize * 2;
            pcm.clear();
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || frames == 0 {
                pcm.resize(n, 0);
            } else {
                let samples = unsafe { std::slice::from_raw_parts(data as *const f32, n) };
                let mut peak = 0f32;
                for s in samples {
                    peak = peak.max(s.abs());
                    pcm.push((s.clamp(-1.0, 1.0) * 32767.0) as i16);
                }
                stats.peak.fetch_max((peak.min(1.0) * 32767.0) as u32, Ordering::Relaxed);
            }
            unsafe { capture.ReleaseBuffer(frames)? };
            stats.frames.fetch_add(frames as u64, Ordering::Relaxed);
            if let Some(w) = rec.as_mut() {
                w.write_i16(&pcm);
            }
            for s in sinks.lock().unwrap().iter() {
                s.push(&pcm);
            }
        }
    }
    unsafe { client.Stop()? };
    Ok(())
}

/// Starts capturing `target` (process tree or input device). Each captured block is copied to
/// all the buffers in `sinks` (one per route).
pub fn spawn_capture(
    name: String,
    target: Target,
    sinks: Arc<Mutex<Vec<Arc<RouteBuf>>>>,
    stats: Arc<SourceStats>,
    rec_path: Option<String>,
) -> CaptureHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let st = stop.clone();
    let join = std::thread::Builder::new()
        .name(format!("awc-cap-{name}"))
        .spawn(move || {
            if let Err(e) = capture_loop(target.clone(), sinks, stats.clone(), rec_path, st) {
                eprintln!("[capture {name} {target:?}] error: {e}");
                stats.failed.store(true, Ordering::Relaxed);
            }
            stats.running.store(false, Ordering::Relaxed);
        })
        .expect("could not create the capture thread");
    CaptureHandle { stop, join: Some(join) }
}
