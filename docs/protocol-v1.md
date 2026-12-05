# audio-wifi-cast — protocolo v1

Fuente de verdad para la app de la PC (Rust, `pc/awc-core`) y la app Android. Todo en la red WiFi local.
Enteros en little-endian. Cadenas JSON en UTF-8. Un datagrama UDP = un mensaje.

## Puertos
| Puerto | Dónde escucha | Para qué |
|---|---|---|
| 5003/udp | la PC | anuncios (beacons) de los celulares |
| 5004/udp | el celular | audio |
| 5006/udp | el celular | control (emparejar, olvidar, info, verificar dirección) |

## 1. Anuncio (celular -> difusión, cada 1 s mientras la app/servicio está activo)
Se envía a `255.255.255.255:5003` y también a la dirección de difusión de la subred
(`ip | ~mascara`). JSON:
```json
{"awc":1,"id":"a1b2c3d4e5f60718","name":"Celular de prueba","audio":5004,"ctrl":5006,"paired":"pc-id-o-vacio"}
```
- `id`: 16 hex, aleatorio, se genera una vez y se guarda.
- `name`: nombre visible (por defecto `Build.MODEL`).
- `paired`: id de la PC con la que está emparejado, o `""` si no lo está.
La PC toma la IP de origen del datagrama como dirección **candidata** del celular: el anuncio no está
autenticado, así que a un celular emparejado no se le manda audio hasta verificar esa dirección
(sección 2, "Verificar la dirección"). Para los emparejados valen los puertos fijos de la tabla
(5004 y 5006), no los campos `audio`/`ctrl` del anuncio.

## 2. Emparejamiento (PC -> celular, puerto de control; el celular contesta a la IP:puerto de origen)
El celular sin emparejar muestra un **código de 6 dígitos** (se genera al abrir por primera vez y se
regenera tras emparejar u olvidar). Tras cada ronda de 5 intentos fallidos: código nuevo y se ignoran
los pedidos de emparejar durante un bloqueo que se duplica en cada ronda (30 s, 60 s, 120 s... hasta
1 h). El contador y el bloqueo se guardan en el celular (sobreviven a reinicios) y solo vuelven a cero
al emparejar con éxito o al tocar "Olvidar PC" en el celular. La pantalla muestra la cantidad de
intentos fallidos y la IP de origen de los últimos. Como la PC reenvía el mismo datagrama si la
respuesta tarda, un pedido erróneo idéntico (`pc`, `n1` y `proof`) repetido dentro de 10 s se contesta
igual sin contar como otro intento.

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

### Verificar la dirección (alive)
**Cambio de protocolo:** antes de mandar audio a una IP de un celular emparejado, la PC la desafía por
el puerto de control. Las apps receptoras anteriores a este mensaje no contestan y **dejan de recibir
audio**: hay que actualizar la app (el emparejamiento se conserva). Una app nueva sigue recibiendo de
una PC anterior.

PC -> celular (`ip` = dirección IPv4 destino del pedido, en texto; `n` = 16 bytes aleatorios nuevos):
```json
{"t":"alive","pc":"<pc_id>","ip":"<ip destino>","n":"<32 hex>","mac":"<64 hex>"}
```
con `mac = H(K, "alive-req", pc_id, n, ip)` (`n` son los 16 bytes crudos, `ip` el texto en ASCII).

El celular contesta **solo si** está emparejado con ese `pc`, el `mac` del pedido es válido e `ip` es una
de sus direcciones IPv4 locales (interfaces activas, sin loopback ni punto a punto):
```json
{"t":"alive","mac":"<64 hex>"}
```
con `mac = H(K, "alive", n, ip)`. En cualquier otro caso no contesta. Como la IP va dentro de los dos MAC
y tiene que ser propia, quien anuncia el id de un celular con su IP no puede reenviar el desafío al
celular verdadero ni usar su respuesta.

Comportamiento de la PC (`pc/awc-core/src/verify.rs`):
- Manda audio solo a la dirección verificada. La verificación corre en segundo plano.
- La repite cada ~10 s; deja de mandar tras 3 fallos seguidos (reintentos cada 1 s; cada intento envía
  el pedido hasta 4 veces). Si además esa dirección dejó de anunciarse, comprueba enseguida y basta un
  fallo.
- Un anuncio con otra IP no reemplaza a la verificada. Otras direcciones solo se prueban cuando no hay
  verificada, o la verificada dejó de anunciarse, de decir que está emparejada o de contestar; una
  reemplaza a la verificada únicamente si pasa el desafío.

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

### Repetición
Con la firma ya verificada, el celular solo acepta un paquete si su `ts_us` es mayor que el máximo
aceptado con la misma clave menos 200 ms (margen para reordenamiento); dentro de ese margen no acepta
dos veces el mismo par (`ts_us`, `seq`). Los más viejos se cuentan en `bad`. El máximo se guarda cada
1 s y al detener el servicio; tras reiniciar la app se exige `ts_us` mayor que el guardado, sin margen.
Se reinicia al emparejar o al olvidar.

`ts_us` sale del reloj de pared de la PC. Mientras el programa sigue abierto nunca lo manda hacia atrás:
si el reloj retrocede, `ts_us` avanza a medio ritmo hasta que el reloj lo alcanza. Si además el programa
se reinicia con el reloj por detrás del máximo ya aceptado por el celular (más que el margen), el audio
se rechaza hasta superarlo o hasta **olvidar y volver a emparejar**, que es la salida elegida: el celular
lo avisa en pantalla. El celular no se recupera solo a propósito, porque para él un reloj atrasado no se
distingue de una grabación reproducida.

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
Verificación de dirección con esa `K`, `pc_id="pc-test"`, `n=202122232425262728292a2b2c2d2e2f`,
`ip="192.0.2.10"`:
```
alive mac (pedido)    = 1957c6ed5d263fff35bc2448445e4c06fc33c326ff2a8f29d4b56981aea11869
alive mac (respuesta) = 4bb54dc04e7d4368249ba0318ad2a0988035c1b77c8f4da7a08f9524369f3b3b
```
Paquete de audio de ejemplo con esa `K`: `seq=42`, `ts_us=1234567890123`,
encabezado = `a70100002a000000cb04fb711f010000`, PCM = `0100ffff0200feff` (2 cuadros: (1,-1),(2,-2)),
firma = `ce6cadebe0561871`.

## Limitaciones conocidas
- El código de 6 dígitos permite un ataque de fuerza bruta *offline* si alguien graba el intercambio de
  emparejamiento; la firma evita audio falso solo mientras nadie haya deducido así la clave, y el audio
  **no va cifrado**. Endurecer (SPAKE2/Noise, cifrado ChaCha20-Poly1305) queda para después.
- La verificación de dirección evita que un anuncio falso desvíe el audio, pero no protege de quien puede
  interceptar el tráfico (p. ej. ARP spoofing). Si otro equipo toma la IP del celular, puede recibir
  audio hasta que falle la verificación (segundos). Una inundación de anuncios con muchas IP falsas
  puede demorar o impedir que se verifique la verdadera (corta el servicio, no desvía audio).
- La protección contra repetición depende del reloj de la PC (sección 3, "Repetición"); si la app muere
  sin detener el servicio, lo recibido en el último segundo antes de morir podría repetirse una vez.
