# audio-wifi-cast

Manda el audio de **aplicaciones concretas** (o de un micrófono / entrada de línea) desde una PC con Windows 11
a uno o más celulares o tablets Android por WiFi, con la menor demora posible.

Pensado para streaming: la persona frente a la cámara escucha un video o una app con auriculares sin que
el micrófono lo vuelva a recoger.

![Panel de control (datos de ejemplo)](docs/panel.png)

## Qué hace
- Captura por aplicación (WASAPI loopback por proceso) y dispositivos de entrada de Windows.
- Panel con tarjetas arrastrables: cada celular es una columna; volumen por ruta; mezcla de varias fuentes.
- Descubrimiento automático y emparejamiento con un código de 6 dígitos; paquetes firmados con HMAC.
- Receptor Android nativo (Kotlin + Oboe) con colchón anti-cortes adaptable.

## Estado
Proyecto funcional pero joven. Probado con dos equipos Android a la vez en WiFi de 5 GHz.

Limitaciones conocidas:
- El audio **no va cifrado** (solo firmado). Usalo en redes de confianza.
- La demora de punta a punta todavía no está medida con instrumental.
- En WiFi de 2,4 GHz aparecen cortes.

## Estructura
| Carpeta | Contenido |
|---|---|
| `pc/` | Motor en Rust (`awc-core`), consola (`awc-cli`), panel Tauri 2 (`awc-panel`) e instalador NSIS |
| `android/` | App receptora (minSdk 26) |
| `docs/` | [Protocolo v1](docs/protocol-v1.md) y [guía de uso](docs/guia-instalacion.md) |
| `tests/` | Cliente de protocolo en Python y utilidad de depuración del panel |
| `branding/` | Ícono y scripts que generan sus variantes |

## Compilar

### PC (Windows 11 x64)
Requisitos: Rust estable, Visual Studio Build Tools (C++), WebView2.
```powershell
cd pc
cargo build --release
```
Ejecutables en `pc\target\release\` (`awc-panel.exe`, `awc-cli.exe`). Instalador (requiere NSIS):
```powershell
.\installer\build-installer.ps1 -Version 0.2.0
```

### Android
Requisitos: JDK 21, Android SDK 35, NDK 27.3.13750724, CMake 3.22.1, Gradle 8.14.3. Definí `ANDROID_HOME`.
```powershell
cd android
gradle assembleDebug
```
Para firmar una versión de entrega, creá `android/keystore.properties` (no se versiona) con
`storeFile`, `storePassword`, `keyAlias` y `keyPassword`.
