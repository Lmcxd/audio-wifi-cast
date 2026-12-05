package app.audiowificast.receiver

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.view.View

/** Colores y medidas del lenguaje visual "true-black-flat" (igual que el panel de la PC). */
object Tk {
    const val BG = 0xFF0C0D0F.toInt()
    const val CARD = 0xFF15171A.toInt()
    const val NEST = 0xFF202328.toInt()
    const val TXT = 0xFFFFFFFF.toInt()
    const val T2 = 0xFFB4B4B4.toInt()
    const val T3 = 0xFF949494.toInt()
    const val LIME = 0xFFC6F24E.toInt()
    const val AMBER = 0xFFE5A93B.toInt()
    const val ERR = 0xFFE5484D.toInt()
    const val ERR_SOFT = 0xFFF28B8E.toInt()
    const val OFF = 0xFF2A2D33.toInt()
    const val STROKE = 0xFF3A3D44.toInt()
    const val INK = 0xFF0C0D0F.toInt()
}

/** Marca: tres barras verticales ascendentes en lima. */
class BrandMark(ctx: Context) : View(ctx) {
    private val p = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Tk.LIME }
    override fun onDraw(c: Canvas) {
        val d = resources.displayMetrics.density
        val bw = 4f * d
        val gap = 3f * d
        val hs = floatArrayOf(0.45f, 0.72f, 1f)
        for (i in 0..2) {
            val h = height * hs[i]
            val l = i * (bw + gap)
            c.drawRoundRect(RectF(l, height - h, l + bw, height.toFloat()), d, d, p)
        }
    }
    override fun onMeasure(w: Int, h: Int) {
        val d = resources.displayMetrics.density
        setMeasuredDimension((18f * d).toInt(), (20f * d).toInt())
    }
}

/** Medidor de nivel segmentado: 24 segmentos planos, lima; los 3 ultimos en ambar. */
class LevelMeter(ctx: Context) : View(ctx) {
    var level = 0f
        set(v) { val n = v.coerceIn(0f, 1f); if (n != field) { field = n; invalidate() } }
    private val on = Paint(Paint.ANTI_ALIAS_FLAG)
    private val off = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Tk.OFF }
    private val r = RectF()

    override fun onDraw(c: Canvas) {
        val d = resources.displayMetrics.density
        val n = 24
        val gap = (if (width > 600 * d) 4f else 2f) * d
        val sw = (width - gap * (n - 1)) / n
        val lit = Math.round(level * n)
        for (i in 0 until n) {
            val l = i * (sw + gap)
            r.set(l, 0f, l + sw, height.toFloat())
            val p = if (i < lit) on.apply { color = if (i >= n - 3) Tk.AMBER else Tk.LIME } else off
            c.drawRoundRect(r, 1.5f * d, 1.5f * d, p)
        }
    }
}

/** Chevron fino (sin icono de libreria): apunta abajo cerrado, arriba abierto. */
class Chevron(ctx: Context) : View(ctx) {
    var up = false
        set(v) { if (v != field) { field = v; invalidate() } }
    private val p = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Tk.T2; style = Paint.Style.STROKE; strokeCap = Paint.Cap.ROUND; strokeJoin = Paint.Join.ROUND
        strokeWidth = 1.75f * ctx.resources.displayMetrics.density
    }
    override fun onDraw(c: Canvas) {
        val w = width.toFloat(); val h = height.toFloat()
        val path = android.graphics.Path()
        val y1 = if (up) h * 0.65f else h * 0.35f
        val y2 = if (up) h * 0.35f else h * 0.65f
        path.moveTo(w * 0.15f, y1); path.lineTo(w * 0.5f, y2); path.lineTo(w * 0.85f, y1)
        c.drawPath(path, p)
    }
}
