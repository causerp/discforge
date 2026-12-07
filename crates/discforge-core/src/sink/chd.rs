use crate::error::{Error, Result};
use crate::image::{ImageMetadata, Sector, SubchannelSector, Track, TrackMode};
use crate::progress::{ProgressHandle, ProgressStage, ProgressUnit};
use crate::sink::ImageWriter;
use crate::util::msf::fmt_msf_local;
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// A temporary CUE/BIN writer that mirrors the source track's sector size:
/// a 2048-byte source stays MODE1/2048, a 2324-byte source stays MODE2/2324,
/// and a raw 2352-byte source stays raw. This is what makes CHD creation
/// preserve the original BIN layout when libchdman reads the CUE back.
struct CueInput {
    bin: BufWriter<File>,
    cue_path: PathBuf,
    meta: ImageMetadata,
    write_sub: bool,
}

impl CueInput {
    fn new(dir: &Path, meta: &ImageMetadata, write_sub: bool) -> Result<Self> {
        let bin_path = dir.join("input.bin");
        let cue_path = dir.join("input.cue");
        let bin = BufWriter::new(File::create(&bin_path)?);
        Ok(Self {
            bin,
            cue_path,
            meta: meta.clone(),
            write_sub,
        })
    }

    fn main_size(t: &Track) -> u32 {
        if t.file_sector_size == 2448 {
            2352
        } else {
            t.file_sector_size
        }
    }

    fn stride(&self, t: &Track) -> u64 {
        Self::main_size(t) as u64
            + if self.write_sub {
                crate::image::SUBCHANNEL_SECTOR_SIZE as u64
            } else {
                0
            }
    }

    /// Offset of a sector's main-channel bytes in the temporary BIN. Postgap
    /// sectors are not written and return `None`.
    fn sector_offset(&self, lba: u32) -> Option<(u64, u32)> {
        let mut off = 0u64;
        for t in self.meta.tracks() {
            let track_end = t.start_lba + t.total_sectors();
            if lba >= t.start_lba && lba < track_end {
                if t.postgap > 0 && lba >= t.index01_lba() + t.length {
                    return None;
                }
                let stride = self.stride(t);
                return Some((
                    off + (lba - t.start_lba) as u64 * stride,
                    Self::main_size(t),
                ));
            }
            off += (t.pregap + t.length) as u64 * self.stride(t);
        }
        None
    }

    fn write_sectors(&mut self, lba: u32, sectors: &[Sector]) -> Result<()> {
        for (i, s) in sectors.iter().enumerate() {
            let cur = lba + i as u32;
            let Some((off, main_size)) = self.sector_offset(cur) else {
                continue;
            };
            let Some(t) = self
                .meta
                .tracks()
                .find(|t| cur >= t.start_lba && cur < t.start_lba + t.total_sectors())
            else {
                continue;
            };
            self.bin.seek(SeekFrom::Start(off))?;
            match main_size {
                2352 => self.bin.write_all(&s.bytes)?,
                2048 => {
                    let data_off = t.mode.user_offset().ok_or_else(|| {
                        Error::Unsupported(format!(
                            "track {} has a 2048-byte file sector but mode {:?} has no user area",
                            t.number, t.mode
                        ))
                    })?;
                    self.bin.write_all(&s.bytes[data_off..data_off + 2048])?;
                }
                2324 => self.bin.write_all(&s.bytes[24..24 + 2324])?,
                2336 => self.bin.write_all(&s.bytes[16..16 + 2336])?,
                n => {
                    return Err(Error::Unsupported(format!(
                        "CHD CUE input cannot express track {} with {n}-byte sectors",
                        t.number
                    )));
                }
            }
            if self.write_sub {
                self.bin
                    .write_all(&[0u8; crate::image::SUBCHANNEL_SECTOR_SIZE])?;
            }
        }
        Ok(())
    }

    fn write_subchannel(&mut self, lba: u32, buf: &[SubchannelSector]) -> Result<()> {
        if !self.write_sub {
            return Err(Error::Unsupported(
                "CHD CUE input is not configured for subchannel".into(),
            ));
        }
        for (i, sub) in buf.iter().enumerate() {
            let cur = lba + i as u32;
            let Some((off, main_size)) = self.sector_offset(cur) else {
                continue;
            };
            self.bin.seek(SeekFrom::Start(off + main_size as u64))?;
            self.bin.write_all(&sub.bytes)?;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        self.bin.flush()?;
        let session = self
            .meta
            .sessions
            .first()
            .ok_or_else(|| Error::Invalid("source has no session".into()))?;
        let bin_name = "input.bin";
        let mut cue = String::new();
        if let Some(cat) = &session.catalog {
            cue.push_str(&format!("CATALOG {cat}\n"));
        }
        cue.push_str(&format!("FILE \"{bin_name}\" BINARY\n"));
        for t in &session.tracks {
            let mode = cue_mode(t);
            if self.write_sub {
                cue.push_str(&format!("  TRACK {:02} {} RW\n", t.number, mode));
            } else {
                cue.push_str(&format!("  TRACK {:02} {}\n", t.number, mode));
            }
            if let Some(isrc) = &t.isrc
                && !isrc.is_empty()
            {
                cue.push_str(&format!("    ISRC {isrc}\n"));
            }
            if t.pregap > 0 {
                cue.push_str(&format!("    INDEX 00 {}\n", fmt_msf_local(t.start_lba)));
                cue.push_str(&format!(
                    "    INDEX 01 {}\n",
                    fmt_msf_local(t.index01_lba())
                ));
            } else {
                cue.push_str(&format!(
                    "    INDEX 01 {}\n",
                    fmt_msf_local(t.index01_lba())
                ));
            }
            if t.postgap > 0 {
                cue.push_str(&format!("    POSTGAP {}\n", fmt_msf_local(t.postgap)));
            }
        }
        std::fs::write(&self.cue_path, cue)?;
        Ok(())
    }
}

fn cue_mode(t: &Track) -> &'static str {
    if t.mode == TrackMode::Audio {
        return "AUDIO";
    }
    match (t.mode, t.file_sector_size) {
        (TrackMode::Mode2Form1, 2048) => "MODE2/2048",
        (TrackMode::Mode2Form2, 2324) => "MODE2/2324",
        (TrackMode::Mode2, 2336) => "MODE2/2336",
        (_, 2048) => "MODE1/2048",
        (_, 2324) => "MODE2/2324",
        (_, 2336) => "MODE2/2336",
        _ => t.mode.as_cue_str(),
    }
}

pub struct ChdWriter {
    dst: PathBuf,
    cue: Option<CueInput>,
    dvd: Option<BufWriter<File>>,
    dvd_iso: Option<PathBuf>,
    user_offset: usize,
    is_dvd: bool,
    progress: ProgressHandle,
    total_sectors: u32,
    /// A single 2048-byte MODE1 track. `create_from_iso` preserves cooked
    /// sectors; `create_from_cue` would normalize it to raw 2352.
    is_iso_cd: bool,
    // Keep the temp directory last: open CUE/BIN/ISO handles must close before
    // it is removed on platforms that cannot unlink open files.
    temp: Option<tempfile::TempDir>,
}

impl ChdWriter {
    pub fn new(
        dst: &Path,
        meta: &ImageMetadata,
        write_subchannel: bool,
        progress: ProgressHandle,
    ) -> Result<Self> {
        if meta.sessions.len() != 1 {
            return Err(Error::Unsupported(
                "CHD writer does not support multi-session images".into(),
            ));
        }
        let dst = if dst
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("chd"))
        {
            dst.to_path_buf()
        } else {
            dst.with_extension("chd")
        };
        let dir = tempfile::tempdir()?;
        if meta.media_dvd {
            let iso = dir.path().join("image.iso");
            let out = BufWriter::new(File::create(&iso)?);
            let track = meta
                .first_track()
                .ok_or_else(|| Error::Invalid("source has no tracks".into()))?;
            let user_offset = track
                .mode
                .user_offset()
                .ok_or_else(|| Error::Unsupported("CHD DVD requires a data track".into()))?;
            Ok(Self {
                dst,
                temp: Some(dir),
                cue: None,
                dvd: Some(out),
                dvd_iso: Some(iso),
                user_offset,
                is_dvd: true,
                progress,
                total_sectors: meta.total_sectors,
                is_iso_cd: false,
            })
        } else {
            let single_iso = !meta.subchannel_present
                && meta.is_single_track()
                && meta
                    .first_track()
                    .is_some_and(|t| t.mode == TrackMode::Mode1 && t.file_sector_size == 2048);
            if single_iso {
                let iso = dir.path().join("image.iso");
                let out = BufWriter::new(File::create(&iso)?);
                return Ok(Self {
                    dst,
                    temp: Some(dir),
                    cue: None,
                    dvd: Some(out),
                    dvd_iso: Some(iso),
                    user_offset: 16,
                    is_dvd: false,
                    progress,
                    total_sectors: meta.total_sectors,
                    is_iso_cd: true,
                });
            }
            let cue = CueInput::new(dir.path(), meta, write_subchannel)?;
            Ok(Self {
                dst,
                temp: Some(dir),
                cue: Some(cue),
                dvd: None,
                dvd_iso: None,
                user_offset: 0,
                is_dvd: false,
                progress,
                total_sectors: meta.total_sectors,
                is_iso_cd: false,
            })
        }
    }
}

impl ImageWriter for ChdWriter {
    fn write_sectors(&mut self, lba: u32, sectors: &[Sector]) -> Result<()> {
        if self.is_dvd || self.is_iso_cd {
            let out = self
                .dvd
                .as_mut()
                .ok_or_else(|| Error::Invalid("CHD ISO output is closed".into()))?;
            for s in sectors {
                out.write_all(&s.bytes[self.user_offset..self.user_offset + 2048])?;
            }
            Ok(())
        } else {
            self.cue
                .as_mut()
                .ok_or_else(|| Error::Invalid("CHD CD output is closed".into()))?
                .write_sectors(lba, sectors)
        }
    }

    fn write_subchannel(&mut self, lba: u32, buf: &[SubchannelSector]) -> Result<()> {
        self.cue
            .as_mut()
            .ok_or_else(|| Error::Invalid("CHD CD output is closed".into()))?
            .write_subchannel(lba, buf)
    }

    fn finish(&mut self) -> Result<()> {
        if self.is_dvd || self.is_iso_cd {
            if let Some(out) = self.dvd.as_mut() {
                out.flush()?;
            }
            self.dvd.take();
            let iso = self
                .dvd_iso
                .as_ref()
                .ok_or_else(|| Error::Invalid("CHD ISO temp path missing".into()))?;
            if self.is_dvd {
                let opts = libchdman_rs::dvd::DvdCreateOptions::default();
                let progress = self.progress.clone();
                let cancel = {
                    let p = progress.clone();
                    move || p.is_cancelled()
                };
                let mut report = |p: libchdman_rs::CompressionProgress| {
                    progress.update(
                        ProgressStage::Writing,
                        p.bytes_done,
                        Some(p.bytes_total),
                        ProgressUnit::Bytes,
                    );
                };
                libchdman_rs::dvd::create_from_iso(iso, &self.dst, opts, &mut report, &cancel)
                    .map_err(|e| Error::Parse(format!("CHD DVD create: {e:?}")))?;
                let total = self.total_sectors as u64 * 2048;
                progress.update(
                    ProgressStage::Writing,
                    total,
                    Some(total),
                    ProgressUnit::Bytes,
                );
            } else {
                let opts = libchdman_rs::cd::CdCreateOptions::default();
                let progress = self.progress.clone();
                let cancel = {
                    let p = progress.clone();
                    move || p.is_cancelled()
                };
                let mut report = |p: libchdman_rs::CompressionProgress| {
                    progress.update(
                        ProgressStage::Writing,
                        p.bytes_done,
                        Some(p.bytes_total),
                        ProgressUnit::Bytes,
                    );
                };
                libchdman_rs::cd::create_from_iso(iso, &self.dst, opts, &mut report, &cancel)
                    .map_err(|e| Error::Parse(format!("CHD CD ISO create: {e:?}")))?;
                let total = self.total_sectors as u64 * 2352;
                progress.update(
                    ProgressStage::Writing,
                    total,
                    Some(total),
                    ProgressUnit::Bytes,
                );
            }
        } else {
            let cue = self
                .cue
                .as_mut()
                .ok_or_else(|| Error::Invalid("CHD CD output is closed".into()))?;
            cue.finish()?;
            let opts = libchdman_rs::cd::CdCreateOptions::default();
            let progress = self.progress.clone();
            let cancel = {
                let p = progress.clone();
                move || p.is_cancelled()
            };
            let mut report = |p: libchdman_rs::CompressionProgress| {
                progress.update(
                    ProgressStage::Writing,
                    p.bytes_done,
                    Some(p.bytes_total),
                    ProgressUnit::Bytes,
                );
            };
            libchdman_rs::cd::create_from_cue(&cue.cue_path, &self.dst, opts, &mut report, &cancel)
                .map_err(|e| Error::Parse(format!("CHD CD create: {e:?}")))?;
            let total = self.total_sectors as u64 * 2352;
            progress.update(
                ProgressStage::Writing,
                total,
                Some(total),
                ProgressUnit::Bytes,
            );
        }
        self.temp = None;
        Ok(())
    }
}
