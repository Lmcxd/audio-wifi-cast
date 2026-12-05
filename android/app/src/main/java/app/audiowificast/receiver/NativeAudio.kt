package app.audiowificast.receiver

/** Puente JNI hacia la salida de audio Oboe/AAudio (ver cpp/native-lib.cpp). */
object NativeAudio {
    init {
        System.loadLibrary("awc")
    }

    external fun start(): Boolean
    external fun stop()
    /** Colchon (prefill) en cuadros. */
    external fun setTargetFrames(frames: Int)
    external fun write(pcm: ShortArray, frames: Int, seq: Int, tsUs: Long): Int
    /** Si `out` tiene 12 posiciones, out[11] trae el pico (0..32768) desde la lectura anterior. */
    external fun getStats(out: LongArray)
    external fun startRec(): Boolean
    external fun stopRec(dir: String): Int
}
