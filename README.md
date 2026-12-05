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

Todavía **no hay Releases** publicadas: el instalador de la PC y el APK se compilan desde el código
(ver [Compilar](#compilar)).

Limitaciones conocidas:
- El audio **no va cifrado** (solo firmado) y el emparejamiento es débil: ver [Seguridad](#seguridad).
- La demora de punta a punta todavía no está medida con instrumental.
- En WiFi de 2,4 GHz aparecen cortes.

## Seguridad
- El audio viaja **sin cifrar**: quien pueda capturar el tráfico de la red puede escucharlo.
- La PC solo manda audio a una dirección que demuestre tener la clave del celular emparejado, así que un
  anuncio falso no lo desvía. La app del celular tiene que estar actualizada: las anteriores a este
  [cambio de protocolo](docs/protocol-v1.md#verificar-la-dirección-alive) dejan de recibir audio.
- Los paquetes van firmados con una clave que se obtiene al emparejar, pero esa clave depende de un código
  de solo 6 dígitos. Quien **capture o suplante el emparejamiento** (grabando el intercambio o haciéndose
  pasar por el celular o la PC) puede probar todos los códigos fuera de línea, deducir la clave y
  **falsificar audio**.
- Por eso: **emparejá solo en redes de confianza** y usá el programa en redes de confianza. Si emparejaste
  en una red dudosa, olvidá el celular y volvé a emparejarlo en una segura.

Detalles en el [protocolo v1](docs/protocol-v1.md#limitaciones-conocidas).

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
.\installer\build-installer.ps1      # la versión sale de tauri.conf.json (o pasá -Version x.y.z)
```

### Android
Requisitos: JDK 21, Android SDK 35, NDK 27.3.13750724 y CMake 3.22.1. Definí `ANDROID_HOME`.
Gradle 8.14.3 lo baja el wrapper incluido (la primera compilación necesita Internet).
```powershell
cd android
.\gradlew.bat assembleDebug       # en Linux/macOS: ./gradlew (o sh gradlew)
```
APK de prueba: `android\app\build\outputs\apk\debug\app-debug.apk`.

Para una versión de entrega, creá `android/keystore.properties` (no se versiona) con
`storeFile`, `storePassword`, `keyAlias` y `keyPassword`, y compilá:
```powershell
.\gradlew.bat assembleRelease
```
APK: `android\app\build\outputs\apk\release\app-release.apk` (sin `keystore.properties` sale como
`app-release-unsigned.apk`, que Android no deja instalar).

## Pruebas
```powershell
cd pc
cargo test --release
```
```powershell
cd android
.\gradlew.bat testDebugUnitTest
```
La integración continua ([ci.yml](.github/workflows/ci.yml)) compila y prueba la PC en Windows y, en el
receptor Android, ejecuta `testDebugUnitTest assembleDebug` con JDK 21.

## Licencia
[MIT](LICENSE). Las dependencias conservan sus propias licencias: ver [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
