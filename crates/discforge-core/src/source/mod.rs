pub mod bin_cue;
pub mod ccd;
pub mod chd;
pub mod iso;
pub mod mds;
pub mod nrg;

pub use bin_cue::CueEncoding;

use crate::error::{Error, Result};
use crate::image::{
    ImageMetadata, SECTOR_MODE2_2336_SIZE, SECTOR_MODE2_2336_SIZE_U32, SECTOR_MODE2_FORM2_SIZE,
    SECTOR_MODE2_FORM2_SIZE_U32, SECTOR_RAW_SIZE, SECTOR_RAW_SIZE_U32, SECTOR_USER_SIZE,
    SECTOR_USER_SIZE_U32, SUBCHANNEL_SECTOR_SIZE, Sector, SubchannelSector, TrackMode,
};
use crate::util::ecc;
use crate::util::sector::{write_mode1_sync_header, write_mode2_sync_header};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub trait ImageReader {
    fn metadata(&self) -> &ImageMetadata;
    fn read_sectors(&mut self, lba: u32, buf: &mut [Sector]) -> Result<usize>;
    fn read_subchannel(&mut self, _lba: u32, _buf: &mut [SubchannelSector]) -> Result<usize> {
        Ok(0)
    }
}

pub fn open(path: &Path) -> Result<Box<dyn ImageReader>> {
    open_with(path, CueEncoding::Auto)
}

pub fn open_with(path: &Path, cue_encoding: CueEncoding) -> Result<Box<dyn ImageReader>> {
    open_with_progress(
        path,
        cue_encoding,
        crate::progress::ProgressHandle::silent(),
    )
}

pub fn open_with_progress(
    path: &Path,
    cue_encoding: CueEncoding,
    progress: crate::progress::ProgressHandle,
) -> Result<Box<dyn ImageReader>> {
    match crate::detect::detect(path)? {
        crate::detect::Format::Iso => Ok(Box::new(iso::IsoReader::open(path)?)),
        crate::detect::Format::BinCue => Ok(Box::new(bin_cue::BinCueReader::open_with(
            path,
            cue_encoding,
        )?)),
        crate::detect::Format::Ccd => Ok(Box::new(ccd::CcdReader::open(path)?)),
        crate::detect::Format::Mds => Ok(Box::new(mds::MdsReader::open(path)?)),
        crate::detect::Format::Nrg => Ok(Box::new(nrg::NrgReader::open(path)?)),
        crate::detect::Format::Chd => Ok(Box::new(chd::ChdReader::open(path, progress)?)),
        crate::detect::Format::Zip => Err(Error::Unsupported(
            "ZIP is an output format, not a disc image".into(),
        )),
    }
}

// ---- Shared helpers for single-binary-file readers ----------------------

/// A contiguous track range inside one binary file.
///
/// `data_start_lba` is where the bytes in the file begin; for formats that
/// store pregap bytes it equals `start_lba`, and for formats that only record
/// a pregap length it equals `start_lba + pregap`. LBAs before
/// `data_start_lba` or at/after `data_end_lba` are synthesized as zero sectors
/// (generated pregap / postgap).
#[derive(Clone, Copy, Debug)]
pub(crate) struct TrackRange {
    pub start_lba: u32,
    pub end_lba: u32,
    pub data_start_lba: u32,
    pub data_end_lba: u32,
    pub file_index: usize,
    pub file_offset_bytes: u64,
    /// Main sector size in the file, excluding an interleaved 96-byte
    /// subchannel tail.
    pub sector_size: u32,
    pub track_mode: TrackMode,
    pub interleaved_sub: bool,
}

impl TrackRange {
    pub fn contains(&self, lba: u32) -> bool {
        lba >= self.start_lba && lba < self.end_lba
    }

    pub fn stride(&self) -> u64 {
        self.sector_size as u64 + if self.interleaved_sub { 96 } else { 0 }
    }

    pub fn data_contains(&self, lba: u32) -> bool {
        lba >= self.data_start_lba && lba < self.data_end_lba
    }
}

pub(crate) fn find_range(ranges: &[TrackRange], lba: u32) -> Option<&TrackRange> {
    ranges.iter().find(|r| r.contains(lba))
}

/// Read one sector from `file` at the given absolute LBA, using `range` to
/// locate the bytes. Normalizes every supported on-disk sector size to a
/// 2352-byte raw sector. Sectors outside the stored data (generated pregap or
/// postgap) are returned as zeroed raw sectors.
pub(crate) fn read_sector_from_range(
    file: &mut File,
    range: &TrackRange,
    lba: u32,
    sector: &mut Sector,
) -> Result<()> {
    sector.bytes = [0u8; SECTOR_RAW_SIZE];
    if !range.data_contains(lba) {
        return Ok(());
    }

    let offset = range.file_offset_bytes + (lba - range.data_start_lba) as u64 * range.stride();
    file.seek(SeekFrom::Start(offset))?;

    match range.sector_size {
        SECTOR_RAW_SIZE_U32 => {
            file.read_exact(&mut sector.bytes)?;
        }
        // A 2448-byte source is raw 2352 + 96-byte subchannel. Callers that
        // want the subchannel set `interleaved_sub`; the raw data is the same.
        2448 => {
            file.read_exact(&mut sector.bytes)?;
            let mut sub = [0u8; SUBCHANNEL_SECTOR_SIZE];
            file.read_exact(&mut sub)?;
        }
        SECTOR_USER_SIZE_U32 => match range.track_mode {
            TrackMode::Mode1 => {
                write_mode1_sync_header(&mut sector.bytes, lba);
                file.read_exact(&mut sector.bytes[16..16 + SECTOR_USER_SIZE])?;
                ecc::generate_mode1(&mut sector.bytes);
            }
            TrackMode::Mode2Form1 => {
                write_mode2_sync_header(&mut sector.bytes, lba);
                file.read_exact(&mut sector.bytes[24..24 + SECTOR_USER_SIZE])?;
                ecc::generate_mode2_form1(&mut sector.bytes);
            }
            other => {
                return Err(Error::Unsupported(format!(
                    "cooked {:?} input not supported",
                    other
                )));
            }
        },
        SECTOR_MODE2_2336_SIZE_U32 => {
            write_mode2_sync_header(&mut sector.bytes, lba);
            file.read_exact(&mut sector.bytes[16..16 + SECTOR_MODE2_2336_SIZE])?;
        }
        SECTOR_MODE2_FORM2_SIZE_U32 => {
            write_mode2_sync_header(&mut sector.bytes, lba);
            file.read_exact(&mut sector.bytes[24..24 + SECTOR_MODE2_FORM2_SIZE])?;
            ecc::generate_mode2_form2(&mut sector.bytes);
        }
        other => {
            return Err(Error::Unsupported(format!(
                "sector size {} not supported",
                other
            )));
        }
    }
    Ok(())
}

/// Read the 96-byte interleaved subchannel that follows the main sector.
pub(crate) fn read_subchannel_from_range(
    file: &mut File,
    range: &TrackRange,
    lba: u32,
    sub: &mut SubchannelSector,
) -> Result<bool> {
    sub.bytes = [0u8; SUBCHANNEL_SECTOR_SIZE];
    if !range.interleaved_sub || !range.contains(lba) {
        return Ok(false);
    }
    if !range.data_contains(lba) {
        return Ok(true);
    }
    let offset = range.file_offset_bytes
        + (lba - range.data_start_lba) as u64 * range.stride()
        + range.sector_size as u64;
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(&mut sub.bytes)?;
    Ok(true)
}

/// Detect the mode of a raw 2352-byte sector by inspecting its sync pattern
/// and header byte. Falls back to `fallback` when the sector doesn't look
/// like a raw data sector.
pub(crate) fn peek_sector_mode(
    file: &mut File,
    file_offset_bytes: u64,
    sector_size: u32,
    fallback: TrackMode,
) -> Result<TrackMode> {
    // Only raw (2352) and raw+subchannel (2448) sectors have a sync pattern.
    if sector_size != SECTOR_RAW_SIZE_U32 && sector_size != 2448 {
        return Ok(fallback);
    }
    const SYNC: [u8; 12] = [
        0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00,
    ];
    let saved = file.stream_position()?;
    let result = (|| -> Result<TrackMode> {
        file.seek(SeekFrom::Start(file_offset_bytes))?;
        let mut buf = [0u8; 24];
        if file.read_exact(&mut buf).is_err() {
            return Ok(fallback);
        }
        if buf[0..12] != SYNC {
            return Ok(TrackMode::Audio);
        }
        match buf[15] {
            0x01 => Ok(TrackMode::Mode1),
            0x02 => {
                // Subheader byte 18 (offset 16 = subheader start).
                let submode = buf[18];
                if submode & 0x20 != 0 {
                    Ok(TrackMode::Mode2Form2)
                } else if submode & 0x08 != 0 {
                    // Data bit set: Form 1 with a non-zero subheader.
                    Ok(TrackMode::Mode2Form1)
                } else {
                    Ok(TrackMode::Mode2Form1)
                }
            }
            _ => Ok(fallback),
        }
    })();
    let _ = file.seek(SeekFrom::Start(saved));
    result
}
