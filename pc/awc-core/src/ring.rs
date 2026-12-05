use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Maximo acumulado antes de descartar (100 ms) y lo que se conserva tras descartar (40 ms).
const MAX_FRAMES: usize = 4800;
const KEEP_FRAMES: usize = 1920;
/// Reserva para absorber que la captura entrega bloques de 10 ms y el mezclador toma 5 ms:
/// no se empieza a consumir hasta tener este colchon (cuadros) y se vuelve a esperar tras un corte.
const PRIME_FRAMES: usize = 480;

struct Inner {
    q: VecDeque<i16>,
    primed: bool,
    ever_had_data: bool,
}

/// Buffer de una ruta (fuente -> dispositivo). Cada ruta tiene su propia copia de las
/// muestras de la fuente, asi una fuente puede alimentar varios dispositivos.
pub struct RouteBuf {
    inner: Mutex<Inner>,
    gain_bits: AtomicU32,
    pub underruns: AtomicU64,
    pub overflows: AtomicU64,
}

impl RouteBuf {
    pub fn new(gain: f32) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner { q: VecDeque::new(), primed: false, ever_had_data: false }),
            gain_bits: AtomicU32::new(gain.to_bits()),
            underruns: AtomicU64::new(0),
            overflows: AtomicU64::new(0),
        })
    }

    pub fn gain(&self) -> f32 {
        f32::from_bits(self.gain_bits.load(Ordering::Relaxed))
    }

    pub fn set_gain(&self, g: f32) {
        self.gain_bits.store(g.to_bits(), Ordering::Relaxed);
    }

    /// Agrega muestras entrelazadas (L,R,L,R...).
    pub fn push(&self, pcm: &[i16]) {
        let mut g = self.inner.lock().unwrap();
        g.q.extend(pcm.iter().copied());
        g.ever_had_data = true;
        if g.q.len() > MAX_FRAMES * 2 {
            let drop = g.q.len() - KEEP_FRAMES * 2;
            g.q.drain(..drop);
            self.overflows.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Saca `frames` cuadros en `out` (len >= frames*2). Devuelve true si habia audio de verdad;
    /// si falta, rellena con ceros y cuenta un corte.
    pub fn pop(&self, frames: usize, out: &mut [i16]) -> bool {
        let need = frames * 2;
        let mut g = self.inner.lock().unwrap();
        if !g.primed {
            if g.q.len() >= PRIME_FRAMES * 2 {
                g.primed = true;
            } else {
                out[..need].fill(0);
                return false;
            }
        }
        if g.q.len() < need {
            let have = g.q.len();
            for (i, v) in g.q.drain(..have).enumerate() {
                out[i] = v;
            }
            out[have..need].fill(0);
            g.primed = false;
            if g.ever_had_data {
                self.underruns.fetch_add(1, Ordering::Relaxed);
            }
            return have > 0;
        }
        for (i, v) in g.q.drain(..need).enumerate() {
            out[i] = v;
        }
        true
    }
}
