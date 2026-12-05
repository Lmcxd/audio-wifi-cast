package app.audiowificast.receiver

/** Puente JNI hacia la salida de audio Oboe/AAudio (ver cpp/native-lib.cpp). */
object NativeAudio {
    init {
        System.loadLibrary("awc")
    }

    /** false si la salida no abrio; igual se reintenta hasta [stop]. */
    external fun start(): Boolean
    external fun stop()
    /** Hay una salida abierta y sonando. */
    external fun isOpen(): Boolean
    /** Colchon (prefill) en cuadros. */
    external fun setTargetFrames(frames: Int)
    external fun write(pcm: ShortArray, frames: Int, seq: Int, tsUs: Long): Int
    /** Si `out` tiene 12 posiciones, out[11] trae el pico (0..32768) desde la lectura anterior. */
    external fun getStats(out: LongArray)
}
