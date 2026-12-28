# audio-wifi-cast — PC engine and panel

Rust workspace:
- `awc-core`: per-app capture (per-process WASAPI loopback), per-route buffers, per-device mixer, UDP sending (16-bit stereo PCM at 48 kHz, 5 ms packets: 16-byte header `[magic 0xA7][version 1][flags u16][seq u32][ts_us u64]`, PCM and an HMAC-SHA256 signature truncated to 8 bytes; see [protocol v1](../docs/protocol-v1.md)), and listing of apps with audio.
- `awc-cli`: console tool for testing the engine.

## Build (PowerShell, from `pc\`)
```powershell
cargo build --release
```

## Use
With the receiver app open on the phone (and the PC panel closed, because both use port 5003):
```powershell
.\target\release\awc-cli.exe list                       # apps with audio, grouped by root app
.\target\release\awc-cli.exe discover                   # phones that announce themselves, with their id
.\target\release\awc-cli.exe pair <id> <code>           # once only: 6-digit code from the phone
.\target\release\awc-cli.exe run cfg.json --secs 60 --rec-dir .\rec
```
`cfg.json` (reloaded automatically on save; write it without a BOM). Each paired phone is referred to by its `id`
(the one `discover` shows): the key comes from the store and the IP from discovery. With `id`, audio is only sent
when the address passes the protocol's `alive` verification (also if it is fixed with `"addr"`);
until then it is shown as "verifying" or "not verified".
```json
{
  "sources": { "music": {"match": "Player"}, "tone": {"pid": 1234} },
  "devices": { "phone": {"id": "a1b2c3d4e5f60718"} },
  "routes":  [ {"source": "music", "device": "phone", "gain": 1.0} ]
}
```
The `"name": "ip:port"` form is for testing only: it sends unsigned packets (`[seq u32][ts_us u64][PCM]`,
without the protocol header) and the receiver app discards them.

## Panel
`awc-panel/` is a Tauri 2 app (static UI in `ui/`, backend in `src-tauri/src/main.rs`).
It is built together with the rest (`cargo build --release`): `target\release\awc-panel.exe`.
To check only the interface with fake data: `node serve-ui.js` and open `http://localhost:5173/?mock=1`.
To test the real panel without touching the window: open it with `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`
and use `..\tests\cdp.js` (`eval "<js>"`, `shot file.png`).
Data: `%APPDATA%\audio-wifi-cast\devices.json` (paired phones + keys) and `routes.json`.
Protocol: `..\docs\protocol-v1.md`. Firewall: if used without the installer, allow `awc-panel.exe` (or `awc-cli.exe`) on private
networks (UDP 5003) the first time. The installer creates the rule for the panel only: UDP 5003 from the local subnet.

## Things I learned (they matter for the design)
- Muting an app on the PC (audio session) also mutes its per-process capture. To keep it from sounding on the PC, send it to another (virtual) output from the Windows settings.
- Windows "process tree" capture does NOT include grandchildren: capturing the root PID of an app (e.g. Player.exe) gives silence. You have to capture the processes that actually have an audio session (`list` shows them under "PIDs with audio"); the engine does this by itself with `"match"`.
- One source can go to several devices (each route has its own buffer) and several sources to one device (they are summed with clipping on the PC).
- The captured audio still plays through the PC speakers as well.

## Audio inputs (since 0.2.0)
Besides apps, a source can be a Windows input device (microphone, line input, USB sound card).
Windows converts it to 48 kHz stereo even if it is mono or at another rate.
- Panel: they appear in the sidebar under "Audio inputs"; drag them to a phone like an app.
- CLI: `awc-cli inputs` lists them; in the config use `"voice": {"input": "part of the name"}` (or the id, or `"default"`).

## Notes
- `--rec-dir` (diagnostic WAV recording) exists only in `awc-cli`; in `awc-core` it is behind the `rec` feature.
- If `devices.json` cannot be read, a copy `devices.json.bad` is kept and the panel warns about it.
- The PC verifies each paired phone before sending it audio (see `..\docs\protocol-v1.md`): the Android app and the PC program must be built from the same code.
