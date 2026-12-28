//! Lists the applications that have audio sessions, grouped by "root app"
//! (for example, the audio of a WebView2 is attributed to the app that hosts it).

use std::collections::{BTreeMap, HashMap};
use windows::core::{Interface, Result};
use windows::Win32::Foundation::{CloseHandle, S_OK};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    eRender, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2,
    IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};

#[derive(Debug, Clone)]
pub struct AppInfo {
    /// PID of the app root process (the one to capture: it includes its children).
    pub root_pid: u32,
    /// Root executable name (without .exe).
    pub name: String,
    /// PIDs that actually have an audio session.
    pub audio_pids: Vec<u32>,
    pub active: bool,
    /// Instantaneous peak 0.0..1.0 (audible if > 0).
    pub peak: f32,
}

/// Processes that are not considered "the app": when walking up the tree, it stops before them.
const STOP_AT: &[&str] = &[
    "explorer", "services", "svchost", "wininit", "winlogon", "cmd", "powershell", "pwsh",
    "conhost", "windowsterminal", "openconsole", "claude", "code", "system", "smss", "csrss",
    "sihost", "fontdrvhost", "dwm", "runtimebroker", "steam", "bash", "node",
];

fn process_table() -> HashMap<u32, (u32, String)> {
    let mut map = HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return map;
        };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                let name = String::from_utf16_lossy(&e.szExeFile[..len]);
                let name = name.trim_end_matches(".exe").trim_end_matches(".EXE").to_string();
                map.insert(e.th32ProcessID, (e.th32ParentProcessID, name));
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    map
}

fn root_of(pid: u32, table: &HashMap<u32, (u32, String)>) -> u32 {
    let mut cur = pid;
    for _ in 0..16 {
        let Some((ppid, _)) = table.get(&cur) else { break };
        let Some((_, pname)) = table.get(ppid) else { break };
        if *ppid == cur || STOP_AT.contains(&pname.to_lowercase().as_str()) {
            break;
        }
        cur = *ppid;
    }
    cur
}

/// Mutes (or unmutes) the audio sessions of these processes on the PC.
/// Per-process capture is NOT affected: audio keeps reaching the engine even if
/// it does not play through the PC speakers/headphones. Returns how many sessions were changed.
pub fn set_apps_mute(pids: &[u32], mute: bool) -> Result<usize> {
    let mut changed = 0;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let coll = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for di in 0..coll.GetCount()? {
            let dev = coll.Item(di)?;
            let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let Ok(en_s) = mgr.GetSessionEnumerator() else { continue };
            for si in 0..en_s.GetCount()? {
                let Ok(ctl) = en_s.GetSession(si) else { continue };
                let Ok(c2) = ctl.cast::<IAudioSessionControl2>() else { continue };
                let Ok(pid) = c2.GetProcessId() else { continue };
                if !pids.contains(&pid) {
                    continue;
                }
                if let Ok(vol) = ctl.cast::<ISimpleAudioVolume>() {
                    if vol.SetMute(mute, std::ptr::null()).is_ok() {
                        changed += 1;
                    }
                }
            }
        }
    }
    Ok(changed)
}

pub fn list_audio_apps() -> Result<Vec<AppInfo>> {
    let table = process_table();
    let mut apps: BTreeMap<u32, AppInfo> = BTreeMap::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let coll = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for di in 0..coll.GetCount()? {
            let dev = coll.Item(di)?;
            let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let Ok(en_s) = mgr.GetSessionEnumerator() else { continue };
            for si in 0..en_s.GetCount()? {
                let Ok(ctl) = en_s.GetSession(si) else { continue };
                let Ok(c2) = ctl.cast::<IAudioSessionControl2>() else { continue };
                // S_OK = system sounds session; S_FALSE (also "success") = normal app
                if c2.IsSystemSoundsSession() == S_OK {
                    continue;
                }
                let Ok(pid) = c2.GetProcessId() else { continue };
                if pid == 0 {
                    continue;
                }
                let active = ctl.GetState().map(|s| s == AudioSessionStateActive).unwrap_or(false);
                let peak = ctl
                    .cast::<IAudioMeterInformation>()
                    .and_then(|m| m.GetPeakValue())
                    .unwrap_or(0.0);
                let root = root_of(pid, &table);
                let name = table.get(&root).map(|(_, n)| n.clone()).unwrap_or_else(|| format!("pid{root}"));
                let e = apps.entry(root).or_insert(AppInfo {
                    root_pid: root,
                    name,
                    audio_pids: Vec::new(),
                    active: false,
                    peak: 0.0,
                });
                if !e.audio_pids.contains(&pid) {
                    e.audio_pids.push(pid);
                }
                e.active |= active;
                e.peak = e.peak.max(peak);
            }
        }
    }
    Ok(apps.into_values().collect())
}
