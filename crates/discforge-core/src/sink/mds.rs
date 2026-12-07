//! Alcohol 120% (`.mds` + `.mdf`) writer.
//!
//! Emits a v1 binary descriptor with the same forward-tree layout that
//! libmirage and Aaru read: 88-byte header, one 24-byte session block, three
//! lead-in track blocks (0xA0/0xA1/0xA2), one 80-byte block per track, an
//! 8-byte extra block per track, a 16-byte footer, and the `.mdf` filename.
//! The `.mdf` holds 2352-byte raw data sectors only; pregap/postgap sectors
//! are recorded as counts and synthesized by readers.

use crate::error::{Error, Result};
use crate::image::{ImageMetadata, SECTOR_RAW_SIZE, Sector, SubchannelSector, TrackMode};
use crate::sink::ImageWriter;
use crate::util::msf::{fmt_msf_absolute, fmt_msf_local};
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
struct OutTrack {
    number: u8,
    mode: TrackMode,
    start_lba: u32,
    pregap: u32,
    length: u32,
    control: u8,
    file_offset: u64,
    pregap_in_file: bool,
}

pub struct MdsWriter {
    mdf: BufWriter<File>,
    mds_path: PathBuf,
    mdf_path: PathBuf,
    tracks: Vec<OutTrack>,
    current: usize,
    stride: u64,
    write_sub: bool,
}

impl MdsWriter {
    pub fn new(dst: &Path, meta: &ImageMetadata, write_subchannel: bool) -> Result<Self> {
        if meta.sessions.len() != 1 {
            return Err(Error::Unsupported(
                "MDS writer does not support multi-session images yet".into(),
            ));
        }
        let mds_path = if dst
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("mds"))
        {
            dst.to_path_buf()
        } else {
            dst.with_extension("mds")
        };
        let mdf_path = mds_path.with_extension("mdf");

        let stride = SECTOR_RAW_SIZE as u64
            + if write_subchannel {
                crate::image::SUBCHANNEL_SECTOR_SIZE as u64
            } else {
                0
            };
        let mut tracks = Vec::with_capacity(meta.sessions[0].tracks.len());
        let mut offset = 0u64;
        for t in &meta.sessions[0].tracks {
            let data_offset = offset
                + if t.pregap_is_data {
                    t.pregap as u64 * stride
                } else {
                    0
                };
            tracks.push(OutTrack {
                number: t.number,
                mode: t.mode,
                start_lba: t.start_lba,
                pregap: t.pregap,
                length: t.length,
                control: t.control,
                // Offset of the track's first stored sector: pregap start
                // when the pregap is in the file, otherwise data start.
                file_offset: offset,
                pregap_in_file: t.pregap_is_data,
            });
            offset = data_offset + t.length as u64 * stride;
        }
        if tracks.is_empty() {
            return Err(Error::Invalid("cannot write an MDS with no tracks".into()));
        }

        let mdf = BufWriter::new(File::create(&mdf_path)?);
        Ok(Self {
            mdf,
            mds_path,
            mdf_path,
            tracks,
            current: 0,
            stride,
            write_sub: write_subchannel,
        })
    }
}

impl ImageWriter for MdsWriter {
    fn write_sectors(&mut self, lba: u32, sectors: &[Sector]) -> Result<()> {
        for (i, s) in sectors.iter().enumerate() {
            let cur = lba + i as u32;
            // Advance to the track containing this LBA. Pregap/postgap sectors
            // are not stored in the .mdf; they live in the extra block.
            while self.current < self.tracks.len() {
                let t = &self.tracks[self.current];
                let data_start = t.start_lba + t.pregap;
                let data_end = data_start + t.length;
                if cur < data_end || self.current + 1 == self.tracks.len() {
                    let store_start = if t.pregap_in_file {
                        t.start_lba
                    } else {
                        data_start
                    };
                    if cur >= store_start && cur < data_end {
                        let base = if t.pregap_in_file {
                            cur - t.start_lba
                        } else {
                            cur - data_start
                        };
                        let off = t.file_offset + base as u64 * self.stride;
                        self.mdf.seek(SeekFrom::Start(off))?;
                        self.mdf.write_all(&s.bytes)?;
                    }
                    break;
                }
                self.current += 1;
            }
            if self.current >= self.tracks.len() {
                return Err(Error::Invalid(format!(
                    "LBA {} is outside the MDS output tracks",
                    cur
                )));
            }
        }
        Ok(())
    }

    fn write_subchannel(&mut self, lba: u32, buf: &[SubchannelSector]) -> Result<()> {
        if !self.write_sub {
            return Err(Error::Unsupported(
                "MDS writer is not configured for subchannel".into(),
            ));
        }
        for (i, sub) in buf.iter().enumerate() {
            let cur = lba + i as u32;
            while self.current < self.tracks.len() {
                let t = &self.tracks[self.current];
                let data_end = t.start_lba + t.pregap + t.length;
                if cur < data_end || self.current + 1 == self.tracks.len() {
                    let store_start = if t.pregap_in_file {
                        t.start_lba
                    } else {
                        t.start_lba + t.pregap
                    };
                    if cur >= store_start && cur < data_end {
                        let base = if t.pregap_in_file {
                            cur - t.start_lba
                        } else {
                            cur - (t.start_lba + t.pregap)
                        };
                        let off =
                            t.file_offset + base as u64 * self.stride + SECTOR_RAW_SIZE as u64;
                        self.mdf.seek(SeekFrom::Start(off))?;
                        self.mdf.write_all(&sub.bytes)?;
                    }
                    break;
                }
                self.current += 1;
            }
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        self.mdf.flush()?;
        let descriptor = self.render_descriptor()?;
        std::fs::write(&self.mds_path, descriptor)?;
        Ok(())
    }
}

impl MdsWriter {
    fn render_descriptor(&self) -> Result<Vec<u8>> {
        const HEADER_LEN: usize = 88;
        const SESSION_LEN: usize = 24;
        const TRACK_LEN: usize = 80;
        const EXTRA_LEN: usize = 8;
        const FOOTER_LEN: usize = 16;
        let track_count = self.tracks.len();
        let session_offset = HEADER_LEN;
        let blocks_offset = session_offset + SESSION_LEN;
        let all_blocks = track_count + 3;
        let extra_offset = blocks_offset + all_blocks * TRACK_LEN;
        let footer_offset = extra_offset + track_count * EXTRA_LEN;
        let filename_offset = footer_offset + FOOTER_LEN;
        let filename = self
            .mdf_path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| Error::Invalid("invalid MDF filename".into()))?;
        let mut out = vec![0u8; filename_offset + filename.len() + 1];

        // ---- header ----
        out[0..16].copy_from_slice(b"MEDIA DESCRIPTOR");
        out[16] = 1;
        out[17] = 5;
        put_u16(&mut out[18..20], 0); // CD-ROM
        put_u16(&mut out[20..22], 1); // sessions
        put_u16(&mut out[22..24], 2); // Alcohol sets this, Daemon Tools expects it
        put_u32(&mut out[64..68], 0); // no DVD structures
        put_u32(&mut out[80..84], session_offset as u32);

        // ---- session block ----
        let sb = &mut out[session_offset..session_offset + SESSION_LEN];
        let first = &self.tracks[0];
        let last = self.tracks.last().expect("non-empty");
        put_i32(&mut sb[0..4], first.start_lba as i32 - 150);
        put_i32(
            &mut sb[4..8],
            (last.start_lba + last.pregap + last.length) as i32,
        );
        put_u16(&mut sb[8..10], 1);
        sb[10] = all_blocks as u8;
        sb[11] = 3;
        put_u16(&mut sb[12..14], first.number as u16);
        put_u16(&mut sb[14..16], last.number as u16);
        put_u32(&mut sb[20..24], blocks_offset as u32);

        // ---- lead-in blocks ----
        let disc_type: u16 = if self.tracks.iter().any(|t| {
            matches!(
                t.mode,
                TrackMode::Mode2 | TrackMode::Mode2Form1 | TrackMode::Mode2Form2
            )
        }) {
            0x20
        } else {
            0x00
        };
        let leadout_msf = fmt_msf_absolute(last.start_lba + last.pregap + last.length);
        let (lm, ls, lf) = parse_fmt_msf(&leadout_msf)?;

        let mut b0 = vec![0u8; TRACK_LEN];
        b0[2] = 0x10 | first.control;
        b0[4] = 0xA0;
        b0[9] = first.number;
        b0[10] = disc_type as u8;
        out[blocks_offset..blocks_offset + TRACK_LEN].copy_from_slice(&b0);

        let mut b1 = vec![0u8; TRACK_LEN];
        b1[2] = 0x10 | last.control;
        b1[4] = 0xA1;
        b1[9] = last.number;
        out[blocks_offset + TRACK_LEN..blocks_offset + 2 * TRACK_LEN].copy_from_slice(&b1);

        let mut b2 = vec![0u8; TRACK_LEN];
        b2[2] = 0x10 | first.control;
        b2[4] = 0xA2;
        b2[9] = lm;
        b2[10] = ls;
        b2[11] = lf;
        out[blocks_offset + 2 * TRACK_LEN..blocks_offset + 3 * TRACK_LEN].copy_from_slice(&b2);

        // ---- track blocks ----
        for (i, t) in self.tracks.iter().enumerate() {
            let base = blocks_offset + (3 + i) * TRACK_LEN;
            let b = &mut out[base..base + TRACK_LEN];
            b[0] = mode_byte(t.mode);
            b[1] = if self.write_sub { 0x08 } else { 0 };
            b[2] = 0x10 | t.control;
            b[3] = t.number;
            b[4] = t.number;
            // MDS stores both a 0-based MSF (min/sec/frame) and the absolute
            // MSF (PMin/PSec/PFrame) of the track start (pregap start), not
            // of INDEX 01. Real Alcohol descriptors use e.g. 00:00:00 and
            // 00:02:00 for a track at sector 0.
            let (m, s, f) = parse_fmt_msf(&fmt_msf_local(t.start_lba))?;
            let (pm, ps, pf) = parse_fmt_msf(&fmt_msf_absolute(t.start_lba))?;
            b[5] = m;
            b[6] = s;
            b[7] = f;
            b[8] = 0;
            b[9] = pm;
            b[10] = ps;
            b[11] = pf;
            put_u32(&mut b[12..16], (extra_offset + i * EXTRA_LEN) as u32);
            put_u16(&mut b[16..18], self.stride as u16);
            put_u32(&mut b[36..40], t.start_lba);
            let start_offset = t.file_offset
                + if t.pregap_in_file {
                    t.pregap as u64 * self.stride
                } else {
                    0
                };
            put_u64(&mut b[40..48], start_offset);
            put_u32(&mut b[48..52], 1); // one .mdf file
            put_u32(&mut b[52..56], footer_offset as u32);
        }

        // ---- extra blocks ----
        for (i, t) in self.tracks.iter().enumerate() {
            let base = extra_offset + i * EXTRA_LEN;
            put_u32(&mut out[base..base + 4], t.pregap);
            put_u32(&mut out[base + 4..base + 8], t.length);
        }

        // ---- footer + filename ----
        put_u32(
            &mut out[footer_offset..footer_offset + 4],
            filename_offset as u32,
        );
        put_u32(&mut out[footer_offset + 4..footer_offset + 8], 0); // ASCII
        out[filename_offset..filename_offset + filename.len()].copy_from_slice(filename.as_bytes());

        Ok(out)
    }
}

fn mode_byte(mode: TrackMode) -> u8 {
    match mode {
        TrackMode::Audio => 0xA9,
        TrackMode::Mode1 => 0xAA,
        TrackMode::Mode2 => 0xAB,
        TrackMode::Mode2Form1 => 0xAC,
        TrackMode::Mode2Form2 => 0xAD,
    }
}

fn parse_fmt_msf(s: &str) -> Result<(u8, u8, u8)> {
    let mut it = s.split(':');
    let m: u8 = it
        .next()
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| Error::Invalid(format!("invalid MSF '{}'", s)))?;
    let sec: u8 = it
        .next()
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| Error::Invalid(format!("invalid MSF '{}'", s)))?;
    let f: u8 = it
        .next()
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| Error::Invalid(format!("invalid MSF '{}'", s)))?;
    Ok((m, sec, f))
}

fn put_u16(dst: &mut [u8], v: u16) {
    dst.copy_from_slice(&v.to_le_bytes());
}
fn put_u32(dst: &mut [u8], v: u32) {
    dst.copy_from_slice(&v.to_le_bytes());
}
fn put_i32(dst: &mut [u8], v: i32) {
    dst.copy_from_slice(&v.to_le_bytes());
}
fn put_u64(dst: &mut [u8], v: u64) {
    dst.copy_from_slice(&v.to_le_bytes());
}
