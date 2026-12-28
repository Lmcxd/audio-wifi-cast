//! Diagnostic WAV recording (feature `rec`, off by default; `awc-cli` enables it for
//! `--rec-dir`). It writes on its own thread: whoever records (mixer or capture) never waits for the
//! disk. The header is rewritten every half second, so an abrupt stop (Ctrl+C) leaves a
//! valid file.

#[cfg(feature = "rec")]
mod imp {
    use std::fs::File;
    use std::io::{Seek, SeekFrom, Write};
    use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    /// Blocks queued before starting to discard (about 5 s of packets).
    const QUEUE: usize = 1024;
    const PATCH_EVERY: Duration = Duration::from_millis(500);

    /// 16-bit stereo 48 kHz PCM WAV. Dropping it finishes the write (it may wait for the
    /// disk: do not drop it while the mixer is blocked).
    pub struct WavOut {
        tx: Option<SyncSender<Vec<i16>>>,
        join: Option<JoinHandle<()>>,
        dropped: u64,
    }

    impl WavOut {
        /// The writer thread creates the file: this call does not touch the disk.
        pub fn start(path: String) -> Option<Self> {
            let (tx, rx) = sync_channel(QUEUE);
            let join = std::thread::Builder::new()
                .name("awc-wav".into())
                .spawn(move || {
                    if let Err(e) = writer(rx, &path) {
                        eprintln!("[recording {path}] error: {e}");
                    }
                })
                .ok()?;
            Some(Self { tx: Some(tx), join: Some(join), dropped: 0 })
        }

        /// Queues samples without blocking; if the disk cannot keep up, they are dropped.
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
            self.tx = None; // the writer drains the queue and finishes
            if let Some(j) = self.join.take() {
                let _ = j.join();
            }
            if self.dropped > 0 {
                eprintln!("[recording] dropped {} blocks", self.dropped);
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

    /// Rewrites the header with the current length and seeks back to the end.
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
                    // WAV format limit (4 GB)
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
            // not closed: the header updates itself
            let end = Instant::now() + Duration::from_secs(5);
            loop {
                let d = std::fs::read(&p).unwrap_or_default();
                if d.len() == 52 && d[40..44] == 8u32.to_le_bytes() {
                    break;
                }
                assert!(Instant::now() < end, "the header was not updated");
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
    /// Without the `rec` feature it cannot be built: there is no recording.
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
