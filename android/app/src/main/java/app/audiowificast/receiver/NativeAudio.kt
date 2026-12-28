package app.audiowificast.receiver

/** JNI bridge to the Oboe/AAudio audio output (see cpp/native-lib.cpp). */
object NativeAudio {
    init {
        System.loadLibrary("awc")
    }

    /** false if the output did not open; it keeps retrying until [stop]. */
    external fun start(): Boolean
    external fun stop()
    /** An output is open and playing. */
    external fun isOpen(): Boolean
    /** Buffer (prefill) in frames. */
    external fun setTargetFrames(frames: Int)
    external fun write(pcm: ShortArray, frames: Int, seq: Int, tsUs: Long): Int
    /** If `out` has 12 slots, out[11] holds the peak (0..32768) since the previous read. */
    external fun getStats(out: LongArray)
}
