# Audio WiFi Cast: guía de instalación y uso

Manda el audio de una app de la PC a uno o más celulares o tablets Android por WiFi, para que quien está frente a la cámara lo escuche con auriculares sin que lo recoja el micrófono.

## Qué necesitás
Todavía **no hay descargas publicadas** (Releases): los dos archivos se generan compilando el código, como explica el [README](../README.md#compilar).
1. `AudioWiFiCast-Setup-<version>.exe`: instalador para la PC (Windows 11, 64 bits).
2. El APK del receptor: app para cada celular o tablet Android.

## 1. Instalar en la PC (2 minutos)
1. Doble clic en `AudioWiFiCast-Setup-<version>.exe`.
2. Si Windows muestra «Windows protegió su PC»: **Más información** → **Ejecutar de todos modos**. (Pasa porque el instalador no está firmado digitalmente.)
3. Aceptá el permiso de administrador. Siguiente → Instalar → Terminar.
4. Se crean un acceso directo en el escritorio y otro en el menú Inicio. El instalador también crea la regla del Firewall para que los celulares se vean (solo para este programa: puerto UDP 5003, desde tu red local, en redes privadas o de dominio).

## 2. Instalar en cada celular o tablet
1. Pasá el APK al equipo (cable USB, Drive o WhatsApp a vos mismo).
2. Abrilo desde el equipo. Android pide permitir instalar apps de esa fuente: aceptá.
   - En Xiaomi/Redmi también hay que activar **Instalar mediante USB** si instalás desde la PC con cable.
3. Abrí **AWC Receptor**. Aceptá el permiso de notificaciones (mantiene la app viva con la pantalla apagada).
4. En pantalla aparece un **código de 6 dígitos**. Dejá la app abierta.

## 3. Emparejar (una sola vez por equipo)
1. En la PC, abrí **Audio WiFi Cast**. El celular aparece solo como «Sin emparejar».
2. Escribí el código de 6 dígitos de su pantalla y tocá **Emparejar**.
3. Listo: pasa a «En línea · emparejado». No hay que repetirlo, aunque reinicies todo.

## 4. Usar
1. Poné a sonar la app (YouTube Music, el navegador, lo que sea). Aparece a la izquierda en «Apps con audio».
2. **Arrastrá** la app a la columna del celular que la tiene que oír.
3. Con la barra de la tarjeta subís o bajás el volumen. Con la **×** la sacás.
4. Una app puede ir a varios celulares y un celular puede oír varias apps.

## Para que suene bien (importante)
- **Auriculares con cable en el celular.** Con cable la demora es de unos 50 ms. Por el parlante del celular o por Bluetooth es mucho mayor (Bluetooth suma 150 a 250 ms).
- **WiFi de 5 GHz** y el celular cerca del router. 2,4 GHz tiene más interferencia y puede cortarse.
- **Desactivar Dolby y efectos de sonido** del celular si los tiene: en algunos equipos obligan a una ruta de audio más lenta.
- **Ahorro de batería:** dejá la app sin restricciones de batería, o Android puede dormirla.
- La PC y los celulares tienen que estar **en la misma red WiFi**. Una red de «invitados» o con «aislamiento de clientes» no sirve.

## Si algo falla
| Síntoma | Qué probar |
|---|---|
| El celular no aparece en la PC | 1) misma red WiFi; 2) la app abierta en el celular; 3) cerrá y volvé a abrir el programa de la PC; 4) en el Firewall de Windows, que **Audio WiFi Cast** tenga permitidas las redes privadas; 5) que la red de la PC sea «Privada» (Configuración → Red). |
| El celular figura «No verificado» y no recibe audio | Actualizá la app del celular con la compilada del mismo código que el programa de la PC (las anteriores no contestan la verificación; no hace falta emparejar de nuevo) y dejá el servicio iniciado. Si ya está actualizada, revisá que no haya aislamiento entre equipos en la red. |
| «Código incorrecto» | Mirá el código actual en el celular (cambia tras 5 intentos fallidos y bloquea el emparejamiento 30 s; el bloqueo se duplica en cada nueva ronda). |
| Se corta el audio | Acercá el celular al router; usá 5 GHz; en el celular subí el **Buffer** en «Detalles». |
| El celular quedó emparejado con otra PC | En el celular tocá **Olvidar PC** y empareá de nuevo. |
| No suena la app que arrastré | La app tiene que estar reproduciendo en la PC. Si se cierra, la ruta espera y vuelve sola. |

## Datos y desinstalar
- Los celulares emparejados y las rutas se guardan en `%APPDATA%\audio-wifi-cast`. Al desinstalar no se borran, para no tener que emparejar otra vez.
- Desinstalar: Configuración → Aplicaciones → **Audio WiFi Cast** → Desinstalar (también borra la regla del Firewall).

## Seguridad (qué protege y qué no)
- El celular emparejado descarta el audio que no venga firmado con la clave acordada al emparejar. Eso frena a quien no tiene la clave, pero la protección es limitada (ver abajo).
- La clave depende de un código de solo 6 dígitos: quien **capture o suplante el emparejamiento** puede deducirla probando todos los códigos y **falsificar audio**. Emparejá **solo en redes de confianza**; si lo hiciste en una red dudosa, tocá **Olvidar PC** en el celular y emparejá de nuevo en una segura.
- El audio **no va cifrado**: cualquiera con acceso a tu WiFi podría escucharlo si captura el tráfico. Usá una red de confianza.

## Red: lo que más pesa en la calidad
- Celular en WiFi de **5 GHz**. En 2,4 GHz es habitual que haya cortes.
- Si se puede, la **PC por cable** al mismo router (evita cruzar el aire dos veces).
- Pantalla del celular encendida durante la transmisión (mantiene el modo WiFi de baja demora).
