// Salida de audio con Oboe (AAudio) en modo de baja latencia.
// Kotlin recibe los paquetes UDP y los empuja a un ring buffer SPSC; el callback de
// Oboe los consume. Colchon (jitter buffer): la salida espera a tener `gPrefill`
// cuadros antes de sonar y vuelve a esperarlos tras cada corte. Si el ring pasa de
// prefill + kHeadroom se descarta el paquete (mejor perder audio que acumular demora).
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
constexpr uint32_t kCapFrames = 1u << 14; // 16384 cuadros (potencia de 2)
constexpr uint32_t kMask = kCapFrames - 1;
constexpr int32_t kHeadroom = 960;

int16_t gRing[kCapFrames * kChannels];
std::atomic<uint64_t> gWrite{0};
std::atomic<uint64_t> gRead{0};
std::atomic<int64_t> gUnderrunFrames{0};
std::atomic<int64_t> gUnderrunEvents{0};
std::atomic<int64_t> gDroppedPackets{0};
std::atomic<int32_t> gPrefill{720};
// Colchon real = max(lo pedido, un bloque de salida + 10 ms) + gAdapt (sube tras cada corte y baja
// con calma). Un colchon menor que el bloque de salida del equipo (p. ej. 20 ms por el parlante en
// algunos equipos) nunca alcanza: cortes constantes y paquetes descartados.
std::atomic<int32_t> gBurst{256};
std::atomic<int32_t> gAdapt{0};
std::atomic<int64_t> gConsumed{0}; // cuadros entregados al altavoz (para medir deriva de reloj)
constexpr int32_t kAdaptStep = 240;   // +5 ms tras cada corte
constexpr int32_t kAdaptMax = 2880;   // hasta +60 ms
constexpr int32_t kFadeFrames = 96;   // rampa de 2 ms para no oir clics en cortes y arranques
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
std::atomic<int32_t> gPeak{0}; // pico (0..32768) de lo que suena desde la ultima lectura del medidor
bool gPrimed = false; // solo lo toca el callback de audio
bool gFadeIn = true;   // el proximo bloque con datos arranca con rampa de subida
int64_t gAdaptChangedNs = 0;

std::shared_ptr<oboe::AudioStream> gStream;
std::mutex gMtx;                    // protege gStream (abrir / cerrar / reabrir / leer stats)
std::mutex gLifeMtx;                // serializa start / stop completos
// Supervisor: un unico hilo por sesion (entre start y stop) que abre de nuevo la salida.
std::thread gSupervisor;
std::mutex gSupMtx;                 // protege gNeedReopen y las esperas del supervisor
std::condition_variable gSupCv;
bool gNeedReopen = false;
constexpr int kRetryMinMs = 200;
constexpr int kRetryMaxMs = 5000;
constexpr int64_t kStableNs = 5000000000LL; // una salida que duro esto se reabre sin espera
std::atomic<bool> gWanted{false};   // el servicio quiere audio (entre start y stop)
std::atomic<bool> gOpen{false};     // hay un stream abierto y sonando
std::atomic<int32_t> gReopens{0};   // veces que se reabrio por cambio de salida (auriculares, etc.)
bool openLocked();                  // abre y arranca el stream; exige tener gMtx

inline int64_t nowNs() {
    timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return static_cast<int64_t>(ts.tv_sec) * 1000000000LL + ts.tv_nsec;
}

class Callback : public oboe::AudioStreamDataCallback, public oboe::AudioStreamErrorCallback {
public:
    // Al enchufar/desenchufar auriculares (u otro cambio de salida) Android desconecta el stream:
    // hay que abrir uno nuevo sobre la salida nueva, o el audio queda mudo.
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
        // el colchon extra baja de a poco tras 20 s sin cortes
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
            if (gFadeIn && n > 0) { // rampa de subida tras un corte o al arrancar
                int32_t m = n < kFadeFrames ? n : kFadeFrames;
                for (int32_t i = 0; i < m; i++) {
                    out[i * kChannels] = static_cast<int16_t>(out[i * kChannels] * (i + 1) / m);
                    out[i * kChannels + 1] = static_cast<int16_t>(out[i * kChannels + 1] * (i + 1) / m);
                }
                gFadeIn = false;
            }
            if (n < numFrames) {
                if (n > 0) { // rampa de bajada antes del silencio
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
                gPrimed = false; // corte: volver a llenar el colchon
                fl |= 2;
            }
            gRead.store(r + n, std::memory_order_release);
            gConsumed.fetch_add(n, std::memory_order_relaxed);
            fl |= 1;
        }

        // Pico de la salida real para el medidor de la pantalla (solo lectura de `out`).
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
        // Ruta rapida (auriculares): un bloque de buffer = minima demora. Ruta lenta (parlante en
        // algunos equipos): los llamados llegan cada ~15 ms con picos de 29 ms y un buffer de un solo
        // bloque se vacia por dentro del sistema (cortes que la app no ve). Ahi se usan 3 bloques.
        int32_t burst = gStream->getFramesPerBurst();
        bool fast = gStream->getPerformanceMode() == oboe::PerformanceMode::LowLatency && burst <= 480;
        gStream->setBufferSizeInFrames(fast ? burst : burst * 3);
    }
    res = gStream->requestStart();
    if (res != oboe::Result::OK) { // abierto pero sin arrancar quedaria mudo: se descarta
        gStream->close();
        gStream.reset();
        gOpen.store(false);
        return false;
    }
    gOpen.store(true);
    return true;
}

void closeLocked() { // exige tener gMtx
    gOpen.store(false);
    if (gStream) {
        gStream->stop();
        gStream->close();
        gStream.reset();
    }
}

// Espera pedidos de reapertura (salida desconectada o que no abrio) y reintenta con espera
// creciente mientras gWanted sea true. stop() lo despierta y lo espera (join).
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
        gNeedReopen = false; // antes de abrir: un error durante la apertura vuelve a pedirlo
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

// `frames` = colchon (prefill) en cuadros.
JNIEXPORT void JNICALL
Java_app_audiowificast_receiver_NativeAudio_setTargetFrames(JNIEnv *, jobject, jint frames) {
    gPrefill.store(frames);
}

// Devuelve 1 si el paquete entro al ring, 0 si se descarto.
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

// out[0]=cuadros de silencio por corte, [1]=paquetes descartados, [2]=ring lleno (cuadros),
// [3]=buffer del stream (cuadros), [4]=cuadros por burst, [5]=modo rendimiento (12=LowLatency),
// [6]=compartir (0=exclusivo,1=compartido), [7]=API (1=OpenSLES,2=AAudio),
// [8]=latencia estimada x10 ms (-1 si no disponible), [9]=xruns del stream,
// [10]=cantidad de cortes (eventos de underrun),
// [11]=pico de la salida (0..32768) desde la lectura anterior; solo si el array tiene 12 posiciones
// (la lectura lo reinicia; quien pasa 11 posiciones no lo toca).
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
