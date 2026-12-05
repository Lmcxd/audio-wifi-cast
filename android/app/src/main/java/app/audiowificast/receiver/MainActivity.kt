package app.audiowificast.receiver

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import java.util.Locale
import kotlin.math.log10
import kotlin.math.sin

/**
 * Pantalla del receptor. Inicia el servicio al abrirse (el servicio sigue al salir de la pantalla).
 * Pregunta de la pantalla: "llega audio a este equipo y suena bien?".
 *
 * Extras de intent, solo en builds depurables (la version de entrega los ignora todos):
 * scripts de prueba: --ei prefill N.
 * Solo depuracion visual (no tocan el estado real): --ez demo true
 *   --es demostracion sinemparejar|bloqueo|emparejado|esperando|cortes   --ez detalles true
 *   --ei anchoDp 360 (dibuja la columna con el ancho de un telefono).
 */
class MainActivity : Activity() {

    /** Lo que la pantalla dibuja. Sale del estado real o, en modo demostracion, de datos de ejemplo. */
    private class Snap(
        val paired: Boolean, val pc: String, val device: String, val code: String, val lock: Int,
        val fails: Long, val failFrom: String,
        val running: Boolean, val receiving: Boolean, val frac: Float,
        val rx: Long, val bad: Long, val lost: Long, val cuts: Long,
        val s: LongArray, val bufFrames: Int, val pktFrames: Int, val gapMax: Long, val gapDev: Double,
        val error: String?, val noOutput: Boolean = false, val oldAudio: Boolean = false
    )

    private val AR = Locale("es", "AR")
    private val ui = Handler(Looper.getMainLooper())
    private val stats = LongArray(16)
    private var refreshing = false
    private val tick = Runnable { refresh() }
    private var demo: String? = null
    private var demoW = 0
    private var open = false
    private var wide = false
    private var level = 0f
    private var lastRx = -1L
    private var lastRxAt = 0L
    private var noOutSince = 0L
    private val t0 = SystemClock.elapsedRealtime()

    private lateinit var tvDevice: TextView
    private lateinit var tvConn: TextView
    private lateinit var dotConn: View
    private lateinit var unpairedBox: LinearLayout
    private lateinit var pairedBox: LinearLayout
    private lateinit var tvCode: TextView
    private lateinit var tvLock: TextView
    private lateinit var tvPc: TextView
    private lateinit var tvLive: TextView
    private lateinit var tvWarn: TextView
    private lateinit var dotLive: View
    private lateinit var meter: LevelMeter
    private lateinit var tvBufVal: TextView
    private lateinit var tvBufUnit: TextView
    private lateinit var sumVals: List<TextView>
    private lateinit var btnService: TextView
    private lateinit var btnForget: TextView
    private lateinit var detBody: View
    private lateinit var tvDetToggle: TextView
    private lateinit var chev: Chevron
    private lateinit var tvTarget: TextView
    private lateinit var tvErr: TextView
    private lateinit var kv: List<TextView>

    // ---------- ciclo de vida ----------

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        ReceiverState.init(this)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        window.statusBarColor = Tk.BG
        window.navigationBarColor = Tk.BG
        readExtras(intent)
        build()

        // Android 13+: permiso de notificaciones en tiempo de ejecucion (el servicio funciona aunque se niegue).
        if (Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        }
        applyControlExtras(intent)
        startService() // se inicia siempre al abrir
    }

    // La pantalla solo se refresca mientras es visible.
    override fun onStart() {
        super.onStart()
        refreshing = true
        refresh()
    }

    override fun onStop() {
        refreshing = false
        ui.removeCallbacks(tick)
        super.onStop()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        readExtras(intent)
        applyControlExtras(intent)
        build()
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        build()
    }

    override fun onDestroy() {
        ui.removeCallbacksAndMessages(null)
        super.onDestroy() // el servicio NO se detiene al salir de la pantalla
    }

    /** La actividad es exportada: sin este filtro cualquier app podria manejar el receptor con extras. */
    private val debuggable get() = applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0

    private fun readExtras(i: Intent?) {
        if (!debuggable) return
        demo = if (i?.getBooleanExtra("demo", false) == true) (i.getStringExtra("demostracion") ?: "emparejado") else null
        demoW = i?.getIntExtra("anchoDp", 0) ?: 0
        open = i?.getBooleanExtra("detalles", false) ?: false
    }

    private fun applyControlExtras(i: Intent?) {
        if (!debuggable) return
        // Control por adb: am start ... --ei prefill 720
        i?.let {
            if (it.hasExtra("prefill")) ReceiverState.setTarget(it.getIntExtra("prefill", ReceiverState.targetFrames))
        }
    }

    private fun startService() {
        ReceiverService.start(this)
    }

    // ---------- piezas de interfaz ----------

    private fun dp(v: Number) = (v.toFloat() * resources.displayMetrics.density + 0.5f).toInt()

    private fun face(w: Int): Typeface =
        if (Build.VERSION.SDK_INT >= 28) Typeface.create(Typeface.SANS_SERIF, w, false)
        else when {
            w >= 600 -> Typeface.create("sans-serif-medium", Typeface.BOLD)
            w >= 500 -> Typeface.create("sans-serif-medium", Typeface.NORMAL)
            else -> Typeface.SANS_SERIF
        }

    private fun tv(sp: Float, color: Int, weight: Int = 400) = TextView(this).apply {
        textSize = sp
        setTextColor(color)
        typeface = face(weight)
        fontFeatureSettings = "tnum"
        includeFontPadding = false
    }

    private fun shape(color: Int, radiusDp: Float, stroke: Int = 0) = GradientDrawable().apply {
        setColor(color)
        cornerRadius = if (radiusDp >= 999f) 1000f else dp(radiusDp).toFloat()
        if (stroke != 0) setStroke(dp(1), stroke)
    }

    private fun dot(color: Int, sizeDp: Int = 8) = View(this).apply {
        background = GradientDrawable().apply { shape = GradientDrawable.OVAL; setColor(color) }
        layoutParams = LinearLayout.LayoutParams(dp(sizeDp), dp(sizeDp))
    }

    private fun setDot(v: View, color: Int) = (v.background as GradientDrawable).setColor(color)

    private fun setT(t: TextView, s: String) { if (t.text.toString() != s) t.text = s }

    private fun card(): LinearLayout = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        background = shape(Tk.CARD, 20f)
        setPadding(dp(22), dp(22), dp(22), dp(22))
    }

    private fun lp(w: Int, h: Int, top: Int = 0, weight: Float = 0f) =
        LinearLayout.LayoutParams(w, h, weight).apply { topMargin = dp(top) }

    private enum class Kind { PRIMARY, SECONDARY, DANGER }

    /** Pildora de 44 dp: primaria blanca con texto negro, secundaria con trazo gris. */
    private fun pill(text: String, kind: Kind, onClick: () -> Unit) = TextView(this).apply {
        this.text = text
        textSize = 14f
        typeface = face(500)
        gravity = Gravity.CENTER
        minHeight = dp(44)
        minWidth = dp(44)
        setPadding(dp(22), 0, dp(22), 0)
        isClickable = true
        isFocusable = true
        includeFontPadding = false
        setTextColor(when (kind) { Kind.PRIMARY -> Tk.INK; Kind.SECONDARY -> Tk.TXT; Kind.DANGER -> Tk.ERR_SOFT })
        val bg = if (kind == Kind.PRIMARY) shape(Tk.TXT, 999f) else shape(0, 999f, Tk.STROKE)
        val rip = if (kind == Kind.PRIMARY) 0x33000000 else 0x33FFFFFF
        background = RippleDrawable(ColorStateList.valueOf(rip), bg, null)
        setOnClickListener { onClick() }
    }

    private fun kvRow(label: String): Pair<LinearLayout, TextView> {
        val v = tv(14f, Tk.TXT, 400).apply { gravity = Gravity.END }
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = dp(32)
            addView(tv(14f, Tk.T2).apply { text = label }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(v, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
        }
        return row to v
    }

    // ---------- construccion ----------

    private fun build() {
        val w = if (demoW > 0) demoW else resources.configuration.screenWidthDp
        wide = w >= 720
        serviceKindRunning = null

        val sv = ScrollView(this).apply {
            setBackgroundColor(Tk.BG)
            isFillViewport = true
            overScrollMode = View.OVER_SCROLL_NEVER
            clipToPadding = false
        }
        val col = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(22), dp(22), dp(22), dp(22))
        }
        sv.addView(col, FrameLayout.LayoutParams(if (demoW > 0) dp(demoW) else MATCH_PARENT, WRAP_CONTENT)
            .apply { gravity = Gravity.CENTER_HORIZONTAL })
        @Suppress("DEPRECATION")
        sv.setOnApplyWindowInsetsListener { v, ins ->
            v.setPadding(ins.systemWindowInsetLeft, ins.systemWindowInsetTop, ins.systemWindowInsetRight, ins.systemWindowInsetBottom)
            ins
        }

        // Cabecera: marca + nombre, a la derecha el equipo y su estado.
        tvDevice = tv(14f, Tk.TXT, 500).apply { gravity = Gravity.END; maxLines = 1; ellipsize = TextUtils.TruncateAt.END }
        tvConn = tv(13f, Tk.T2)
        dotConn = dot(Tk.T3)
        val connRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL or Gravity.END
            addView(dotConn)
            addView(tvConn, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = dp(8) })
        }
        val head = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            addView(BrandMark(this@MainActivity))
            addView(tv(20f, Tk.TXT, 600).apply { text = "AWC Receptor"; maxLines = 1 },
                LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = dp(10) })
            addView(LinearLayout(this@MainActivity).apply {
                orientation = LinearLayout.VERTICAL
                gravity = Gravity.END
                addView(tvDevice, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
                addView(connRow, lp(MATCH_PARENT, WRAP_CONTENT, top = 6))
            }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginStart = dp(14) })
        }
        col.addView(head, lp(MATCH_PARENT, WRAP_CONTENT))

        val main = buildMainCard()
        val strip = buildStrip()
        val actions = buildActions()
        val details = buildDetails()

        if (wide) {
            val right = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                addView(strip, lp(MATCH_PARENT, 0, weight = 1f))
                addView(actions, lp(MATCH_PARENT, WRAP_CONTENT, top = 14))
            }
            val body = object : LinearLayout(this) {
                // Las dos columnas terminan en el mismo borde inferior: se mide el alto natural mayor.
                override fun onMeasure(wSpec: Int, hSpec: Int) {
                    getChildAt(0).layoutParams.height = WRAP_CONTENT
                    getChildAt(1).layoutParams.height = WRAP_CONTENT
                    super.onMeasure(wSpec, MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED))
                    var h = 0
                    for (i in 0 until childCount) h = maxOf(h, getChildAt(i).measuredHeight)
                    getChildAt(0).layoutParams.height = h
                    getChildAt(1).layoutParams.height = h
                    super.onMeasure(wSpec, MeasureSpec.makeMeasureSpec(h, MeasureSpec.EXACTLY))
                }
            }.apply {
                orientation = LinearLayout.HORIZONTAL
                isBaselineAligned = false
                addView(main, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(right, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginStart = dp(14) })
            }
            col.addView(body, lp(MATCH_PARENT, WRAP_CONTENT, top = 14))
            col.addView(details, lp(MATCH_PARENT, WRAP_CONTENT, top = 14))
        } else {
            col.addView(main, lp(MATCH_PARENT, WRAP_CONTENT, top = 14))
            col.addView(strip, lp(MATCH_PARENT, WRAP_CONTENT, top = 14))
            col.addView(actions, lp(MATCH_PARENT, WRAP_CONTENT, top = 14))
            col.addView(details, lp(MATCH_PARENT, WRAP_CONTENT, top = 14))
        }
        setContentView(sv)
        sv.requestApplyInsets()
        applyOpen()
    }

    private fun buildMainCard(): View {
        val c = card()

        // Sin emparejar: el codigo es lo mas grande.
        tvCode = tv(if (wide) 88f else 64f, Tk.TXT, 600).apply { maxLines = 1; includeFontPadding = false }
        tvLock = tv(14f, Tk.AMBER)
        unpairedBox = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(tv(14f, Tk.T2).apply { text = "Código de emparejamiento" })
            addView(tvCode, lp(WRAP_CONTENT, WRAP_CONTENT, top = 14))
            addView(tv(16f, Tk.T2).apply { text = "Escribilo en el panel de la PC" }, lp(WRAP_CONTENT, WRAP_CONTENT, top = 14))
            addView(tvLock, lp(WRAP_CONTENT, WRAP_CONTENT, top = 8))
        }

        // Emparejado: estado vivo y medidor.
        tvPc = tv(20f, Tk.TXT, 600).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END }
        tvLive = tv(14f, Tk.T2)
        tvWarn = tv(13f, Tk.AMBER).apply {
            text = "Se rechaza audio con hora anterior a la ya recibida (audio repetido, o la PC atrasó su reloj). " +
                "Si cambiaste la hora de la PC, tocá «Olvidar PC» y volvé a emparejar."
            visibility = View.GONE
        }
        dotLive = dot(Tk.T3)
        meter = LevelMeter(this)
        tvBufVal = tv(24f, Tk.TXT, 600)
        tvBufUnit = tv(13f, Tk.T2).apply { text = "ms de colchón" }
        val liveRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            addView(dotLive)
            addView(tvLive, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = dp(8) })
        }
        val fig = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.BOTTOM
            addView(tvBufVal)
            addView(tvBufUnit, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = dp(8); bottomMargin = dp(3) })
        }
        pairedBox = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(tvPc)
            addView(liveRow, lp(WRAP_CONTENT, WRAP_CONTENT, top = 8))
            addView(tvWarn, lp(MATCH_PARENT, WRAP_CONTENT, top = 8))
            addView(tv(13f, Tk.T2).apply { text = "Nivel de audio" }, lp(WRAP_CONTENT, WRAP_CONTENT, top = 22))
            addView(meter, lp(MATCH_PARENT, dp(if (wide) 44 else 36), top = 10))
            addView(fig, lp(WRAP_CONTENT, WRAP_CONTENT, top = 18))
        }
        c.addView(unpairedBox, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        c.addView(pairedBox, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        return c
    }

    private fun buildStrip(): View {
        val labels = listOf("Paquetes válidos", "Perdidos", "Rechazados", "Cortes")
        val vals = labels.map { tv(24f, Tk.TXT, 600).apply { text = "0" } }
        sumVals = vals
        fun cell(i: Int) = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(22), dp(14), dp(14), dp(14))
            addView(tv(13f, Tk.T2).apply { text = labels[i]; maxLines = 1 })
            addView(vals[i], lp(WRAP_CONTENT, WRAP_CONTENT, top = 6))
        }
        fun vline() = View(this).apply { setBackgroundColor(Tk.OFF); layoutParams = LinearLayout.LayoutParams(1, MATCH_PARENT) }
        fun hline() = View(this).apply { setBackgroundColor(Tk.OFF); layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, 1) }
        fun row(a: Int, b: Int) = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            addView(cell(a), LinearLayout.LayoutParams(0, if (wide) MATCH_PARENT else WRAP_CONTENT, 1f))
            addView(vline())
            addView(cell(b), LinearLayout.LayoutParams(0, if (wide) MATCH_PARENT else WRAP_CONTENT, 1f))
        }
        return LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = shape(Tk.CARD, 20f)
            if (false) {
                addView(LinearLayout(this@MainActivity).apply {
                    orientation = LinearLayout.HORIZONTAL
                    for (i in 0..3) {
                        if (i > 0) addView(vline())
                        addView(cell(i), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                    }
                }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            } else {
                addView(row(0, 1), LinearLayout.LayoutParams(MATCH_PARENT, if (wide) 0 else WRAP_CONTENT, if (wide) 1f else 0f))
                addView(hline())
                addView(row(2, 3), LinearLayout.LayoutParams(MATCH_PARENT, if (wide) 0 else WRAP_CONTENT, if (wide) 1f else 0f))
            }
        }
    }

    private fun buildActions(): View {
        btnForget = pill("Olvidar PC", Kind.DANGER) {
            AlertDialog.Builder(this, android.R.style.Theme_DeviceDefault_Dialog_Alert)
                .setTitle("Olvidar PC")
                .setMessage(
                    if (ReceiverState.paired) "¿Olvidar la PC emparejada? Se genera un código nuevo y deberá emparejar de nuevo."
                    else "¿Reiniciar el bloqueo por intentos fallidos? Se genera un código nuevo."
                )
                .setPositiveButton("Olvidar") { _, _ -> if (demo == null) { ReceiverState.forget(); refresh() } }
                .setNegativeButton("Cancelar", null)
                .show()
        }.apply { background = RippleDrawable(ColorStateList.valueOf(0x33FFFFFF), null, null) }
        btnService = pill("Detener servicio", Kind.SECONDARY) {
            if (demo == null) {
                if (ReceiverState.serviceRunning) ReceiverService.stop(this) else startService()
                ui.postDelayed({ refresh() }, 300)
            }
        }
        return LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            addView(btnForget, LinearLayout.LayoutParams(WRAP_CONTENT, dp(44)).apply { marginEnd = dp(14) })
            addView(btnService, LinearLayout.LayoutParams(0, dp(44), 1f))
        }
    }

    private fun buildDetails(): View {
        val c = card().apply { setPadding(dp(22), dp(14), dp(22), dp(14)) }
        tvDetToggle = tv(14f, Tk.T2)
        chev = Chevron(this)
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            isClickable = true
            addView(tv(16f, Tk.TXT, 600).apply { text = "Detalles" }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(tvDetToggle)
            addView(chev, LinearLayout.LayoutParams(dp(14), dp(14)).apply { marginStart = dp(8) })
            setOnClickListener { open = !open; applyOpen() }
        }
        c.addView(header, LinearLayout.LayoutParams(MATCH_PARENT, dp(44)))

        // colchon -/+
        tvTarget = tv(14f, Tk.TXT, 500).apply { gravity = Gravity.CENTER }
        val minus = pill("−", Kind.SECONDARY) { if (demo == null) ReceiverState.setTarget(ReceiverState.targetFrames - ReceiverState.STEP) }
            .apply { setPadding(0, 0, 0, 0); contentDescription = "Colchón menos" }
        val plus = pill("+", Kind.SECONDARY) { if (demo == null) ReceiverState.setTarget(ReceiverState.targetFrames + ReceiverState.STEP) }
            .apply { setPadding(0, 0, 0, 0); contentDescription = "Colchón más" }
        val bufRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            addView(tv(14f, Tk.T2).apply { text = "Colchón" }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(minus, LinearLayout.LayoutParams(dp(56), dp(44)))
            addView(tvTarget, LinearLayout.LayoutParams(dp(84), WRAP_CONTENT))
            addView(plus, LinearLayout.LayoutParams(dp(56), dp(44)))
        }

        val labels = listOf("Descartados en cola", "Silencio por corte", "Búfer de salida", "Cola de audio", "Paquete", "Jitter",
            "Modo", "API", "Latencia de Oboe", "Puertos")
        val rows = labels.map { kvRow(it) }
        kv = rows.map { it.second }
        tvErr = tv(13f, Tk.ERR_SOFT)

        val nest = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = shape(Tk.NEST, 14f)
            setPadding(dp(22), dp(14), dp(22), dp(14))
            addView(bufRow, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            if (wide) {
                // Dos columnas de datos para que el panel abierto entre en la pantalla.
                fun colOf(list: List<Pair<LinearLayout, TextView>>) = LinearLayout(this@MainActivity).apply {
                    orientation = LinearLayout.VERTICAL
                    list.forEach { addView(it.first, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT)) }
                }
                addView(LinearLayout(this@MainActivity).apply {
                    orientation = LinearLayout.HORIZONTAL
                    addView(colOf(rows.take(5)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                    addView(View(this@MainActivity).apply { setBackgroundColor(Tk.OFF) }, LinearLayout.LayoutParams(1, MATCH_PARENT).apply { marginStart = dp(24); marginEnd = dp(24) })
                    addView(colOf(rows.drop(5)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                }, lp(MATCH_PARENT, WRAP_CONTENT, top = 8))
            } else rows.forEach { addView(it.first, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT)) }
        }
        val body = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(nest, lp(MATCH_PARENT, WRAP_CONTENT, top = 14))
            addView(tvErr, lp(WRAP_CONTENT, WRAP_CONTENT, top = 8))
        }
        detBody = body
        c.addView(body, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        return c
    }

    private fun applyOpen() {
        detBody.visibility = if (open) View.VISIBLE else View.GONE
        tvDetToggle.text = if (open) "Ocultar" else "Mostrar"
        chev.up = open
    }

    // ---------- datos ----------

    private fun snapshot(): Snap {
        val now = SystemClock.elapsedRealtime()
        demo?.let { return demoSnap(it, now) }
        val st = ReceiverState
        val running = st.serviceRunning
        if (running) NativeAudio.getStats(stats) else { stats.fill(0); stats[8] = -1 }
        if (lastRx < 0) lastRx = st.rx
        if (st.rx != lastRx) { lastRx = st.rx; lastRxAt = now }
        val receiving = running && st.paired && lastRxAt != 0L && now - lastRxAt < 1500
        // sin salida de audio por mas de medio segundo (una reapertura normal es mas corta)
        if (!running || NativeAudio.isOpen()) noOutSince = 0L else if (noOutSince == 0L) noOutSince = now
        val noOutput = noOutSince != 0L && now - noOutSince > 500
        val peak = stats[11] / 32768.0
        val frac = if (peak <= 0.0) 0f else ((20 * log10(peak) + 54) / 54).coerceIn(0.0, 1.0).toFloat()
        return Snap(
            st.paired, st.pcName.ifEmpty { "la PC" }, st.deviceName, st.code, st.lockedSecondsLeft,
            st.failCount, st.failSources,
            running, receiving, frac, st.rx, st.bad, st.lost, stats[10], stats.copyOf(), st.targetFrames,
            st.pktFrames, st.gapMaxUs, st.gapDevUs, st.error, noOutput, running && st.replayBlocked
        )
    }

    private fun demoSnap(kind: String, now: Long): Snap {
        val t = (now - t0).toDouble()
        val s = LongArray(12)
        s[0] = 0; s[1] = 2; s[2] = 612; s[3] = 192; s[4] = 96; s[5] = 12; s[6] = 0; s[7] = 2; s[8] = 118; s[9] = 0
        val name = ReceiverState.deviceName
        val bufFrames = 720
        return when (kind) {
            "sinemparejar" -> Snap(false, "", name, "482913", 0, 0, "", true, false, 0f, 0, 0, 0, 0, s, bufFrames, 480, 0, 0.0, null)
            "bloqueo" -> Snap(false, "", name, "905217", 24, 5, "192.0.2.10", true, false, 0f, 0, 6, 0, 0, s, bufFrames, 480, 0, 0.0, null)
            "esperando" -> {
                s[2] = 0; s[8] = 118
                Snap(true, "PC-ESTUDIO", name, "", 0, 0, "", true, false, 0f, 0, 0, 0, 0, s, bufFrames, 0, 0, 0.0, null)
            }
            "cortes" -> {
                s[0] = 960; s[10] = 3; s[1] = 11
                Snap(true, "PC-ESTUDIO", name, "", 0, 0, "", true, true, animLevel(t), 18432, 4, 37, 3, s, bufFrames, 480, 4200, 910.0, null)
            }
            else -> Snap(true, "PC-ESTUDIO", name, "", 0, 0, "", true, true, animLevel(t), 18432, 0, 3, 0, s, bufFrames, 480, 2310, 420.0, null)
        }
    }

    private fun animLevel(t: Double): Float {
        val v = 0.58 + 0.2 * sin(t / 310) + 0.12 * sin(t / 97) + 0.1 * sin(t / 41 + 1)
        val spike = if (sin(t / 1900) > 0.93) 0.3 else 0.0
        return (v + spike).coerceIn(0.05, 1.0).toFloat()
    }

    // ---------- refresco ----------

    private fun refresh() {
        if (!refreshing) return
        ui.removeCallbacks(tick) // una sola cadena aunque se llame desde un boton
        render(snapshot())
        ui.postDelayed(tick, 80)
    }

    private fun render(sn: Snap) {
        val ms = { frames: Number -> "%.1f".format(AR, frames.toDouble() * 1000.0 / ReceiverState.RATE) }
        val n = { v: Long -> "%,d".format(AR, v) }
        val s = sn.s

        setT(tvDevice, sn.device)
        val bad = sn.error != null || sn.noOutput
        setDot(dotConn, if (bad) Tk.ERR else if (sn.running) Tk.LIME else Tk.T3)
        setT(tvConn, if (bad) "Con error" else if (sn.running) "En línea" else "Servicio detenido")

        unpairedBox.visibility = if (sn.paired) View.GONE else View.VISIBLE
        pairedBox.visibility = if (sn.paired) View.VISIBLE else View.GONE
        if (!sn.paired) {
            setT(tvCode, if (sn.code.length == 6) sn.code.substring(0, 3) + " " + sn.code.substring(3) else sn.code)
            val notes = listOfNotNull(
                if (sn.lock > 0) "Demasiados intentos. Esperá ${waitText(sn.lock)}: el código ya cambió." else null,
                if (sn.fails > 0) "Intentos fallidos: ${n(sn.fails)}" +
                    (if (sn.failFrom.isNotEmpty()) ", desde ${sn.failFrom}" else "") + "." else null
            )
            setT(tvLock, if (notes.isEmpty()) " " else notes.joinToString("\n"))
            tvLock.visibility = if (notes.isNotEmpty()) View.VISIBLE else View.INVISIBLE
        } else {
            setT(tvPc, "Emparejado con ${sn.pc}")
            val sounding = sn.receiving && !sn.noOutput
            setDot(dotLive, if (sn.noOutput) Tk.ERR else if (sn.oldAudio) Tk.AMBER else if (sounding) Tk.LIME else Tk.T3)
            setT(tvLive, when {
                !sn.running -> "Servicio detenido"
                sn.noOutput -> "Sin salida de audio: reintentando"
                sn.oldAudio -> "Audio de la PC rechazado"
                sn.receiving -> "Recibiendo audio"
                else -> "Esperando audio de la PC"
            })
            tvLive.setTextColor(if (sn.noOutput) Tk.ERR_SOFT else if (sounding) Tk.TXT else Tk.T2)
            tvWarn.visibility = if (sn.oldAudio) View.VISIBLE else View.GONE
            level = if (sounding) maxOf(sn.frac, level - 0.07f) else maxOf(0f, level - 0.07f)
            meter.level = level
            // colchon en uso: puede ser mayor que el pedido (minimo segun el equipo + ajuste automatico)
            setT(tvBufVal, ms(if (s.size > 13 && s[13] > 0) s[13] else sn.bufFrames.toLong()))
        }

        setT(sumVals[0], n(sn.rx)); setT(sumVals[1], n(sn.lost)); setT(sumVals[2], n(sn.bad)); setT(sumVals[3], n(sn.cuts))
        sumVals[3].setTextColor(if (sn.cuts > 0) Tk.AMBER else Tk.TXT)

        // sin emparejar, "Olvidar PC" aparece si hubo intentos fallidos: es la forma de quitar el bloqueo
        btnForget.visibility = if (sn.paired || sn.fails > 0) View.VISIBLE else View.GONE
        setT(btnService, if (sn.running) "Detener servicio" else "Iniciar servicio")
        setServiceKind(sn.running)

        setT(tvTarget, "${ms(sn.bufFrames)} ms")
        val mode = when (s[5]) { 12L -> "Baja latencia"; 11L -> "Con ahorro de energía"; 10L -> "Normal"; else -> "n/d" }
        val api = when (s[7]) { 2L -> "AAudio"; 1L -> "OpenSL ES"; else -> "n/d" }
        val vals = listOf(
            n(s[1]), "${ms(s[0])} ms", "${s[3]} cuadros (${ms(s[3])} ms)", "${s[2]} cuadros (${ms(s[2])} ms)",
            "${sn.pktFrames} cuadros", "máx ${sn.gapMax} µs, desv ${"%.0f".format(AR, sn.gapDev)} µs",
            "$mode, ${if (s[6] == 0L) "exclusivo" else "compartido"}", api,
            if (s[8] >= 0) "%.1f ms".format(AR, s[8] / 10.0) else "n/d",
            "UDP ${ReceiverState.AUDIO_PORT} y ${ReceiverState.CTRL_PORT}"
        )
        vals.forEachIndexed { i, v -> setT(kv[i], v) }
        val err = sn.error ?: if (sn.noOutput) "no se pudo abrir la salida de audio; reintentando" else null
        setT(tvErr, err?.let { "Error: $it" } ?: "")
        tvErr.visibility = if (err != null) View.VISIBLE else View.GONE
    }

    private fun waitText(s: Int) = if (s < 60) "$s s" else "${s / 60} min ${s % 60} s"

    /** Iniciar servicio es la unica accion primaria (pildora blanca); Detener es secundaria. */
    private var serviceKindRunning: Boolean? = null
    private fun setServiceKind(running: Boolean) {
        if (serviceKindRunning == running) return
        serviceKindRunning = running
        val primary = !running
        btnService.setTextColor(if (primary) Tk.INK else Tk.TXT)
        val bg = if (primary) shape(Tk.TXT, 999f) else shape(0, 999f, Tk.STROKE)
        btnService.background = RippleDrawable(ColorStateList.valueOf(if (primary) 0x33000000 else 0x33FFFFFF), bg, null)
    }
}
