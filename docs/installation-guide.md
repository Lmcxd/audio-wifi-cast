# Audio WiFi Cast: installation and user guide

Sends the audio of a PC app to one or more Android phones or tablets over WiFi, so the person in front of the camera can hear it on headphones without the microphone picking it up.

## What you need
There are **no published downloads yet** (Releases): both files are produced by building the code, as explained in the [README](../README.md#build).
1. `AudioWiFiCast-Setup-<version>.exe`: installer for the PC (Windows 11, 64-bit).
2. The receiver APK: the app for each Android phone or tablet.

## 1. Install on the PC (2 minutes)
1. Double-click `AudioWiFiCast-Setup-<version>.exe`.
2. If Windows shows "Windows protected your PC": **More info** → **Run anyway**. (This happens because the installer is not digitally signed.)
3. Accept the administrator prompt. Next → Install → Finish.
4. A desktop shortcut and a Start menu shortcut are created. The installer also creates the Firewall rule so the phones can be seen (for this program only: UDP port 5003, from your local network, on private or domain networks).

## 2. Install on each phone or tablet
1. Copy the APK to the device (USB cable, Drive, or WhatsApp to yourself).
2. Open it on the device. Android asks you to allow installing apps from that source: accept.
   - On Xiaomi/Redmi you also have to enable **Install via USB** if you install from the PC with a cable.
3. Open **AWC Receiver**. Accept the notifications permission (it keeps the app alive with the screen off).
4. A **6-digit code** appears on screen. Leave the app open.

## 3. Pair (once per device)
1. On the PC, open **Audio WiFi Cast**. The phone shows up on its own as "Unpaired".
2. Type the 6-digit code from its screen and tap **Pair**.
3. Done: it changes to "Online · paired". You don't have to repeat this, even if you restart everything.

## 4. Use
1. Start playing the app (YouTube Music, the browser, anything). It appears on the left under "Apps with audio".
2. **Drag** the app to the column of the phone that should play it.
3. Use the card's slider to raise or lower the volume. Use the **×** to remove it.
4. One app can go to several phones, and one phone can play several apps.

## To make it sound good (important)
- **Wired headphones on the phone.** With a cable the delay is about 50 ms. Through the phone speaker or Bluetooth it is much higher (Bluetooth adds 150 to 250 ms).
- **5 GHz WiFi** and the phone close to the router. 2.4 GHz has more interference and can drop out.
- **Turn off Dolby and sound effects** on the phone if it has them: on some devices they force a slower audio path.
- **Battery saving:** leave the app unrestricted in battery settings, or Android may put it to sleep.
- The PC and the phones must be **on the same WiFi network**. A "guest" network or one with "client isolation" will not work.

## If something goes wrong
| Symptom | What to try |
|---|---|
| The phone does not appear on the PC | 1) same WiFi network; 2) the app open on the phone; 3) close and reopen the PC program; 4) in Windows Firewall, make sure **Audio WiFi Cast** is allowed on private networks; 5) make sure the PC's network is set to "Private" (Settings → Network). |
| The phone shows "Not verified" and gets no audio | Update the phone app with the one built from the same code as the PC program (older ones do not answer the verification; you do not need to pair again) and keep the service running. If it is already up to date, check that the network does not isolate devices from each other. |
| "Wrong code" | Look at the current code on the phone (it changes after 5 failed attempts and pairing is locked for 30 s; the lock doubles with each new round). |
| The audio cuts out | Move the phone closer to the router; use 5 GHz; on the phone, raise the **Buffer** under "Details". |
| The phone is paired with another PC | On the phone tap **Forget PC** and pair again. |
| The app I dragged is silent | The app has to be playing on the PC. If it is closed, the route waits and comes back on its own. |

## Data and uninstalling
- Paired phones and routes are stored in `%APPDATA%\audio-wifi-cast`. They are not deleted on uninstall, so you don't have to pair again.
- Uninstall: Settings → Apps → **Audio WiFi Cast** → Uninstall (this also removes the Firewall rule).

## Security (what it protects and what it doesn't)
- The paired phone discards audio that is not signed with the key agreed on at pairing. That stops anyone without the key, but the protection is limited (see below).
- The key depends on a code of only 6 digits: anyone who **captures or impersonates the pairing** can work it out by trying every code and **forge audio**. Pair **only on trusted networks**; if you did it on a doubtful network, tap **Forget PC** on the phone and pair again on a safe one.
- The audio is **not encrypted**: anyone with access to your WiFi could listen to it by capturing the traffic. Use a trusted network.

## Network: what matters most for quality
- Phone on **5 GHz** WiFi. On 2.4 GHz dropouts are common.
- If possible, connect the **PC by cable** to the same router (avoids crossing the air twice).
- Keep the phone screen on during streaming (keeps the low-latency WiFi mode).
