//! Minimal WAV (RIFF/PCM) writer for CD-DA extraction.
//!
//! CD audio is 44100 Hz, 16-bit signed LE, 2 channels — 2352 bytes per sector.
//! Bytes pass through unchanged from the raw sector to the WAV data chunk.

use crate::error::Result;
use std::io::Write;

pub struct WavHeader {
    pub data_size: u64,
}

impl WavHeader {
    pub fn for_cdda(data_size: u64) -> Self {
        Self { data_size }
    }

    pub fn write<W: Write>(&self, w: &mut W) -> Result<()> {
        let data_size = self.data_size as u32;
        let riff_size = 36u32.saturating_add(data_size);

        w.write_all(b"RIFF")?;
        w.write_all(&riff_size.to_le_bytes())?;
        w.write_all(b"WAVE")?;

        w.write_all(b"fmt ")?;
        w.write_all(&16u32.to_le_bytes())?;
        w.write_all(&1u16.to_le_bytes())?; // PCM
        w.write_all(&2u16.to_le_bytes())?; // channels
        w.write_all(&44100u32.to_le_bytes())?; // sample rate
        w.write_all(&176_400u32.to_le_bytes())?; // byte rate
        w.write_all(&4u16.to_le_bytes())?; // block align
        w.write_all(&16u16.to_le_bytes())?; // bits per sample

        w.write_all(b"data")?;
        w.write_all(&data_size.to_le_bytes())?;
        Ok(())
    }
}
