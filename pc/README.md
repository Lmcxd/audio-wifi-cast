# audio-wifi-cast — motor y panel de la PC

Workspace Rust:
- `awc-core`: captura por app (WASAPI loopback por proceso), buffers por ruta, mezclador por dispositivo, envío UDP (PCM 16-bit estéreo 48 kHz, paquetes de 5 ms: `[seq u32][ts_us u64][PCM]`), listado de apps con audio.
- `awc-cli`: herramienta de consola para probar el motor.

## Compilar (PowerShell, desde `pc\`)
```powershell
cargo build --release
```

## Usar
```powershell
.\target\release\awc-cli.exe list                       # apps con audio, agrupadas por app raíz
.\target\release\awc-cli.exe run cfg.json --secs 60 --rec-dir .\rec
```
`cfg.json` (se recarga sola al guardar; escribir sin BOM):
```json
{
  "sources": { "musica": {"match": "Reproductor"}, "tono": {"pid": 1234} },
  "devices": { "celular": "192.168.1.10:5004", "tablet": "192.168.1.11:5004" },
  "routes":  [ {"source": "musica", "device": "celular", "gain": 1.0} ]
}
```

## Panel
`awc-panel/` es una app Tauri 2 (UI estática en `ui/`, backend en `src-tauri/src/main.rs`).
Se compila junto con el resto (`cargo build --release`): `target\release\awc-panel.exe`.
Revisar solo la interfaz con datos falsos: `node serve-ui.js` y abrir `http://localhost:5173/?mock=1`.
Probar el panel real sin tocar la ventana: abrirlo con `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`
y usar `..\tests\cdp.js` (`eval "<js>"`, `shot archivo.png`).
Datos: `%APPDATA%\audio-wifi-cast\devices.json` (celulares emparejados + claves) y `routes.json`.
Protocolo: `..\docs\protocol-v1.md`. Firewall: permitir `awc-panel.exe` en redes privadas (UDP 5003) la primera vez.

## Cosas que aprendí (importan para el diseño)
- Silenciar una app en la PC (sesión de audio) también silencia su captura por proceso. Para que no suene en la PC hay que enviarla a otra salida (virtual) desde los ajustes de Windows.
- La captura "por árbol de procesos" de Windows NO incluye a los nietos: capturar el PID raíz de una app (p. ej. Reproductor.exe) da silencio. Hay que capturar los procesos que realmente tienen sesión de audio (`list` los muestra en "PIDs con audio"); el motor lo hace solo con `"match"`.
- Una fuente puede ir a varios dispositivos (cada ruta tiene su propio buffer) y varias fuentes a un dispositivo (se suman con saturación en la PC).
- El audio capturado sigue saliendo también por los parlantes de la PC.

## Entradas de audio (desde 0.2.0)
Además de apps, una fuente puede ser un dispositivo de entrada de Windows (micrófono, entrada de línea, placa USB).
Windows la convierte a 48 kHz estéreo aunque sea mono o de otra frecuencia.
- Panel: aparecen en el lateral bajo "Entradas de audio"; se arrastran a un celular como una app.
- CLI: `awc-cli inputs` las lista; en la config `"voz": {"input": "parte del nombre"}` (o el id, o `"default"`).
