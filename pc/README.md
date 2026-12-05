# audio-wifi-cast — motor y panel de la PC

Workspace Rust:
- `awc-core`: captura por app (WASAPI loopback por proceso), buffers por ruta, mezclador por dispositivo, envío UDP (PCM 16-bit estéreo 48 kHz, paquetes de 5 ms: encabezado de 16 bytes `[magic 0xA7][version 1][flags u16][seq u32][ts_us u64]`, PCM y firma HMAC-SHA256 truncada a 8 bytes; ver [protocolo v1](../docs/protocol-v1.md)), listado de apps con audio.
- `awc-cli`: herramienta de consola para probar el motor.

## Compilar (PowerShell, desde `pc\`)
```powershell
cargo build --release
```

## Usar
Con la app receptora abierta en el celular (y el panel de la PC cerrado, porque ambos usan el puerto 5003):
```powershell
.\target\release\awc-cli.exe list                       # apps con audio, agrupadas por app raíz
.\target\release\awc-cli.exe discover                   # celulares que se anuncian, con su id
.\target\release\awc-cli.exe pair <id> <codigo>         # una sola vez: código de 6 dígitos del celular
.\target\release\awc-cli.exe run cfg.json --secs 60 --rec-dir .\rec
```
`cfg.json` (se recarga sola al guardar; escribir sin BOM). Cada celular emparejado se indica por su `id`
(el que muestra `discover`): la clave sale del almacén y la IP del descubrimiento. Con `id` solo se manda
audio cuando la dirección pasa la verificación `alive` del protocolo (también si se fija con `"addr"`);
mientras tanto figura como «verificando» o «no verificado».
```json
{
  "sources": { "musica": {"match": "Reproductor"}, "tono": {"pid": 1234} },
  "devices": { "celular": {"id": "a1b2c3d4e5f60718"} },
  "routes":  [ {"source": "musica", "device": "celular", "gain": 1.0} ]
}
```
La forma `"nombre": "ip:puerto"` es solo para pruebas: envía paquetes sin firma (`[seq u32][ts_us u64][PCM]`,
sin el encabezado del protocolo) y la app receptora los descarta.

## Panel
`awc-panel/` es una app Tauri 2 (UI estática en `ui/`, backend en `src-tauri/src/main.rs`).
Se compila junto con el resto (`cargo build --release`): `target\release\awc-panel.exe`.
Revisar solo la interfaz con datos falsos: `node serve-ui.js` y abrir `http://localhost:5173/?mock=1`.
Probar el panel real sin tocar la ventana: abrirlo con `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`
y usar `..\tests\cdp.js` (`eval "<js>"`, `shot archivo.png`).
Datos: `%APPDATA%\audio-wifi-cast\devices.json` (celulares emparejados + claves) y `routes.json`.
Protocolo: `..\docs\protocol-v1.md`. Firewall: si se usa sin instalador, permitir `awc-panel.exe` (o `awc-cli.exe`) en redes
privadas (UDP 5003) la primera vez. El instalador crea la regla solo para el panel: UDP 5003 desde la subred local.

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

## Notas
- `--rec-dir` (grabación WAV de diagnóstico) existe solo en `awc-cli`; en `awc-core` está detrás de la feature `rec`.
- Si `devices.json` no se puede leer, se conserva una copia `devices.json.bad` y el panel lo avisa.
- La PC verifica cada celular emparejado antes de mandarle audio (ver `..\docs\protocol-v1.md`): la app Android y el programa de la PC tienen que compilarse del mismo código.
