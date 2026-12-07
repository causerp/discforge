//! Nero (`.nrg`) writer.
//!
//! Emits a NER5 (v2) DAO image with a 150-sector lead-in, CUEX cue points,
//! DAOX track offsets, SINF, MTYP, END!, and the NER5 footer. Nero DAO
//! offsets are absolute file offsets and include the lead-in, which is why
//! the lead-in is written before any program sectors.

use crate::error::{Error, Result};
use crate::image::{
    ImageMetadata, LEAD_IN_SECTORS, SECTOR_RAW_SIZE, SUBCHANNEL_SECTOR_SIZE, Sector,
    SubchannelSector, TrackMode,
};
use crate::sink::ImageWriter;
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

pub struct NrgWriter {
    out: BufWriter<File>,
    meta: ImageMetadata,
    data_size: u64,
    write_sub: bool,
    stride: u64,
    lead_in: u64,
}

impl NrgWriter {
    pub fn new(dst: &Path, meta: &ImageMetadata, write_subchannel: bool) -> Result<Self> {
        if meta.sessions.len() != 1 {
            return Err(Error::Unsupported(
                "NRG writer does not support multi-session images yet".into(),
            ));
        }
        if meta.sessions[0].tracks.is_empty() {
            return Err(Error::Invalid("cannot write an NRG with no tracks".into()));
        }
        let stride = SECTOR_RAW_SIZE as u64
            + if write_subchannel {
                SUBCHANNEL_SECTOR_SIZE as u64
            } else {
                0
            };
        let lead_in = LEAD_IN_SECTORS as u64 * stride;
        let mut out = BufWriter::new(File::create(dst)?);
        // Nero DAO images carry the 150-sector lead-in at the start of the
        // data area. Write it as zeroed sectors (including subchannel bytes
        // when this image carries interleaved subchannel).
        out.write_all(&vec![0u8; lead_in as usize])?;
        let data_size = meta.total_sectors as u64 * stride;
        Ok(Self {
            out,
            meta: meta.clone(),
            data_size,
            write_sub: write_subchannel,
            stride,
            lead_in,
        })
    }
}

impl ImageWriter for NrgWriter {
    fn write_sectors(&mut self, lba: u32, sectors: &[Sector]) -> Result<()> {
        if self.write_sub {
            self.out
                .seek(SeekFrom::Start(self.lead_in + lba as u64 * self.stride))?;
            let zeros = [0u8; SUBCHANNEL_SECTOR_SIZE];
            for s in sectors {
                self.out.write_all(&s.bytes)?;
                self.out.write_all(&zeros)?;
            }
        } else {
            for s in sectors {
                self.out.write_all(&s.bytes)?;
            }
        }
        Ok(())
    }

    fn write_subchannel(&mut self, lba: u32, buf: &[SubchannelSector]) -> Result<()> {
        if !self.write_sub {
            return Err(Error::Unsupported(
                "NRG writer is not configured for interleaved subchannel".into(),
            ));
        }
        self.out.seek(SeekFrom::Start(
            self.lead_in + lba as u64 * self.stride + SECTOR_RAW_SIZE as u64,
        ))?;
        for (i, s) in buf.iter().enumerate() {
            self.out.write_all(&s.bytes)?;
            if i + 1 < buf.len() {
                self.out.seek(SeekFrom::Current(SECTOR_RAW_SIZE as i64))?;
            }
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        self.out.flush()?;
        let chunks_offset = self.lead_in + self.data_size;

        let tracks = &self.meta.sessions[0].tracks;
        let track_count = tracks.len() as u32;

        // ---- CUEX ----
        let cue_entries = 1 + tracks.len() * 2 + 1;
        let cue_len = (cue_entries * 8) as u32;
        self.out.write_all(b"CUEX")?;
        self.out.write_all(&cue_len.to_be_bytes())?;
        write_cue(&mut self.out, 0x01, 0, 0, -150)?;
        for t in tracks {
            let ctl = if t.mode.is_data() {
                0x40 | (t.control & 0x0F)
            } else {
                0x20 | (t.control & 0x0F)
            };
            write_cue(&mut self.out, ctl, t.number, 0, t.start_lba as i32)?;
            write_cue(&mut self.out, ctl, t.number, 1, t.index01_lba() as i32)?;
        }
        write_cue(&mut self.out, 0x01, 0xAA, 1, self.meta.total_sectors as i32)?;

        // ---- DAOX ----
        let dao_len = 22u32 + 42 * track_count;
        self.out.write_all(b"DAOX")?;
        self.out.write_all(&dao_len.to_be_bytes())?;
        self.out.write_all(&dao_len.to_be_bytes())?;
        let mut mcn = [0u8; 13];
        if let Some(cat) = &self.meta.sessions[0].catalog {
            let bytes = cat.as_bytes();
            let n = bytes.len().min(13);
            mcn[..n].copy_from_slice(&bytes[..n]);
        }
        self.out.write_all(&mcn)?;
        self.out.write_all(&[0u8])?; // padding
        let toc_type: u16 = if tracks.iter().any(|t| {
            matches!(
                t.mode,
                TrackMode::Mode2 | TrackMode::Mode2Form1 | TrackMode::Mode2Form2
            )
        }) {
            0x2001
        } else if tracks.iter().any(|t| t.mode.is_data()) {
            0x0001
        } else {
            0x0000
        };
        self.out.write_all(&toc_type.to_be_bytes())?;
        self.out
            .write_all(&[tracks[0].number, tracks[tracks.len() - 1].number])?;
        for t in tracks {
            let mut isrc = [0u8; 12];
            if let Some(s) = &t.isrc {
                let bytes = s.as_bytes();
                let n = bytes.len().min(12);
                isrc[..n].copy_from_slice(&bytes[..n]);
            }
            self.out.write_all(&isrc)?;
            self.out.write_all(&(self.stride as u16).to_be_bytes())?;
            self.out
                .write_all(&mode_word(t.mode, self.write_sub).to_be_bytes())?;
            self.out.write_all(&1u16.to_be_bytes())?;
            let idx0 = self.lead_in + t.start_lba as u64 * self.stride;
            let idx1 = self.lead_in + t.index01_lba() as u64 * self.stride;
            let idx2 = self.lead_in + (t.start_lba + t.total_sectors()) as u64 * self.stride;
            self.out.write_all(&idx0.to_be_bytes())?;
            self.out.write_all(&idx1.to_be_bytes())?;
            self.out.write_all(&idx2.to_be_bytes())?;
        }

        // ---- SINF / MTYP / END! ----
        self.out.write_all(b"SINF")?;
        self.out.write_all(&4u32.to_be_bytes())?;
        self.out.write_all(&track_count.to_be_bytes())?;
        self.out.write_all(b"MTYP")?;
        self.out.write_all(&4u32.to_be_bytes())?;
        self.out.write_all(&1u32.to_be_bytes())?;
        self.out.write_all(b"END!")?;
        self.out.write_all(&0u32.to_be_bytes())?;

        // ---- footer ----
        self.out.write_all(b"NER5")?;
        self.out.write_all(&chunks_offset.to_be_bytes())?;
        self.out.flush()?;
        Ok(())
    }
}

fn write_cue<W: Write>(out: &mut W, control: u8, track: u8, index: u8, lba: i32) -> Result<()> {
    out.write_all(&[control, to_bcd(track), to_bcd(index), 0])?;
    out.write_all(&lba.to_be_bytes())?;
    Ok(())
}

fn to_bcd(v: u8) -> u8 {
    if v == 0xAA {
        0xAA
    } else {
        ((v / 10) << 4) | (v % 10)
    }
}

fn mode_word(mode: TrackMode, with_sub: bool) -> u16 {
    match (mode, with_sub) {
        (TrackMode::Audio, false) => 0x0700,
        (TrackMode::Mode1, false) => 0x0500,
        (TrackMode::Mode2 | TrackMode::Mode2Form1 | TrackMode::Mode2Form2, false) => 0x0600,
        (TrackMode::Mode1, true) => 0x0F00,
        (TrackMode::Audio, true) => 0x1000,
        (TrackMode::Mode2 | TrackMode::Mode2Form1 | TrackMode::Mode2Form2, true) => 0x1100,
    }
}
