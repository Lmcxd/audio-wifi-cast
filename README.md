# audio-wifi-cast

Sends the audio of **specific applications** (or a microphone / line input) from a Windows 11 PC
to one or more Android phones or tablets over WiFi, with as little delay as possible.

Built for streaming: the person in front of the camera listens to a video or an app on headphones without
the microphone picking it up again.

![Control panel (sample data)](docs/panel.png)

## What it does
- Per-application capture (per-process WASAPI loopback) and Windows input devices.
- Panel with draggable cards: each phone is a column; per-route volume; mixing of several sources.
- Automatic discovery and pairing with a 6-digit code; packets signed with HMAC.
- Native Android receiver (Kotlin + Oboe) with an adaptive anti-dropout buffer.

## Status
Working but young project. Tested with two Android devices at once on 5 GHz WiFi.

There are **no published Releases** yet: the PC installer and the APK are built from the source
(see [Build](#build)).

Known limitations:
- The audio is **not encrypted** (only signed) and pairing is weak: see [Security](#security).
- End-to-end delay has not been measured with instruments yet.
- On 2.4 GHz WiFi there are dropouts.

## Security
- The audio travels **unencrypted**: anyone who can capture the network traffic can listen to it.
- The PC only sends audio to an address that proves it has the paired phone's key, so a fake
  announcement cannot divert it. The phone app has to be up to date: versions older than this
  [protocol change](docs/protocol-v1.md#verifying-the-address-alive) stop receiving audio.
- Packets are signed with a key obtained at pairing, but that key depends on a code of only 6 digits.
  Anyone who **captures or impersonates the pairing** (by recording the exchange or by posing as the
  phone or the PC) can try every code offline, work out the key and **forge audio**.
- Therefore: **pair only on trusted networks** and use the program on trusted networks. If you paired
  on a doubtful network, forget the phone and pair it again on a safe one.

Details in [protocol v1](docs/protocol-v1.md#known-limitations).

## Layout
| Folder | Contents |
|---|---|
| `pc/` | Rust engine (`awc-core`), console tool (`awc-cli`), Tauri 2 panel (`awc-panel`) and NSIS installer |
| `android/` | Receiver app (minSdk 26) |
| `docs/` | [Protocol v1](docs/protocol-v1.md) and [user guide](docs/installation-guide.md) |
| `tests/` | Python protocol client and panel debugging utility |
| `branding/` | Icon and scripts that generate its variants |

## Build

### PC (Windows 11 x64)
Requirements: stable Rust, Visual Studio Build Tools (C++), WebView2.
```powershell
cd pc
cargo build --release
```
Executables in `pc\target\release\` (`awc-panel.exe`, `awc-cli.exe`). Installer (requires NSIS):
```powershell
.\installer\build-installer.ps1      # the version comes from tauri.conf.json (or pass -Version x.y.z)
```

### Android
Requirements: JDK 21, Android SDK 35, NDK 27.3.13750724 and CMake 3.22.1. Set `ANDROID_HOME`.
Gradle 8.14.3 is downloaded by the included wrapper (the first build needs Internet).
```powershell
cd android
.\gradlew.bat assembleDebug       # on Linux/macOS: ./gradlew (or sh gradlew)
```
Test APK: `android\app\build\outputs\apk\debug\app-debug.apk`.

For a release build, create `android/keystore.properties` (not versioned) with
`storeFile`, `storePassword`, `keyAlias` and `keyPassword`, and build:
```powershell
.\gradlew.bat assembleRelease
```
APK: `android\app\build\outputs\apk\release\app-release.apk` (without `keystore.properties` it comes out as
`app-release-unsigned.apk`, which Android will not let you install).

## Tests
```powershell
cd pc
cargo test --release
```
```powershell
cd android
.\gradlew.bat testDebugUnitTest
```
Continuous integration ([ci.yml](.github/workflows/ci.yml)) builds and tests the PC side on Windows and, for the
Android receiver, runs `testDebugUnitTest assembleDebug` with JDK 21.

## License
[MIT](LICENSE). Dependencies keep their own licenses: see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
