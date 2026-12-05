use std::fs::File;
use std::io::{Seek, SeekFrom, Write};

/// WAV PCM 16-bit estereo 48 kHz; el encabezado se completa al cerrar.
pub struct WavOut {
    f: File,
    bytes: u32,
}

impl WavOut {
    pub fn create(path: &str) -> std::io::Result<Self> {
        let mut f = File::create(path)?;
        f.write_all(&[0u8; 44])?;
        Ok(Self { f, bytes: 0 })
    }

    pub fn write_i16(&mut self, v: &[i16]) {
        let mut buf = Vec::with_capacity(v.len() * 2);
        for s in v {
            buf.extend_from_slice(&s.to_le_bytes());
        }
        let _ = self.f.write_all(&buf);
        self.bytes += buf.len() as u32;
    }

    pub fn finish(mut self) {
        let mut h = Vec::with_capacity(44);
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&(36 + self.bytes).to_le_bytes());
        h.extend_from_slice(b"WAVEfmt ");
        h.extend_from_slice(&16u32.to_le_bytes());
        h.extend_from_slice(&1u16.to_le_bytes());
        h.extend_from_slice(&2u16.to_le_bytes());
        h.extend_from_slice(&48_000u32.to_le_bytes());
        h.extend_from_slice(&(48_000u32 * 4).to_le_bytes());
        h.extend_from_slice(&4u16.to_le_bytes());
        h.extend_from_slice(&16u16.to_le_bytes());
        h.extend_from_slice(b"data");
        h.extend_from_slice(&self.bytes.to_le_bytes());
        let _ = self.f.seek(SeekFrom::Start(0));
        let _ = self.f.write_all(&h);
    }
}
