//! CHD reader backed by MAME's `chd_file` core through `libchdman-rs`.
//!
//! The public libchdman API does not expose subchannel bytes, so CHD
//! subchannel data is reported and then dropped with a warning. Everything
//! else is read through the two chdman extraction paths:
//!   * CD/GD-ROM -> temporary CUE/BIN -> our normal BIN/CUE reader
//!   * DVD       -> temporary ISO     -> our normal ISO reader
//!
//! Extraction is lazy: `info` only walks the CHD metadata.

use crate::error::{Error, Result};
use crate::image::{ImageMetadata, Sector, Session, SubchannelSector, Track, TrackMode};
use crate::progress::{ProgressHandle, ProgressStage, ProgressUnit};
use crate::source::{self, ImageReader};
use libchdman_rs::cd::{CdSubcodeReader, TrackType as ChdTrackType};
use libchdman_rs::{Chd, ChdError};
use std::path::{Path, PathBuf};

pub fn is_chd(path: &Path) -> bool {
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return false,
    };
    use std::io::Read;
    let mut head = [0u8; 8];
    f.read_exact(&mut head).is_ok() && &head == b"MComprHD"
}

fn map_err(e: ChdError) -> Error {
    match e {
        ChdError::NotCdMedia => Error::Unsupported("CHD does not contain CD/GD-ROM media".into()),
        other => Error::Parse(format!("CHD: {other:?}")),
    }
}

fn track_mode(t: ChdTrackType) -> TrackMode {
    match t {
        ChdTrackType::Mode1 | ChdTrackType::Mode1Raw => TrackMode::Mode1,
        ChdTrackType::Mode2 | ChdTrackType::Mode2Raw => TrackMode::Mode2,
        ChdTrackType::Mode2Form1 => TrackMode::Mode2Form1,
        ChdTrackType::Mode2Form2 | ChdTrackType::Mode2FormMix => TrackMode::Mode2Form2,
        ChdTrackType::Audio => TrackMode::Audio,
    }
}

fn track_sector_size(t: ChdTrackType) -> u32 {
    match t {
        ChdTrackType::Mode1 => 2048,
        ChdTrackType::Mode2 => 2336,
        ChdTrackType::Mode2Form1 | ChdTrackType::Mode2Form2 | ChdTrackType::Mode2FormMix => 2352,
        ChdTrackType::Mode1Raw | ChdTrackType::Mode2Raw | ChdTrackType::Audio => 2352,
    }
}

pub struct ChdReader {
    meta: ImageMetadata,
    chd_path: PathBuf,
    is_dvd: bool,
    progress: ProgressHandle,
    // `inner` holds file handles into the temporary extraction. Keep it before
    // `temp` so it is dropped (closing handles) before the directory is removed.
    inner: Option<Box<dyn ImageReader>>,
    temp: Option<tempfile::TempDir>,
    sub_reader: Option<CdSubcodeReader>,
}

impl ChdReader {
    pub fn open(path: &Path, progress: ProgressHandle) -> Result<Self> {
        let chd = Chd::open(
            path.to_str()
                .ok_or_else(|| Error::Invalid("non-UTF-8 CHD path".into()))?,
            false,
            None,
        )
        .map_err(map_err)?;
        let info = chd.info().map_err(map_err)?;
        if info.is_dvd {
            let sectors = (chd.logical_bytes() / 2048) as u32;
            let mut track = Track::new(1, TrackMode::Mode1, 0, 0, sectors, 2048);
            track.control = 0x04;
            let meta = ImageMetadata {
                source_format: "chd".into(),
                sessions: vec![Session::new(vec![track])],
                total_sectors: sectors,
                files: vec![path.to_path_buf()],
                subchannel_present: false,
                media_dvd: true,
                warnings: vec!["CHD DVD is a flat 2048-byte image".into()],
            };
            return Ok(Self {
                meta,
                chd_path: path.to_path_buf(),
                is_dvd: true,
                progress,
                temp: None,
                inner: None,
                sub_reader: None,
            });
        }
        if !info.is_cd && !info.is_gd {
            return Err(Error::Unsupported(
                "CHD is neither CD/GD-ROM nor DVD media".into(),
            ));
        }
        let tracks = libchdman_rs::cd::list_tracks(&chd).map_err(map_err)?;
        if tracks.is_empty() {
            return Err(Error::Invalid("CHD reports no CD tracks".into()));
        }
        let mut out = Vec::with_capacity(tracks.len());
        let mut running = 0u32;
        let mut warnings = Vec::new();
        let mut subchannel = false;
        for (i, t) in tracks.iter().enumerate() {
            let mode = track_mode(t.track_type);
            let pregap = t.pregap;
            let postgap = t.postgap;
            let total = t.frames;
            let length = total.saturating_sub(pregap).saturating_sub(postgap);
            let mut track = Track::new(
                (i + 1) as u8,
                mode,
                running,
                pregap,
                length,
                track_sector_size(t.track_type),
            );
            track.postgap = postgap;
            track.pregap_is_data = pregap > 0;
            track.control = mode.default_control();
            if t.subcode_type != libchdman_rs::cd::SubcodeType::None
                || t.pregap_subcode != libchdman_rs::cd::SubcodeType::None
            {
                subchannel = true;
            }
            out.push(track);
            running = running.saturating_add(total);
        }
        if subchannel {
            warnings.push("CHD contains subchannel data; it will be preserved when writing a target that supports it.".into());
        }
        let meta = ImageMetadata {
            source_format: "chd".into(),
            sessions: vec![Session::new(out)],
            total_sectors: running,
            files: vec![path.to_path_buf()],
            subchannel_present: subchannel,
            media_dvd: false,
            warnings,
        };
        Ok(Self {
            meta,
            chd_path: path.to_path_buf(),
            is_dvd: false,
            progress,
            temp: None,
            inner: None,
            sub_reader: None,
        })
    }

    fn ensure_inner(&mut self) -> Result<&mut Box<dyn ImageReader>> {
        if self.inner.is_none() {
            let dir = tempfile::tempdir()?;
            let progress = self.progress.clone();
            let cancel = {
                let p = progress.clone();
                move || p.is_cancelled()
            };
            let inner: Box<dyn ImageReader> = if self.is_dvd {
                let iso = dir.path().join("image.iso");
                let total = self.meta.total_sectors as u64 * 2048;
                let mut report = |done: u64| {
                    progress.update(
                        ProgressStage::Reading,
                        done,
                        Some(total),
                        ProgressUnit::Bytes,
                    );
                };
                libchdman_rs::dvd::extract_to_iso_cancellable(
                    &self.chd_path,
                    &iso,
                    &mut report,
                    &cancel,
                )
                .map_err(map_err)?;
                progress.update(
                    ProgressStage::Reading,
                    total,
                    Some(total),
                    ProgressUnit::Bytes,
                );
                Box::new(crate::source::iso::IsoReader::open(&iso)?)
            } else {
                let cue = dir.path().join("image.cue");
                let bin = dir.path().join("image.bin");
                let total = self.meta.total_sectors as u64 * 2352;
                let mut report = |done: u64| {
                    progress.update(
                        ProgressStage::Reading,
                        done,
                        Some(total),
                        ProgressUnit::Bytes,
                    );
                };
                libchdman_rs::cd::extract_to_cue_cancellable(
                    &self.chd_path,
                    &cue,
                    &bin,
                    &mut report,
                    &cancel,
                )
                .map_err(map_err)?;
                progress.update(
                    ProgressStage::Reading,
                    total,
                    Some(total),
                    ProgressUnit::Bytes,
                );
                Box::new(crate::source::bin_cue::BinCueReader::open_with(
                    &cue,
                    crate::source::CueEncoding::Auto,
                )?)
            };
            self.temp = Some(dir);
            self.inner = Some(inner);
        }
        self.inner
            .as_mut()
            .ok_or_else(|| Error::Invalid("CHD reader failed to initialize".into()))
    }
}

impl ImageReader for ChdReader {
    fn metadata(&self) -> &ImageMetadata {
        &self.meta
    }

    fn read_sectors(&mut self, lba: u32, buf: &mut [Sector]) -> Result<usize> {
        if lba >= self.meta.total_sectors {
            return Ok(0);
        }
        self.ensure_inner()?.read_sectors(lba, buf)
    }

    fn read_subchannel(&mut self, lba: u32, buf: &mut [SubchannelSector]) -> Result<usize> {
        if !self.meta.subchannel_present || buf.is_empty() || lba >= self.meta.total_sectors {
            return Ok(0);
        }
        if self.sub_reader.is_none() {
            let chd = Chd::open(
                self.chd_path
                    .to_str()
                    .ok_or_else(|| Error::Invalid("non-UTF-8 CHD path".into()))?,
                false,
                None,
            )
            .map_err(map_err)?;
            self.sub_reader = Some(CdSubcodeReader::open(chd).map_err(map_err)?);
        }
        let n = buf.len().min((self.meta.total_sectors - lba) as usize);
        let mut raw = vec![0u8; n * crate::image::SUBCHANNEL_SECTOR_SIZE];
        self.sub_reader
            .as_mut()
            .ok_or_else(|| Error::Invalid("CHD subcode reader missing".into()))?
            .read_subcodes(lba, n as u32, &mut raw)
            .map_err(map_err)?;
        for (i, sub) in buf.iter_mut().take(n).enumerate() {
            sub.bytes.copy_from_slice(
                &raw[i * crate::image::SUBCHANNEL_SECTOR_SIZE
                    ..(i + 1) * crate::image::SUBCHANNEL_SECTOR_SIZE],
            );
        }
        Ok(n)
    }
}

// Ensure `source::chd` is reachable from detect without creating a cycle.
#[allow(unused_imports)]
use source as _source;
