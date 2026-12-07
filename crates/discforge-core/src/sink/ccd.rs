//! CloneCD writer. Emits `.img` (2352-byte raw sectors) + `.ccd` (INI TOC) +
//! optional `.sub` companion.
//!
//! Descriptor shape follows `cue-2-ccd` and libmirage's expectations:
//! `TocEntries = tracks + 3` (0xA0 first track, 0xA1 last track, 0xA2
//! lead-out, then tracks), real positions in `PLBA`, `ALBA=-150`, and a
//! `[TRACK N]` section with `MODE`, `INDEX 0`, and `INDEX 1` for every track.

use crate::error::{Error, Result};
use crate::image::{ImageMetadata, Sector, SubchannelSector, Track, TrackMode};
use crate::sink::ImageWriter;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

pub struct CcdWriter {
    img: BufWriter<File>,
    sub: Option<BufWriter<File>>,
    ccd_path: PathBuf,
    img_path: PathBuf,
    synthesize_sub: bool,
    meta: ImageMetadata,
}

impl CcdWriter {
    pub fn new(
        dst: &Path,
        meta: &ImageMetadata,
        write_subchannel: bool,
        generate_subchannel: bool,
    ) -> Result<Self> {
        if meta.sessions.len() != 1 {
            return Err(Error::Unsupported(
                "CCD writer does not support multi-session images yet".into(),
            ));
        }
        if meta.sessions[0].tracks.is_empty() {
            return Err(Error::Invalid("cannot write a CCD with no tracks".into()));
        }
        let ccd_path = if dst
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("ccd"))
        {
            dst.to_path_buf()
        } else {
            dst.with_extension("ccd")
        };
        let img_path = ccd_path.with_extension("img");
        let img = BufWriter::new(File::create(&img_path)?);
        let sub = if write_subchannel {
            let sub_path = img_path.with_extension("sub");
            Some(BufWriter::new(File::create(sub_path)?))
        } else {
            None
        };
        // If the source has no subchannel and the user did not ask to drop
        // one, synthesize a standards-shaped `.sub` from the TOC. This is
        // what ODEs such as Rhea/Phoebe expect from CloneCD images.
        let synthesize_sub = generate_subchannel && !meta.subchannel_present;
        Ok(Self {
            img,
            sub,
            ccd_path,
            img_path,
            synthesize_sub,
            meta: meta.clone(),
        })
    }
}

impl ImageWriter for CcdWriter {
    fn write_sectors(&mut self, _lba: u32, sectors: &[Sector]) -> Result<()> {
        for s in sectors {
            self.img.write_all(&s.bytes)?;
        }
        Ok(())
    }

    fn write_subchannel(&mut self, _lba: u32, buf: &[SubchannelSector]) -> Result<()> {
        let sub = self
            .sub
            .as_mut()
            .ok_or_else(|| Error::Unsupported("CCD writer configured without subchannel".into()))?;
        for s in buf {
            sub.write_all(&s.bytes)?;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        self.img.flush()?;
        if let Some(s) = self.sub.as_mut() {
            s.flush()?;
        }
        if self.synthesize_sub {
            synthesize_sub(&self.meta, &self.img_path)?;
        }
        let ccd = self.render_ccd()?;
        std::fs::write(&self.ccd_path, ccd)?;
        Ok(())
    }
}

impl CcdWriter {
    fn render_ccd(&self) -> Result<String> {
        let tracks = &self.meta.sessions[0].tracks;
        let first = &tracks[0];
        let last = &tracks[tracks.len() - 1];
        let track_count = tracks.len();
        let toc_entries = track_count + 3;

        let mut out = String::new();
        out.push_str("[CloneCD]\nVersion=3\n\n");
        out.push_str("[Disc]\n");
        out.push_str(&format!("TocEntries={}\n", toc_entries));
        out.push_str("Sessions=1\n");
        out.push_str("DataTracksScrambled=0\n");
        out.push_str("CDTextLength=0\n");
        if let Some(cat) = &self.meta.sessions[0].catalog {
            out.push_str(&format!("CATALOG={}\n", cat));
        }
        out.push('\n');
        out.push_str("[Session 1]\n");
        out.push_str(&format!("PreGapMode={}\n", mode_code(first.mode)));
        out.push_str("PreGapSubC=1\n\n");

        let disc_type: u16 = if tracks.iter().any(|t| {
            matches!(
                t.mode,
                TrackMode::Mode2 | TrackMode::Mode2Form1 | TrackMode::Mode2Form2
            )
        }) {
            0x20
        } else {
            0x00
        };
        let first_control = control_byte(first.control, first.mode);
        let last_control = control_byte(last.control, last.mode);

        // Entry 0: first track.
        write_entry(
            &mut out,
            0,
            0xA0,
            first_control,
            (first.number, disc_type as u8, 0),
            (first.number as i64 * 60 + disc_type as i64) * 75 - 150,
        );
        // Entry 1: last track.
        write_entry(
            &mut out,
            1,
            0xA1,
            last_control,
            (last.number, 0, 0),
            last.number as i64 * 4500 - 150,
        );
        // Entry 2: lead-out.
        let total = self.meta.total_sectors;
        let (lm, ls, lf) = lba_to_msf(total + 150);
        write_entry(
            &mut out,
            2,
            0xA2,
            last_control,
            (lm as u8, ls as u8, lf as u8),
            total as i64,
        );
        // Track entries.
        for (i, t) in tracks.iter().enumerate() {
            let (m, s, f) = lba_to_msf(t.index01_lba() + 150);
            write_entry(
                &mut out,
                3 + i,
                t.number,
                control_byte(t.control, t.mode),
                (m as u8, s as u8, f as u8),
                t.index01_lba() as i64,
            );
        }

        // [TRACK N] sections carry mode, pregap, and the real data start.
        for t in tracks {
            out.push_str(&format!("[TRACK {}]\n", t.number));
            out.push_str(&format!("MODE={}\n", mode_code(t.mode)));
            if let Some(isrc) = &t.isrc
                && !isrc.is_empty()
            {
                out.push_str(&format!("ISRC={}\n", isrc));
            }
            if t.pregap > 0 {
                out.push_str(&format!("INDEX 0={}\n", t.start_lba));
            }
            out.push_str(&format!("INDEX 1={}\n", t.index01_lba()));
        }
        Ok(out)
    }
}

fn write_entry(
    out: &mut String,
    entry: usize,
    point: u8,
    control: u8,
    pmsf: (u8, u8, u8),
    plba: i64,
) {
    let (pmin, psec, pframe) = pmsf;
    out.push_str(&format!("[Entry {}]\n", entry));
    out.push_str("Session=1\n");
    out.push_str(&format!("Point=0x{:02x}\n", point));
    out.push_str("ADR=0x01\n");
    out.push_str(&format!("Control=0x{:02x}\n", control));
    out.push_str("TrackNo=0\n");
    out.push_str("AMin=0\nASec=0\nAFrame=0\n");
    out.push_str("ALBA=-150\n");
    out.push_str("Zero=0\n");
    out.push_str(&format!(
        "PMin={}\nPSec={}\nPFrame={}\nPLBA={}\n\n",
        pmin, psec, pframe, plba
    ));
}

fn control_byte(control: u8, mode: TrackMode) -> u8 {
    let c = control & 0x0F;
    if c == 0 { mode.default_control() } else { c }
}

fn mode_code(mode: TrackMode) -> u8 {
    match mode {
        TrackMode::Audio => 0,
        TrackMode::Mode1 => 1,
        TrackMode::Mode2 | TrackMode::Mode2Form1 | TrackMode::Mode2Form2 => 2,
    }
}

fn lba_to_msf(abs_lba: u32) -> (u32, u32, u32) {
    let m = abs_lba / (75 * 60);
    let s = (abs_lba / 75) % 60;
    let f = abs_lba % 75;
    (m, s, f)
}

// ---- CCD subchannel synthesis ------------------------------------------

fn synthesize_sub(meta: &ImageMetadata, img_path: &Path) -> Result<()> {
    let sub_path = img_path.with_extension("sub");
    let mut out = BufWriter::new(File::create(&sub_path)?);
    for lba in 0..meta.total_sectors {
        let (index, relative, gap) = track_position(meta, lba);
        let mut sector = [0u8; 96];
        if gap || (relative == 0 && index >= 1) {
            sector[0..12].fill(0xFF);
        }
        let mut q = [0u8; 12];
        if let Some(track) = track_at(meta, lba) {
            q[0] = if track.mode.is_data() { 0x41 } else { 0x01 };
            q[1] = to_bcd(track.number);
            q[2] = to_bcd(index);
            let rel = relative.unsigned_abs().min(u32::MAX as u64) as u32;
            let (rm, rs, rf) = sectors_to_msf(rel);
            q[3] = to_bcd(rm);
            q[4] = to_bcd(rs);
            q[5] = to_bcd(rf);
            q[6] = 0;
            let (am, asec, af) = sectors_to_msf(lba + 150);
            q[7] = to_bcd(am);
            q[8] = to_bcd(asec);
            q[9] = to_bcd(af);
            let crc = q_crc(&q[..10]);
            q[10] = (crc >> 8) as u8;
            q[11] = (crc & 0xFF) as u8;
        }
        sector[12..24].copy_from_slice(&q);
        out.write_all(&sector)?;
    }
    out.flush()?;
    Ok(())
}

fn track_at(meta: &ImageMetadata, lba: u32) -> Option<&Track> {
    meta.tracks()
        .find(|t| lba >= t.start_lba && lba < t.end_lba())
}

/// Returns `(index, relative_sector, is_gap)` for a track-relative LBA.
fn track_position(meta: &ImageMetadata, lba: u32) -> (u8, i64, bool) {
    if let Some(t) = track_at(meta, lba) {
        let index01 = t.index01_lba();
        let data_end = index01 + t.length;
        if lba < index01 {
            (0, lba as i64 - index01 as i64, true)
        } else if lba < data_end {
            (1, (lba - index01) as i64, false)
        } else {
            (1, (lba - index01) as i64, true)
        }
    } else {
        (1, 0, true)
    }
}

fn sectors_to_msf(sectors: u32) -> (u8, u8, u8) {
    let m = (sectors / (75 * 60)) as u8;
    let s = ((sectors / 75) % 60) as u8;
    let f = (sectors % 75) as u8;
    (m, s, f)
}

fn to_bcd(v: u8) -> u8 {
    ((v / 10) << 4) | (v % 10)
}

/// CRC-16/CCITT over the first 10 Q bytes, final XOR, as used by CCD `.sub`.
fn q_crc(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc ^ 0xFFFF
}
