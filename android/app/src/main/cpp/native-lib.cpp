// Low-latency audio output with Oboe (AAudio).
// Kotlin receives the UDP packets and pushes them into an SPSC ring buffer; the Oboe
// callback consumes them. Buffer (jitter buffer): the output waits until it has `gPrefill`
// frames before playing and waits for them again after each dropout. If the ring goes beyond
// prefill + kHeadroom the packet is dropped (better to lose audio than to accumulate delay).
#include <jni.h>
#include <oboe/Oboe.h>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstring>
#include <ctime>
#include <memory>
#include <mutex>
#include <thread>

namespace {

constexpr int kChannels = 2;
constexpr uint32_t kCapFrames = 1u << 14; // 16384 frames (power of 2)
constexpr uint32_t kMask = kCapFrames - 1;
constexpr int32_t kHeadroom = 960;

int16_t gRing[kCapFrames * kChannels];
std::atomic<uint64_t> gWrite{0};
std::atomic<uint64_t> gRead{0};
std::atomic<int64_t> gUnderrunFrames{0};
std::atomic<int64_t> gUnderrunEvents{0};
std::atomic<int64_t> gDroppedPackets{0};
std::atomic<int32_t> gPrefill{720};
// Real buffer = max(requested, one output burst + 10 ms) + gAdapt (rises after each dropout and
// falls slowly). A buffer smaller than the device's output burst (e.g. 20 ms on the speaker of
// some devices) is never reached: constant dropouts and dropped packets.
std::atomic<int32_t> gBurst{256};
std::atomic<int32_t> gAdapt{0};
std::atomic<int64_t> gConsumed{0}; // frames delivered to the speaker (to measure clock drift)
constexpr int32_t kAdaptStep = 240;   // +5 ms after each dropout
constexpr int32_t kAdaptMax = 2880;   // up to +60 ms
constexpr int32_t kFadeFrames = 96;   // 2 ms ramp to avoid audible clicks at dropouts and starts
inline int32_t effPrefill() {
    int32_t floorF = gBurst.load(std::memory_order_relaxed) + 480;
    int32_t base = gPrefill.load(std::memory_order_relaxed);
    int32_t v = (base > floorF ? base : floorF) + gAdapt.load(std::memory_order_relaxed);
    return v > 7000 ? 7000 : v;
}
inline int32_t capFrames() {
    int32_t b = gBurst.load(std::memory_order_relaxed);
    int32_t headroom = (2 * b > kHeadroom) ? 2 * b : kHeadroom;
    return effPrefill() + headroom;
}
std::atomic<int32_t> gPeak{0}; // peak (0..32768) of what has played since the last meter read
bool gPrimed = false; // only touched by the audio callback
bool gFadeIn = true;   // the next block with data starts with a fade-in ramp
int64_t gAdaptChangedNs = 0;

std::shared_ptr<oboe::AudioStream> gStream;
std::mutex gMtx;                    // protects gStream (open / close / reopen / read stats)
std::mutex gLifeMtx;                // serializes complete start / stop calls
// Supervisor: a single thread per session (between start and stop) that reopens the output.
std::thread gSupervisor;
std::mutex gSupMtx;                 // protects gNeedReopen and the supervisor's waits
std::condition_variable gSupCv;
bool gNeedReopen = false;
constexpr int kRetryMinMs = 200;
constexpr int kRetryMaxMs = 5000;
constexpr int64_t kStableNs = 5000000000LL; // an output that lasted this long is reopened without delay
std::atomic<bool> gWanted{false};   // the service wants audio (between start and stop)
std::atomic<bool> gOpen{false};     // a stream is open and playing
std::atomic<int32_t> gReopens{0};   // times it was reopened due to an output change (headphones, etc.)
bool openLocked();                  // opens and starts the stream; requires holding gMtx

inline int64_t nowNs() {
    timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return static_cast<int64_t>(ts.tv_sec) * 1000000000LL + ts.tv_nsec;
}

class Callback : public oboe::AudioStreamDataCallback, public oboe::AudioStreamErrorCallback {
public:
    // When headphones are plugged/unplugged (or another output change) Android disconnects the stream:
    // a new one must be opened on the new output, or the audio stays silent.
    void onErrorAfterClose(oboe::AudioStream *, oboe::Result) override {
        if (!gWanted.load()) return;
        gOpen.store(false);
        {
            std::lock_guard<std::mutex> lk(gSupMtx);
            gNeedReopen = true;
        }
        gSupCv.notify_all();
    }

    oboe::DataCallbackResult onAudioReady(oboe::AudioStream *, void *audioData,
                                          int32_t numFrames) override {
        auto *out = static_cast<int16_t *>(audioData);
        uint64_t r = gRead.load(std::memory_order_relaxed);
        uint64_t w = gWrite.load(std::memory_order_acquire);
        uint64_t avail = w - r;
        uint16_t fl = 0;

        const int64_t nowT = nowNs();
        // the extra buffer shrinks gradually after 20 s without dropouts
        if (gAdapt.load(std::memory_order_relaxed) > 0 && nowT - gAdaptChangedNs > 20000000000LL) {
            int32_t a = gAdapt.load(std::memory_order_relaxed) - kAdaptStep / 2;
            gAdapt.store(a < 0 ? 0 : a, std::memory_order_relaxed);
            gAdaptChangedNs = nowT;
        }
        if (!gPrimed && avail >= static_cast<uint64_t>(effPrefill())) {
            gPrimed = true;
            gFadeIn = true;
        }
        if (!gPrimed) {
            std::memset(out, 0, sizeof(int16_t) * kChannels * numFrames);
            fl |= 4;
        } else {
            int32_t n = static_cast<int32_t>(avail < static_cast<uint64_t>(numFrames) ? avail : numFrames);
            for (int32_t i = 0; i < n; i++) {
                uint32_t idx = static_cast<uint32_t>((r + i) & kMask) * kChannels;
                out[i * kChannels] = gRing[idx];
                out[i * kChannels + 1] = gRing[idx + 1];
            }
            if (gFadeIn && n > 0) { // fade-in ramp after a dropout or at start
                int32_t m = n < kFadeFrames ? n : kFadeFrames;
                for (int32_t i = 0; i < m; i++) {
                    out[i * kChannels] = static_cast<int16_t>(out[i * kChannels] * (i + 1) / m);
                    out[i * kChannels + 1] = static_cast<int16_t>(out[i * kChannels + 1] * (i + 1) / m);
                }
                gFadeIn = false;
            }
            if (n < numFrames) {
                if (n > 0) { // fade-out ramp before the silence
                    int32_t m = n < kFadeFrames ? n : kFadeFrames;
                    for (int32_t j = 0; j < m; j++) {
                        int32_t i = n - 1 - j;
                        out[i * kChannels] = static_cast<int16_t>(out[i * kChannels] * (j + 1) / m);
                        out[i * kChannels + 1] = static_cast<int16_t>(out[i * kChannels + 1] * (j + 1) / m);
                    }
                }
                {
                    int32_t a = gAdapt.load(std::memory_order_relaxed) + kAdaptStep;
                    gAdapt.store(a > kAdaptMax ? kAdaptMax : a, std::memory_order_relaxed);
                    gAdaptChangedNs = nowT;
                }
                std::memset(out + n * kChannels, 0, sizeof(int16_t) * kChannels * (numFrames - n));
                gUnderrunFrames.fetch_add(numFrames - n, std::memory_order_relaxed);
                gUnderrunEvents.fetch_add(1, std::memory_order_relaxed);
                gPrimed = false; // dropout: refill the buffer
                fl |= 2;
            }
            gRead.store(r + n, std::memory_order_release);
            gConsumed.fetch_add(n, std::memory_order_relaxed);
            fl |= 1;
        }

        // Peak of the real output for the screen's meter (read-only access to `out`).
        {
            int32_t pk = 0;
            for (int32_t i = 0; i < numFrames * kChannels; i++) {
                int32_t v = out[i] < 0 ? -static_cast<int32_t>(out[i]) : out[i];
                if (v > pk) pk = v;
            }
            if (pk > gPeak.load(std::memory_order_relaxed)) gPeak.store(pk, std::memory_order_relaxed);
        }

        return oboe::DataCallbackResult::Continue;
    }
};

std::shared_ptr<Callback> gCallback;

bool openLocked() {
    gPrimed = false;
    gFadeIn = true;
    oboe::AudioStreamBuilder b;
    b.setDirection(oboe::Direction::Output)
        ->setPerformanceMode(oboe::PerformanceMode::LowLatency)
        ->setSharingMode(oboe::SharingMode::Exclusive)
        ->setFormat(oboe::AudioFormat::I16)
        ->setChannelCount(kChannels)
        ->setSampleRate(48000)
        ->setSampleRateConversionQuality(oboe::SampleRateConversionQuality::Medium)
        ->setUsage(oboe::Usage::Media)
        ->setDataCallback(std::static_pointer_cast<oboe::AudioStreamDataCallback>(gCallback))
        ->setErrorCallback(std::static_pointer_cast<oboe::AudioStreamErrorCallback>(gCallback));
    oboe::Result res = b.openStream(gStream);
    if (res != oboe::Result::OK) {
        gStream.reset();
        gOpen.store(false);
        return false;
    }
    gBurst.store(gStream->getFramesPerBurst());
    {
        // Fast path (headphones): one buffer burst = minimum delay. Slow path (speaker on some
        // devices): callbacks arrive every ~15 ms with spikes of 29 ms and a single-burst buffer
        // runs dry inside the system (dropouts the app cannot see). There 3 bursts are used.
        int32_t burst = gStream->getFramesPerBurst();
        bool fast = gStream->getPerformanceMode() == oboe::PerformanceMode::LowLatency && burst <= 480;
        gStream->setBufferSizeInFrames(fast ? burst : burst * 3);
    }
    res = gStream->requestStart();
    if (res != oboe::Result::OK) { // open but not started would be silent: discard it
        gStream->close();
        gStream.reset();
        gOpen.store(false);
        return false;
    }
    gOpen.store(true);
    return true;
}

void closeLocked() { // requires holding gMtx
    gOpen.store(false);
    if (gStream) {
        gStream->stop();
        gStream->close();
        gStream.reset();
    }
}

// Waits for reopen requests (output disconnected or failed to open) and retries with an
// increasing delay while gWanted is true. stop() wakes it up and joins it.
void supervisorLoop(bool openedOk) {
    int delayMs = openedOk ? 0 : kRetryMinMs;
    int64_t openedNs = openedOk ? nowNs() : 0;
    std::unique_lock<std::mutex> sup(gSupMtx);
    for (;;) {
        gSupCv.wait(sup, [] { return gNeedReopen || !gWanted.load(); });
        if (!gWanted.load()) return;
        if (openedNs != 0 && nowNs() - openedNs > kStableNs) delayMs = 0;
        if (delayMs > 0 &&
            gSupCv.wait_for(sup, std::chrono::milliseconds(delayMs), [] { return !gWanted.load(); }))
            return;
        delayMs = delayMs == 0 ? kRetryMinMs : (delayMs * 2 > kRetryMaxMs ? kRetryMaxMs : delayMs * 2);
        gNeedReopen = false; // before opening: an error during the open requests it again
        sup.unlock();
        bool ok = false;
        {
            std::lock_guard<std::mutex> lk(gMtx);
            if (gWanted.load()) {
                closeLocked();
                ok = openLocked();
            }
        }
        sup.lock();
        openedNs = ok ? nowNs() : 0;
        if (ok) gReopens.fetch_add(1);
        else gNeedReopen = true;
    }
}


} // namespace

extern "C" {

JNIEXPORT jboolean JNICALL
Java_app_audiowificast_receiver_NativeAudio_start(JNIEnv *, jobject) {
    std::lock_guard<std::mutex> life(gLifeMtx);
    if (gWanted.load()) return gOpen.load() ? JNI_TRUE : JNI_FALSE;
    std::unique_lock<std::mutex> lk(gMtx);
    {
        std::lock_guard<std::mutex> sup(gSupMtx);
        gNeedReopen = false;
        gWanted.store(true);
    }
    gReopens = 0;
    gWrite = 0;
    gRead = 0;
    gUnderrunFrames = 0;
    gUnderrunEvents = 0;
    gDroppedPackets = 0;
    gPeak = 0;
    gAdapt = 0;
    gConsumed = 0;
    gAdaptChangedNs = nowNs();
    gPrimed = false;
    gFadeIn = true;
    gCallback = std::make_shared<Callback>();

    const bool ok = openLocked();
    lk.unlock();
    if (!ok) {
        std::lock_guard<std::mutex> sup(gSupMtx);
        gNeedReopen = true;
    }
    gSupervisor = std::thread(supervisorLoop, ok);
    return ok ? JNI_TRUE : JNI_FALSE;
}

JNIEXPORT void JNICALL
Java_app_audiowificast_receiver_NativeAudio_stop(JNIEnv *, jobject) {
    std::lock_guard<std::mutex> life(gLifeMtx);
    {
        std::lock_guard<std::mutex> sup(gSupMtx);
        gWanted.store(false);
    }
    gSupCv.notify_all();
    if (gSupervisor.joinable()) gSupervisor.join();
    std::lock_guard<std::mutex> lk(gMtx);
    closeLocked();
    gCallback.reset();
}

JNIEXPORT jboolean JNICALL
Java_app_audiowificast_receiver_NativeAudio_isOpen(JNIEnv *, jobject) {
    return gOpen.load() ? JNI_TRUE : JNI_FALSE;
}

// `frames` = buffer (prefill) in frames.
JNIEXPORT void JNICALL
Java_app_audiowificast_receiver_NativeAudio_setTargetFrames(JNIEnv *, jobject, jint frames) {
    gPrefill.store(frames);
}

// Returns 1 if the packet entered the ring, 0 if it was dropped.
JNIEXPORT jint JNICALL
Java_app_audiowificast_receiver_NativeAudio_write(JNIEnv *env, jobject, jshortArray arr,
                                                     jint frames, jint /*seq*/, jlong /*tsUs*/) {
    if (!gOpen.load() || frames <= 0 || frames > 2048) return 0;
    int16_t tmp[2048 * kChannels];
    env->GetShortArrayRegion(arr, 0, frames * kChannels, tmp);

    uint64_t w = gWrite.load(std::memory_order_relaxed);
    uint64_t r = gRead.load(std::memory_order_acquire);
    uint64_t fill = w - r;
    bool accepted = fill + static_cast<uint64_t>(frames) <=
                    static_cast<uint64_t>(capFrames());

    if (!accepted) {
        gDroppedPackets.fetch_add(1, std::memory_order_relaxed);
        return 0;
    }
    for (int32_t i = 0; i < frames; i++) {
        uint32_t idx = static_cast<uint32_t>((w + i) & kMask) * kChannels;
        gRing[idx] = tmp[i * kChannels];
        gRing[idx + 1] = tmp[i * kChannels + 1];
    }
    gWrite.store(w + frames, std::memory_order_release);
    return 1;
}

// out[0]=silence frames from dropouts, [1]=dropped packets, [2]=ring fill (frames),
// [3]=stream buffer (frames), [4]=frames per burst, [5]=performance mode (12=LowLatency),
// [6]=sharing (0=exclusive,1=shared), [7]=API (1=OpenSLES,2=AAudio),
// [8]=estimated latency x10 ms (-1 if unavailable), [9]=stream xruns,
// [10]=number of dropouts (underrun events),
// [11]=output peak (0..32768) since the previous read; only if the array has 12 slots
// (reading it resets it; a caller passing 11 slots does not touch it).
JNIEXPORT void JNICALL
Java_app_audiowificast_receiver_NativeAudio_getStats(JNIEnv *env, jobject, jlongArray out) {
    jlong v[16] = {0};
    const jsize len = env->GetArrayLength(out);
    v[0] = gUnderrunFrames.load();
    v[1] = gDroppedPackets.load();
    v[2] = static_cast<jlong>(gWrite.load() - gRead.load());
    v[8] = -1;
    v[10] = gUnderrunEvents.load();
    std::unique_lock<std::mutex> lk(gMtx, std::try_to_lock);
    if (lk.owns_lock() && gStream) {
        v[3] = gStream->getBufferSizeInFrames();
        v[4] = gStream->getFramesPerBurst();
        v[5] = static_cast<jlong>(gStream->getPerformanceMode());
        v[6] = static_cast<jlong>(gStream->getSharingMode());
        v[7] = static_cast<jlong>(gStream->getAudioApi());
        auto lat = gStream->calculateLatencyMillis();
        if (lat) v[8] = static_cast<jlong>(lat.value() * 10.0);
        auto x = gStream->getXRunCount();
        if (x) v[9] = x.value();
    }
    v[12] = gBurst.load();
    v[13] = effPrefill();
    v[14] = gConsumed.load();
    v[15] = gAdapt.load();
    if (len >= 12) v[11] = gPeak.exchange(0, std::memory_order_relaxed);
    env->SetLongArrayRegion(out, 0, len < 16 ? len : 16, v);
}

} // extern "C"
