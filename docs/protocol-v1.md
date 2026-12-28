# audio-wifi-cast — protocol v1

Source of truth for the PC app (Rust, `pc/awc-core`) and the Android app. Everything runs on the local WiFi network.
Integers are little-endian. JSON strings are UTF-8. One UDP datagram = one message.

## Ports
| Port | Where it listens | What for |
|---|---|---|
| 5003/udp | the PC | announcements (beacons) from the phones |
| 5004/udp | the phone | audio |
| 5006/udp | the phone | control (pair, forget, info, address verification) |

## 1. Announcement (phone -> broadcast, every 1 s while the app/service is active)
Sent to `255.255.255.255:5003` and also to the subnet's broadcast address
(`ip | ~mask`). JSON:
```json
{"awc":1,"id":"a1b2c3d4e5f60718","name":"Test phone","audio":5004,"ctrl":5006,"paired":"pc-id-or-empty"}
```
- `id`: 16 hex, random, generated once and saved.
- `name`: display name (`Build.MODEL` by default).
- `paired`: id of the PC it is paired with, or `""` if it is not paired.
The PC takes the datagram's source IP as the phone's **candidate** address: the announcement is not
authenticated, so a paired phone is not sent audio until that address is verified
(section 2, "Verifying the address"). For paired phones the fixed ports in the table apply
(5004 and 5006), not the `audio`/`ctrl` fields of the announcement.

## 2. Pairing (PC -> phone, control port; the phone answers to the source IP:port)
An unpaired phone shows a **6-digit code** (generated on first launch and
regenerated after pairing or forgetting). After each round of 5 failed attempts: a new code, and pairing
requests are ignored for a lock that doubles each round (30 s, 60 s, 120 s... up to
1 h). The counter and the lock are stored on the phone (they survive restarts) and only reset
on a successful pairing or when "Forget PC" is tapped on the phone. The screen shows the number of
failed attempts and the source IP of the latest ones. Since the PC resends the same datagram if the
answer is slow, an identical wrong request (`pc`, `n1` and `proof`) repeated within 10 s is answered
the same way without counting as another attempt.

Notation: `H(k, a, b, ...) = HMAC-SHA256(k, a || 0x00 || b || 0x00 ...)` (parts separated by a
0x00 byte; `||` is concatenation; `n1`,`n2` are the raw 16 bytes).

1. The PC generates `n1` (16 random bytes) and computes:
   - `k0 = SHA256("awc1|" + code)` (code in ASCII, e.g. `123456`)
   - `proof = H(k0, "pair", pc_id, n1)`
   and sends:
   ```json
   {"t":"pair","pc":"<pc_id>","pcname":"STUDIO-PC","n1":"<32 hex>","proof":"<64 hex>"}
   ```
2. The phone (unpaired, not locked) computes the same with its code. If `proof` does not match:
   `{"t":"error","e":"code"}` (counts as a failed attempt). If it matches:
   - it generates `n2` (16 random bytes), `K = H(k0, "key", n1, n2)` (32 bytes),
   - it saves `(pc_id, pcname, K)` and is no longer unpaired,
   - it answers `{"t":"paired","n2":"<32 hex>","proof":"<64 hex>"}` with `proof = H(K, "phone", n1, n2)`.
3. The PC computes `K` the same way, verifies `proof` and saves `(device_id, K)`.

While paired, a new `pair` is rejected with `{"t":"error","e":"already"}` until it is forgotten.

### Forgetting
- From the phone: "Forget PC" button (deletes the key and pc_id, generates a new code).
- From the PC: `{"t":"unpair","pc":"<pc_id>","mac":"<64 hex>"}` with `mac = H(K, "unpair", pc_id)`;
  the phone verifies, forgets and answers `{"t":"unpaired"}`.

### Info
`{"t":"info"}` -> the phone answers `{"t":"info", ...announcement fields..., "rx":N,"bad":N,"underruns":N}`
(`rx` = valid audio packets, `bad` = rejected because of the signature).

### Verifying the address (alive)
**Protocol change:** before sending audio to the IP of a paired phone, the PC challenges it on
the control port. Receiver apps older than this message do not answer and **stop receiving
audio**: the app has to be updated (the pairing is kept). A new app keeps receiving from
an older PC.

PC -> phone (`ip` = the request's destination IPv4 address, as text; `n` = 16 fresh random bytes):
```json
{"t":"alive","pc":"<pc_id>","ip":"<destination ip>","n":"<32 hex>","mac":"<64 hex>"}
```
with `mac = H(K, "alive-req", pc_id, n, ip)` (`n` is the raw 16 bytes, `ip` the ASCII text).

The phone answers **only if** it is paired with that `pc`, the request's `mac` is valid and `ip` is one
of its local IPv4 addresses (active interfaces, no loopback or point-to-point):
```json
{"t":"alive","mac":"<64 hex>"}
```
with `mac = H(K, "alive", n, ip)`. In any other case it does not answer. Since the IP is inside both MACs
and has to be the phone's own, someone who announces a phone's id with their own IP cannot forward the challenge to
the real phone nor use its answer.

PC behavior (`pc/awc-core/src/verify.rs`):
- It sends audio only to the verified address. Verification runs in the background.
- It repeats every ~10 s; it stops sending after 3 consecutive failures (retries every 1 s; each attempt sends
  the request up to 4 times). If that address has also stopped announcing itself, it checks right away and a single
  failure is enough.
- An announcement with a different IP does not replace the verified one. Other addresses are only tried when there is no
  verified one, or the verified one stopped announcing, stopped saying it is paired, or stopped answering; one
  replaces the verified one only if it passes the challenge.

## 3. Audio (PC -> phone, port 5004)
Packet = 16-byte header + PCM + 8-byte signature:
```
off  size field
0    1    magic = 0xA7
1    1    version = 1
2    2    flags (0)
4    4    seq (u32, +1 per packet; wraps around)
8    8    ts_us (u64, microseconds since 1970 on the PC)
16   N    interleaved stereo int16 PCM (L,R), 48,000 Hz; N = frames*4 (normal: 240 frames = 960 B)
16+N 8    signature = HMAC-SHA256(K, header(16) || PCM)[0..8]
```
The phone discards (and counts in `bad`) any packet with a different magic/version, length < 28 or an invalid
signature, and plays nothing if it is not paired. It does not restrict by source IP.

### Replay
With the signature already verified, the phone only accepts a packet if its `ts_us` is greater than the maximum
accepted with the same key minus 200 ms (margin for reordering); within that margin it does not accept
the same (`ts_us`, `seq`) pair twice. Older ones are counted in `bad`. The maximum is saved every
1 s and when the service stops; after the app restarts, a `ts_us` greater than the saved one is required, with no margin.
It is reset on pairing or forgetting.

`ts_us` comes from the PC's wall clock. While the program stays open it never sends it backwards:
if the clock goes back, `ts_us` advances at half speed until the clock catches up with it. If in addition the program
restarts with the clock behind the maximum already accepted by the phone (by more than the margin), the audio
is rejected until it is exceeded or until you **forget and pair again**, which is the chosen way out: the phone
shows a warning on screen. The phone does not recover by itself on purpose, because to it a clock that is behind cannot be
told apart from a replayed recording.

## Test vectors
Inputs: `code="123456"`, `pc_id="pc-test"`, `n1=000102030405060708090a0b0c0d0e0f`,
`n2=101112131415161718191a1b1c1d1e1f`.
```
k0          = 52e9e67bd4115ea7b4030ef97195276603eeca136f839e507b76ed32a42d1283
proof (pc)  = 8ff7d83761d3933a1c36a91307627e4b7a249c5b8853710265a1b9f001858902
K           = a95d7a534df93be1b13b411bdd3d88735ffa9a510bab22918302cac6f02bbc73
proof (ph)  = 87453cb5d6b4c449aba5544cc7568f0adb4faa9f930ab9b92bd902f3af21032f
unpair mac  = 18cc45c584bff3ae4a1e965a0d20c72b1f40980c1b89057de33c782feaf84c3c
```
Address verification with that `K`, `pc_id="pc-test"`, `n=202122232425262728292a2b2c2d2e2f`,
`ip="192.0.2.10"`:
```
alive mac (request)  = 1957c6ed5d263fff35bc2448445e4c06fc33c326ff2a8f29d4b56981aea11869
alive mac (response) = 4bb54dc04e7d4368249ba0318ad2a0988035c1b77c8f4da7a08f9524369f3b3b
```
Sample audio packet with that `K`: `seq=42`, `ts_us=1234567890123`,
header = `a70100002a000000cb04fb711f010000`, PCM = `0100ffff0200feff` (2 frames: (1,-1),(2,-2)),
signature = `ce6cadebe0561871`.

## Known limitations
- The 6-digit code allows an *offline* brute-force attack if someone records the pairing
  exchange; the signature prevents forged audio only as long as nobody has worked out the key that way, and the audio
  **is not encrypted**. Hardening (SPAKE2/Noise, ChaCha20-Poly1305 encryption) is left for later.
- Address verification prevents a fake announcement from diverting the audio, but it does not protect against someone who can
  intercept the traffic (e.g. ARP spoofing). If another device takes over the phone's IP, it can receive
  audio until verification fails (seconds). A flood of announcements with many fake IPs
  can delay or prevent verification of the real one (it cuts the service, it does not divert audio).
- Replay protection depends on the PC's clock (section 3, "Replay"); if the app dies
  without stopping the service, what was received in the last second before dying could be replayed once.
