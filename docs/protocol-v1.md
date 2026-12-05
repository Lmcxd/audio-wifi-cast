# audio-wifi-cast — protocolo v1

Fuente de verdad para la app de la PC (Rust, `pc/awc-core`) y la app Android. Todo en la red WiFi local.
Enteros en little-endian. Cadenas JSON en UTF-8. Un datagrama UDP = un mensaje.

## Puertos
| Puerto | Dónde escucha | Para qué |
|---|---|---|
| 5003/udp | la PC | anuncios (beacons) de los celulares |
| 5004/udp | el celular | audio |
| 5006/udp | el celular | control (emparejar, olvidar, info) |

## 1. Anuncio (celular -> difusión, cada 1 s mientras la app/servicio está activo)
Se envía a `255.255.255.255:5003` y también a la dirección de difusión de la subred
(`ip | ~mascara`). JSON:
```json
{"awc":1,"id":"a1b2c3d4e5f60718","name":"Celular de prueba","audio":5004,"ctrl":5006,"paired":"pc-id-o-vacio"}
```
- `id`: 16 hex, aleatorio, se genera una vez y se guarda.
- `name`: nombre visible (por defecto `Build.MODEL`).
- `paired`: id de la PC con la que está emparejado, o `""` si no lo está.
La PC toma la IP de origen del datagrama como dirección del celular.

## 2. Emparejamiento (PC -> celular, puerto de control; el celular contesta a la IP:puerto de origen)
El celular sin emparejar muestra un **código de 6 dígitos** (se genera al abrir por primera vez y se
regenera tras emparejar u olvidar). Tras 5 intentos fallidos: código nuevo y se ignoran los
pedidos de emparejar durante 30 s.

Notación: `H(k, a, b, ...) = HMAC-SHA256(k, a || 0x00 || b || 0x00 ...)` (partes separadas por un
byte 0x00; `||` concatenación; `n1`,`n2` son los 16 bytes crudos).

1. PC genera `n1` (16 bytes aleatorios) y calcula:
   - `k0 = SHA256("awc1|" + codigo)` (código en ASCII, p. ej. `123456`)
   - `proof = H(k0, "pair", pc_id, n1)`
   y envía:
   ```json
   {"t":"pair","pc":"<pc_id>","pcname":"STUDIO-PC","n1":"<32 hex>","proof":"<64 hex>"}
   ```
2. El celular (sin emparejar, no bloqueado) calcula lo mismo con su código. Si `proof` no coincide:
   `{"t":"error","e":"code"}` (cuenta un intento fallido). Si coincide:
   - genera `n2` (16 bytes aleatorios), `K = H(k0, "key", n1, n2)` (32 bytes),
   - guarda `(pc_id, pcname, K)`, deja de estar sin emparejar,
   - contesta `{"t":"paired","n2":"<32 hex>","proof":"<64 hex>"}` con `proof = H(K, "phone", n1, n2)`.
3. La PC calcula `K` igual, verifica `proof` y guarda `(device_id, K)`.

Estando emparejado, un `pair` nuevo se rechaza con `{"t":"error","e":"already"}` hasta olvidar.

### Olvidar
- Desde el celular: botón "Olvidar PC" (borra clave y pc_id, genera código nuevo).
- Desde la PC: `{"t":"unpair","pc":"<pc_id>","mac":"<64 hex>"}` con `mac = H(K, "unpair", pc_id)`;
  el celular verifica, olvida y contesta `{"t":"unpaired"}`.

### Info
`{"t":"info"}` -> el celular contesta `{"t":"info", ...campos del anuncio..., "rx":N,"bad":N,"underruns":N}`
(`rx` = paquetes de audio válidos, `bad` = rechazados por firma).

## 3. Audio (PC -> celular, puerto 5004)
Paquete = encabezado de 16 bytes + PCM + firma de 8 bytes:
```
off  tam  campo
0    1    magic = 0xA7
1    1    version = 1
2    2    flags (0)
4    4    seq (u32, +1 por paquete; se envuelve)
8    8    ts_us (u64, microsegundos desde 1970 en la PC)
16   N    PCM int16 estéreo entrelazado (L,R), 48 000 Hz; N = cuadros*4 (normal: 240 cuadros = 960 B)
16+N 8    firma = HMAC-SHA256(K, encabezado(16) || PCM)[0..8]
```
El celular descarta (y cuenta en `bad`) todo paquete con magic/version distintos, longitud < 28 o firma
inválida, y no reproduce nada si no está emparejado. No restringe por IP de origen.

## Vectores de prueba
Entradas: `codigo="123456"`, `pc_id="pc-test"`, `n1=000102030405060708090a0b0c0d0e0f`,
`n2=101112131415161718191a1b1c1d1e1f`.
```
k0          = 52e9e67bd4115ea7b4030ef97195276603eeca136f839e507b76ed32a42d1283
proof (pc)  = 8ff7d83761d3933a1c36a91307627e4b7a249c5b8853710265a1b9f001858902
K           = a95d7a534df93be1b13b411bdd3d88735ffa9a510bab22918302cac6f02bbc73
proof (cel) = 87453cb5d6b4c449aba5544cc7568f0adb4faa9f930ab9b92bd902f3af21032f
unpair mac  = 18cc45c584bff3ae4a1e965a0d20c72b1f40980c1b89057de33c782feaf84c3c
```
Paquete de audio de ejemplo con esa `K`: `seq=42`, `ts_us=1234567890123`,
encabezado = `a70100002a000000cb04fb711f010000`, PCM = `0100ffff0200feff` (2 cuadros: (1,-1),(2,-2)),
firma = `ce6cadebe0561871`.

## Limitaciones conocidas
- El código de 6 dígitos permite un ataque de fuerza bruta *offline* si alguien graba el intercambio de
  emparejamiento; la firma evita audio falso pero el audio **no va cifrado**. Endurecer (SPAKE2/Noise,
  cifrado ChaCha20-Poly1305) queda para después.
- Sin protección contra repetición más allá del número de secuencia.
