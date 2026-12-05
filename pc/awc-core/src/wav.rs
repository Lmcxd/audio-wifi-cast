//! Grabacion WAV de diagnostico (feature `rec`, apagada por defecto; la activa `awc-cli` para
//! `--rec-dir`). Escribe en un hilo propio: quien graba (mezclador o captura) nunca espera al
//! disco. El encabezado se reescribe cada medio segundo, asi un corte brusco (Ctrl+C) deja un
//! archivo valido.

#[cfg(feature = "rec")]
mod imp {
    use std::fs::File;
    use std::io::{Seek, SeekFrom, Write};
    use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    /// Bloques en cola antes de empezar a descartar (unos 5 s de paquetes).
    const QUEUE: usize = 1024;
    const PATCH_EVERY: Duration = Duration::from_millis(500);

    /// WAV PCM 16-bit estereo 48 kHz. Al soltarlo se termina de escribir (puede esperar al
    /// disco: no soltarlo con el mezclador bloqueado).
    pub struct WavOut {
        tx: Option<SyncSender<Vec<i16>>>,
        join: Option<JoinHandle<()>>,
        dropped: u64,
    }

    impl WavOut {
        /// El archivo lo crea el hilo escritor: esta llamada no toca el disco.
        pub fn start(path: String) -> Option<Self> {
            let (tx, rx) = sync_channel(QUEUE);
            let join = std::thread::Builder::new()
                .name("awc-wav".into())
                .spawn(move || {
                    if let Err(e) = writer(rx, &path) {
                        eprintln!("[grabacion {path}] error: {e}");
                    }
                })
                .ok()?;
            Some(Self { tx: Some(tx), join: Some(join), dropped: 0 })
        }

        /// Encola muestras sin bloquear; si el disco no da abasto, se descartan.
        pub fn write_i16(&mut self, v: &[i16]) {
            if let Some(tx) = &self.tx {
                if tx.try_send(v.to_vec()).is_err() {
                    self.dropped += 1;
                }
            }
        }
    }

    impl Drop for WavOut {
        fn drop(&mut self) {
            self.tx = None; // el escritor vacia la cola y termina
            if let Some(j) = self.join.take() {
                let _ = j.join();
            }
            if self.dropped > 0 {
                eprintln!("[grabacion] se descartaron {} bloques", self.dropped);
            }
        }
    }

    fn header(bytes: u32) -> Vec<u8> {
        let mut h = Vec::with_capacity(44);
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&(36 + bytes).to_le_bytes());
        h.extend_from_slice(b"WAVEfmt ");
        h.extend_from_slice(&16u32.to_le_bytes());
        h.extend_from_slice(&1u16.to_le_bytes());
        h.extend_from_slice(&2u16.to_le_bytes());
        h.extend_from_slice(&48_000u32.to_le_bytes());
        h.extend_from_slice(&(48_000u32 * 4).to_le_bytes());
        h.extend_from_slice(&4u16.to_le_bytes());
        h.extend_from_slice(&16u16.to_le_bytes());
        h.extend_from_slice(b"data");
        h.extend_from_slice(&bytes.to_le_bytes());
        h
    }

    /// Reescribe el encabezado con el largo actual y vuelve al final.
    fn patch(f: &mut File, bytes: u32) -> std::io::Result<()> {
        f.seek(SeekFrom::Start(0))?;
        f.write_all(&header(bytes))?;
        f.seek(SeekFrom::End(0))?;
        Ok(())
    }

    fn writer(rx: Receiver<Vec<i16>>, path: &str) -> std::io::Result<()> {
        let mut f = File::create(path)?;
        f.write_all(&header(0))?;
        let mut bytes = 0u32;
        let mut patched = Instant::now();
        loop {
            match rx.recv_timeout(PATCH_EVERY) {
                Ok(v) => {
                    let buf: Vec<u8> = v.iter().flat_map(|s| s.to_le_bytes()).collect();
                    // tope del formato WAV (4 GB)
                    if bytes as u64 + buf.len() as u64 <= (u32::MAX - 36) as u64 {
                        f.write_all(&buf)?;
                        bytes += buf.len() as u32;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if patched.elapsed() >= PATCH_EVERY {
                patch(&mut f, bytes)?;
                patched = Instant::now();
            }
        }
        patch(&mut f, bytes)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn encabezado_valido_antes_y_despues_de_cerrar() {
            let p = std::env::temp_dir().join(format!("awc-test-{}.wav", std::process::id()));
            let _ = std::fs::remove_file(&p);
            let mut w = WavOut::start(p.to_string_lossy().into_owned()).unwrap();
            w.write_i16(&[1, -1, 2, -2]);
            // sin cerrar: el encabezado se actualiza solo
            let end = Instant::now() + Duration::from_secs(5);
            loop {
                let d = std::fs::read(&p).unwrap_or_default();
                if d.len() == 52 && d[40..44] == 8u32.to_le_bytes() {
                    break;
                }
                assert!(Instant::now() < end, "el encabezado no se actualizo");
                std::thread::sleep(Duration::from_millis(50));
            }
            w.write_i16(&[3, -3]);
            drop(w);
            let d = std::fs::read(&p).unwrap();
            assert_eq!(d.len(), 56);
            assert_eq!(&d[..4], b"RIFF");
            assert_eq!(d[40..44], 12u32.to_le_bytes());
            let _ = std::fs::remove_file(&p);
        }
    }
}

#[cfg(not(feature = "rec"))]
mod imp {
    /// Sin la feature `rec` no se puede construir: no hay grabacion.
    pub enum WavOut {}

    impl WavOut {
        pub fn start(_path: String) -> Option<Self> {
            None
        }

        pub fn write_i16(&mut self, _v: &[i16]) {
            match *self {}
        }
    }
}

pub use imp::WavOut;
