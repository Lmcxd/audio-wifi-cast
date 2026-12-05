package app.audiowificast.receiver

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.os.Process
import android.util.Log
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.net.NetworkInterface
import java.net.SocketTimeoutException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.abs

/**
 * Receptor real (protocolo v1): servicio en primer plano que
 *  - emite anuncios cada 1 s (puerto 5003, difusion),
 *  - atiende el control UDP 5006 (pair / unpair / info),
 *  - recibe audio UDP 5004, verifica la firma y lo empuja a NativeAudio.
 */
class ReceiverService : Service() {

    companion object {
        const val TAG = "AWC"            // etiqueta general
        const val TAG_BEACON = "AWCBEACON" // anuncios (para verificar con adb logcat)
        const val ACTION_STOP = "app.audiowificast.receiver.STOP"
        const val CHANNEL_ID = "awc_receiver"
        const val NOTIF_ID = 1

        fun start(ctx: Context) {
            val i = Intent(ctx, ReceiverService::class.java)
            if (Build.VERSION.SDK_INT >= 26) ctx.startForegroundService(i) else ctx.startService(i)
        }

        fun stop(ctx: Context) {
            ctx.stopService(Intent(ctx, ReceiverService::class.java))
        }
    }

    @Volatile private var running = false
    private val threads = mutableListOf<Thread>()
    private var wifiLock: WifiManager.WifiLock? = null
    private var wakeLock: PowerManager.WakeLock? = null
    @Volatile private var audioSock: DatagramSocket? = null
    @Volatile private var ctrlSock: DatagramSocket? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopSelf()
            return START_NOT_STICKY
        }
        ReceiverState.init(this)
        showForeground()
        if (!running) startAll()
        return START_STICKY
    }

    // ---------------------------------------------------------------- notificacion

    private fun buildNotification(): Notification {
        val nm = getSystemService(NotificationManager::class.java)
        if (Build.VERSION.SDK_INT >= 26) {
            nm.createNotificationChannel(
                NotificationChannel(CHANNEL_ID, "Receptor de audio", NotificationManager.IMPORTANCE_LOW)
            )
        }
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val stop = PendingIntent.getService(
            this, 1, Intent(this, ReceiverService::class.java).setAction(ACTION_STOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val b = if (Build.VERSION.SDK_INT >= 26) Notification.Builder(this, CHANNEL_ID)
        else @Suppress("DEPRECATION") Notification.Builder(this)
        return b.setContentTitle("AWC receptor activo")
            .setContentText("Esperando audio de la PC (UDP $AUDIO_PORT_TXT)")
            .setSmallIcon(R.drawable.ic_stat_awc)
            .setOngoing(true)
            .setContentIntent(open)
            .addAction(Notification.Action.Builder(null, "Detener", stop).build())
            .build()
    }

    private val AUDIO_PORT_TXT get() = ReceiverState.AUDIO_PORT

    private fun showForeground() {
        val n = buildNotification()
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(NOTIF_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
        } else {
            startForeground(NOTIF_ID, n)
        }
    }

    // ---------------------------------------------------------------- arranque / parada

    private fun startAll() {
        val st = ReceiverState
        st.error = null
        st.rx = 0; st.bad = 0; st.lost = 0; st.gapMaxUs = 0; st.gapDevUs = 0.0

        val pm = getSystemService(Context.POWER_SERVICE) as PowerManager
        wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "awc:receiver").apply {
            setReferenceCounted(false); acquire()
        }
        val wm = applicationContext.getSystemService(WIFI_SERVICE) as WifiManager
        val mode = if (Build.VERSION.SDK_INT >= 29) WifiManager.WIFI_MODE_FULL_LOW_LATENCY
        else @Suppress("DEPRECATION") WifiManager.WIFI_MODE_FULL_HIGH_PERF
        wifiLock = wm.createWifiLock(mode, "awc:receiver").apply { setReferenceCounted(false); acquire() }

        NativeAudio.setTargetFrames(st.targetFrames)
        // si falla, la parte nativa sigue reintentando; la pantalla lo muestra con isOpen()
        if (!NativeAudio.start()) Log.e(TAG, "no se pudo abrir la salida de audio; se reintenta")
        running = true
        st.serviceRunning = true
        spawn("awc-beacon") { beaconLoop() }
        spawn("awc-ctrl") { controlLoop() }
        spawn("awc-audio") { audioLoop() }
        Log.i(TAG, "servicio iniciado id=${st.deviceId} nombre=${st.deviceName} emparejado=${st.paired}")
    }

    private fun spawn(name: String, body: () -> Unit) {
        threads += Thread({
            try { body() } catch (e: Exception) {
                Log.e(TAG, "$name: $e")
                ReceiverState.error = "$name: $e"
            }
        }, name).also { it.start() }
    }

    override fun onDestroy() {
        running = false
        ReceiverState.serviceRunning = false
        audioSock?.close()
        ctrlSock?.close()
        threads.forEach { it.join(1500) }
        threads.clear()
        ReceiverState.saveReplay()
        NativeAudio.stop()
        wifiLock?.let { if (it.isHeld) it.release() }
        wifiLock = null
        wakeLock?.let { if (it.isHeld) it.release() }
        wakeLock = null
        Log.i(TAG, "servicio detenido")
        super.onDestroy()
    }

    // ---------------------------------------------------------------- anuncio (seccion 1)

    /** Direcciones de difusion: 255.255.255.255 y la de cada subred IPv4 activa (ip | ~mascara). */
    private fun broadcastTargets(): List<InetAddress> {
        val out = linkedSetOf<InetAddress>(InetAddress.getByName("255.255.255.255"))
        try {
            for (ni in NetworkInterface.getNetworkInterfaces()) {
                if (!ni.isUp || ni.isLoopback) continue
                for (ia in ni.interfaceAddresses) {
                    ia.broadcast?.let { out += it }
                }
            }
        } catch (e: Exception) {
            Log.w(TAG_BEACON, "no se pudo listar interfaces: $e")
        }
        return out.toList()
    }

    private fun beaconLoop() {
        val sock = DatagramSocket().apply { broadcast = true }
        var n = 0
        try {
            while (running) {
                val data = ReceiverState.beaconJson().toString().toByteArray(Charsets.UTF_8)
                val targets = broadcastTargets()
                var sent = 0
                for (t in targets) {
                    try {
                        sock.send(DatagramPacket(data, data.size, t, ReceiverState.BEACON_PORT))
                        sent++
                    } catch (e: Exception) {
                        if (n % 10 == 0) Log.w(TAG_BEACON, "fallo envio a ${t.hostAddress}: $e")
                    }
                }
                if (n % 5 == 0) {
                    Log.i(TAG_BEACON, "anuncio #$n a ${targets.joinToString { it.hostAddress ?: "?" }} " +
                        "(enviados $sent): ${String(data, Charsets.UTF_8)}")
                }
                n++
                ReceiverState.saveReplay()
                Thread.sleep(1000)
            }
        } catch (e: InterruptedException) {
            // salida normal
        } finally {
            sock.close()
        }
    }

    // ---------------------------------------------------------------- control (seccion 2)

    private fun controlLoop() {
        val sock = DatagramSocket(null).apply {
            reuseAddress = true
            bind(java.net.InetSocketAddress(ReceiverState.CTRL_PORT))
            soTimeout = 500
        }
        ctrlSock = sock
        val buf = ByteArray(2048)
        val pkt = DatagramPacket(buf, buf.size)
        try {
            while (running) {
                try {
                    pkt.length = buf.size
                    sock.receive(pkt)
                } catch (e: SocketTimeoutException) {
                    continue
                }
                val text = String(buf, 0, pkt.length, Charsets.UTF_8)
                val reply = ReceiverState.handleControl(text, pkt.address.hostAddress ?: "") ?: continue
                val data = reply.toByteArray(Charsets.UTF_8)
                try {
                    sock.send(DatagramPacket(data, data.size, pkt.address, pkt.port))
                } catch (e: Exception) {
                    Log.w(TAG, "no se pudo contestar a ${pkt.address}: $e")
                }
            }
        } catch (e: Exception) {
            if (running) { ReceiverState.error = "control: $e"; Log.e(TAG, "control: $e") }
        } finally {
            sock.close()
        }
    }

    // ---------------------------------------------------------------- audio (seccion 3)

    private fun audioLoop() {
        Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
        val st = ReceiverState
        val sock = DatagramSocket(null).apply {
            reuseAddress = true
            bind(java.net.InetSocketAddress(ReceiverState.AUDIO_PORT))
            soTimeout = 500
            receiveBufferSize = 256 * 1024
        }
        audioSock = sock
        val buf = ByteArray(4096)
        val pkt = DatagramPacket(buf, buf.size)
        val shorts = ShortArray(buf.size / 2)
        var expected = -1L
        var lastArrival = 0L
        var gen = st.pairGeneration
        try {
            while (running) {
                try {
                    pkt.length = buf.size
                    sock.receive(pkt)
                } catch (e: SocketTimeoutException) {
                    continue
                }
                val now = System.nanoTime()
                val len = pkt.length
                val key = st.key
                if (key == null) { st.bad++; continue }          // sin emparejar: no se reproduce nada
                if (len >= buf.size) { st.bad++; continue }      // truncado
                if (Crypto.verifyPacket(key, buf, len) != Crypto.PacketCheck.OK) { st.bad++; continue }
                val pcmBytes = len - Crypto.HEADER_LEN - Crypto.SIG_LEN
                if (pcmBytes <= 0 || pcmBytes % 4 != 0) { st.bad++; continue }

                // Si cambio el emparejamiento o hubo un silencio largo, se reinicia la secuencia.
                if (gen != st.pairGeneration) { gen = st.pairGeneration; expected = -1 }
                if (lastArrival != 0L && now - lastArrival > 1_000_000_000L) expected = -1

                val seq = Crypto.seqOf(buf)
                val tsUs = Crypto.tsOf(buf)
                when (st.checkReplay(key, tsUs, seq)) {
                    ReplayGuard.Verdict.OLD -> { st.bad++; continue }    // audio repetido o reloj atrasado
                    ReplayGuard.Verdict.DUPLICATE -> continue
                    ReplayGuard.Verdict.OK -> {}
                }
                if (expected >= 0) {
                    val diff = (seq - expected) and 0xffffffffL
                    if (diff >= 0x80000000L) {
                        // retroceso chico = repetido / fuera de orden: se ignora; retroceso grande = la PC
                        // reinicio su secuencia (p. ej. desde 0): se resincroniza sin perder audio
                        val back = (expected - seq) and 0xffffffffL
                        if (back <= 1000L) continue
                    } else if (diff in 1..50_000) st.lost += diff // diferencias enormes: la PC reinicio, no se cuentan
                }
                expected = (seq + 1) and 0xffffffffL
                st.rx++

                val frames = pcmBytes / 4
                st.pktFrames = frames
                if (lastArrival != 0L) {
                    val gapUs = (now - lastArrival) / 1000
                    val nominalUs = frames * 1_000_000L / ReceiverState.RATE
                    if (gapUs > st.gapMaxUs) st.gapMaxUs = gapUs
                    st.gapDevUs += (abs(gapUs - nominalUs) - st.gapDevUs) * 0.02
                }
                lastArrival = now

                ByteBuffer.wrap(buf, Crypto.HEADER_LEN, pcmBytes).order(ByteOrder.LITTLE_ENDIAN)
                    .asShortBuffer().get(shorts, 0, frames * 2)
                NativeAudio.write(shorts, frames, seq.toInt(), tsUs)
            }
        } catch (e: Exception) {
            if (running) { st.error = "audio: $e"; Log.e(TAG, "audio: $e") }
        } finally {
            sock.close()
        }
    }
}
