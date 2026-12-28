use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Maximum accumulated before discarding (100 ms) and what is kept after discarding (40 ms).
const MAX_FRAMES: usize = 4800;
const KEEP_FRAMES: usize = 1920;
/// Reserve to absorb the fact that capture delivers 10 ms blocks while the mixer takes 5 ms:
/// consumption does not start until this cushion (frames) is filled, and it waits again after a dropout.
const PRIME_FRAMES: usize = 480;

struct Inner {
    q: VecDeque<i16>,
    primed: bool,
    ever_had_data: bool,
}

/// Buffer of one capture (process or input) toward one device. Each pair has its own
/// copy of the samples: one source can feed several devices and the captures of one
/// source do not get mixed together.
pub struct RouteBuf {
    inner: Mutex<Inner>,
    pub underruns: AtomicU64,
    pub overflows: AtomicU64,
}

impl RouteBuf {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner { q: VecDeque::new(), primed: false, ever_had_data: false }),
            underruns: AtomicU64::new(0),
            overflows: AtomicU64::new(0),
        })
    }

    /// Appends interleaved samples (L,R,L,R...).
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

    /// Pulls `frames` frames into `out` (len >= frames*2). Returns true if there was real audio;
    /// if it is missing, fills with zeros and counts a dropout.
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

/// A source -> device route: one `RouteBuf` per capture of the source, which are summed.
pub struct RouteMix {
    pub gain: f32,
    parts: Vec<(u64, Arc<RouteBuf>)>,
    /// dropouts and overflows from captures that already left (the counters never go backwards)
    old_underruns: u64,
    old_overflows: u64,
}

impl RouteMix {
    pub fn new(gain: f32) -> Self {
        Self { gain, parts: Vec::new(), old_underruns: 0, old_overflows: 0 }
    }

    /// Creates the buffer for capture `id`; it must be added to its destinations.
    pub fn add(&mut self, id: u64) -> Arc<RouteBuf> {
        let b = RouteBuf::new();
        self.parts.push((id, b.clone()));
        b
    }

    /// Removes the buffer of capture `id`.
    pub fn remove(&mut self, id: u64) {
        let (mut u, mut o) = (0, 0);
        self.parts.retain(|(i, b)| {
            if *i != id {
                return true;
            }
            u += b.underruns.load(Ordering::Relaxed);
            o += b.overflows.load(Ordering::Relaxed);
            false
        });
        self.old_underruns += u;
        self.old_overflows += o;
    }

    pub fn parts(&self) -> &[(u64, Arc<RouteBuf>)] {
        &self.parts
    }

    /// Pulls `frames` frames from each capture and sums them into `acc` with the route gain.
    /// `tmp` and `acc` are at least frames*2.
    pub fn mix_into(&self, frames: usize, tmp: &mut [i16], acc: &mut [i32]) {
        let n = frames * 2;
        for (_, buf) in &self.parts {
            buf.pop(frames, tmp);
            for (a, v) in acc[..n].iter_mut().zip(&tmp[..n]) {
                *a = a.saturating_add((*v as f32 * self.gain) as i32);
            }
        }
    }

    pub fn underruns(&self) -> u64 {
        self.old_underruns + self.parts.iter().map(|(_, b)| b.underruns.load(Ordering::Relaxed)).sum::<u64>()
    }

    pub fn overflows(&self) -> u64 {
        self.old_overflows + self.parts.iter().map(|(_, b)| b.overflows.load(Ordering::Relaxed)).sum::<u64>()
    }
}

/// Converts the sum to 16 bits, clipping at the extremes.
pub fn saturate(acc: &[i32], out: &mut [i16]) {
    for (o, a) in out.iter_mut().zip(acc) {
        *o = (*a).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const F: usize = 240;

    fn mix(m: &RouteMix) -> Vec<i16> {
        let mut tmp = vec![0i16; F * 2];
        let mut acc = vec![0i32; F * 2];
        let mut out = vec![0i16; F * 2];
        m.mix_into(F, &mut tmp, &mut acc);
        saturate(&acc, &mut out);
        out
    }

    #[test]
    fn suma_las_capturas_con_ganancia() {
        let mut m = RouteMix::new(0.5);
        let a = m.add(1);
        let b = m.add(2);
        a.push(&[1000; PRIME_FRAMES * 2]);
        b.push(&[-200; PRIME_FRAMES * 2]);
        assert!(mix(&m).iter().all(|v| *v == 400));
        // each capture advances at its own pace: they do not get mixed into one buffer
        assert!(mix(&m).iter().all(|v| *v == 400));
    }

    #[test]
    fn satura_en_los_extremos() {
        let mut m = RouteMix::new(1.5);
        m.add(1).push(&[30000; PRIME_FRAMES * 2]);
        m.add(2).push(&[30000; PRIME_FRAMES * 2]);
        assert!(mix(&m).iter().all(|v| *v == i16::MAX));
        let mut n = RouteMix::new(1.0);
        n.add(1).push(&[-30000; PRIME_FRAMES * 2]);
        n.add(2).push(&[-30000; PRIME_FRAMES * 2]);
        assert!(mix(&n).iter().all(|v| *v == i16::MIN));
    }

    #[test]
    fn una_captura_sin_datos_o_quitada_no_corta_a_la_otra() {
        let mut m = RouteMix::new(1.0);
        let a = m.add(1);
        m.add(2); // no data (e.g. failed)
        a.push(&[100; PRIME_FRAMES * 4]);
        assert!(mix(&m).iter().all(|v| *v == 100));
        m.remove(2);
        assert_eq!(m.parts().len(), 1);
        assert!(mix(&m).iter().all(|v| *v == 100));
    }

    #[test]
    fn los_cortes_no_retroceden_al_quitar_una_captura() {
        let mut m = RouteMix::new(1.0);
        m.add(1).push(&[1; PRIME_FRAMES * 2]);
        for _ in 0..3 {
            mix(&m); // the third request finds the buffer empty
        }
        assert_eq!(m.underruns(), 1);
        m.remove(1);
        assert_eq!(m.underruns(), 1);
    }
}
