//! Alcohol 120% (`.mds` + `.mdf` + optional interleaved `.sub`) reader.
//!
//! `.mds` is a **binary**, little-endian forward tree, not text:
//!
//! * 88-byte header (`"MEDIA DESCRIPTOR"` + version at `0x10`, session count
//!   at `0x14`, session-block offset at `0x50`, DPM offset at `0x54`).
//! * 24-byte session blocks.
//! * 80-byte track blocks (lead-in blocks use points `0xA0`..`0xA2`).
//! * 8-byte extra blocks: `pregap` and `length` in sectors.
//! * 16-byte footer per track: filename offset (+ optional widechar flag).
//!
//! Pregap sectors are normally **not** stored in the `.mdf`; `start_offset`
//! points at the first data sector. The reader synthesizes zero pregap
//! sectors so the internal LBA model is uniform. Mode/sector-size layouts
//! follow libmirage's `image-mds` parser and Aaru's `Alcohol120` plugin.

use crate::error::{Error, Result};
use crate::image::{
    ImageMetadata, SECTOR_MODE2_2336_SIZE, SECTOR_MODE2_FORM2_SIZE, SECTOR_RAW_SIZE,
    SECTOR_USER_SIZE, SUBCHANNEL_SECTOR_SIZE, Sector, Session, SubchannelSector, Track, TrackMode,
};
use crate::source::{
    ImageReader, TrackRange, find_range, read_sector_from_range, read_subchannel_from_range,
};
use std::fs::File;
use std::path::{Path, PathBuf};

const HEADER_LEN: usize = 88;
const SESSION_LEN: usize = 24;
const TRACK_LEN: usize = 80;
const EXTRA_LEN: usize = 8;
const FOOTER_LEN: usize = 16;
const MAX_SESSIONS: usize = 16;
const MAX_BLOCKS: usize = 99;

#[derive(Debug)]
struct RawTrack {
    point: u8,
    mode: TrackMode,
    sector_size: u32,
    main_sector_size: u32,
    interleaved_sub: bool,
    pregap: u32,
    length: u32,
    start_offset: u64,
    start_sector: u32,
    control: u8,
}

pub struct MdsReader {
    mdf: File,
    ranges: Vec<TrackRange>,
    meta: ImageMetadata,
}

impl MdsReader {
    pub fn open(path: &Path) -> Result<Self> {
        let mds_path = if path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("mds"))
        {
            path.to_path_buf()
        } else {
            path.with_extension("mds")
        };
        let data = std::fs::read(&mds_path).map_err(Error::Io)?;
        if data.len() < HEADER_LEN {
            return Err(Error::Invalid("MDS descriptor is too small".into()));
        }
        if &data[0..16] != b"MEDIA DESCRIPTOR" {
            return Err(Error::Invalid(
                "not an Alcohol MDS file (missing \"MEDIA DESCRIPTOR\" signature)".into(),
            ));
        }
        let version_major = data[16];
        if version_major != 1 {
            return Err(Error::Unsupported(format!(
                "MDS v{}.{} is encrypted/compressed; only MDS v1 is supported",
                data[16], data[17]
            )));
        }
        let medium_type = le16(&data[18..20]);
        if medium_type >= 0x10 {
            return Err(Error::Unsupported(format!(
                "MDS medium type 0x{:02x} (DVD/HD-DVD/BD) is not supported",
                medium_type
            )));
        }

        let num_sessions = le16(&data[20..22]) as usize;
        let sessions_offset = le32(&data[80..84]) as usize;
        if num_sessions == 0 || num_sessions > MAX_SESSIONS {
            return Err(Error::Invalid(format!(
                "MDS declares {} sessions (expected 1..={})",
                num_sessions, MAX_SESSIONS
            )));
        }

        let mut parsed_sessions: Vec<Vec<RawTrack>> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        let mut first_data_file: Option<String> = None;
        let mut multi_file = false;

        for s in 0..num_sessions {
            let so = sessions_offset + s * SESSION_LEN;
            let session = data.get(so..so + SESSION_LEN).ok_or_else(|| {
                Error::Invalid(format!(
                    "MDS session {} points outside the descriptor",
                    s + 1
                ))
            })?;
            let all_blocks = session[10] as usize;
            if all_blocks > MAX_BLOCKS {
                return Err(Error::Invalid(format!(
                    "MDS session {} declares {} blocks",
                    s + 1,
                    all_blocks
                )));
            }
            let tracks_offset = le32(&session[20..24]) as usize;
            let mut session_tracks: Vec<RawTrack> = Vec::new();
            for b in 0..all_blocks {
                let to = tracks_offset + b * TRACK_LEN;
                let tb = data.get(to..to + TRACK_LEN).ok_or_else(|| {
                    Error::Invalid(format!(
                        "MDS session {} block {} points outside the descriptor",
                        s + 1,
                        b
                    ))
                })?;
                let point = tb[4];
                if !(1..=99).contains(&point) {
                    continue;
                }
                let mode = mode_from_byte(tb[0]).ok_or_else(|| {
                    Error::Unsupported(format!(
                        "MDS track {} has unknown mode 0x{:02x}",
                        point, tb[0]
                    ))
                })?;
                let stored_size = le16(&tb[16..18]) as u32;
                let subchannel = tb[1];
                let (main_size, interleaved_sub) = if subchannel == 0x08 {
                    if stored_size < SUBCHANNEL_SECTOR_SIZE as u32 {
                        return Err(Error::Invalid(format!(
                            "MDS track {} declares subchannel but sector size {}",
                            point, stored_size
                        )));
                    }
                    (stored_size - SUBCHANNEL_SECTOR_SIZE as u32, true)
                } else {
                    (stored_size, false)
                };
                match main_size {
                    x if x == SECTOR_RAW_SIZE as u32 => {}
                    x if x == SECTOR_USER_SIZE as u32 => {}
                    x if x == SECTOR_MODE2_2336_SIZE as u32 => {}
                    x if x == SECTOR_MODE2_FORM2_SIZE as u32 => {}
                    other => {
                        return Err(Error::Unsupported(format!(
                            "MDS track {} uses unsupported sector size {}",
                            point, other
                        )));
                    }
                }

                let extra_offset = le32(&tb[12..16]) as usize;
                let (pregap, length) = if extra_offset > 0 {
                    let eb = data
                        .get(extra_offset..extra_offset + EXTRA_LEN)
                        .ok_or_else(|| {
                            Error::Invalid(format!(
                                "MDS track {} extra block points outside the descriptor",
                                point
                            ))
                        })?;
                    (le32(&eb[0..4]), le32(&eb[4..8]))
                } else {
                    (0, 0)
                };

                let start_offset = le64(&tb[40..48]);
                let start_sector = le32(&tb[36..40]);
                let number_of_files = le32(&tb[48..52]);
                let footer_offset = le32(&tb[52..56]) as usize;
                if number_of_files > 1 {
                    multi_file = true;
                }
                if first_data_file.is_none() && footer_offset > 0 {
                    first_data_file = read_filename(&data, footer_offset);
                }

                session_tracks.push(RawTrack {
                    point,
                    mode,
                    sector_size: main_size,
                    main_sector_size: main_size,
                    interleaved_sub,
                    pregap,
                    length,
                    start_offset,
                    start_sector,
                    control: tb[2] & 0x0F,
                });
            }
            parsed_sessions.push(session_tracks);
        }

        if parsed_sessions.iter().all(|s| s.is_empty()) {
            return Err(Error::Invalid("MDS has no track blocks".into()));
        }
        if multi_file {
            return Err(Error::Unsupported(
                "MDS descriptors split across multiple .mdf files are not supported yet".into(),
            ));
        }

        let base = mds_path.parent().unwrap_or_else(|| Path::new("."));
        let mdf_path = locate_mdf(base, &mds_path, first_data_file.as_deref())?;
        let mdf = File::open(&mdf_path)
            .map_err(|e| Error::Invalid(format!("cannot open {}: {}", mdf_path.display(), e)))?;
        let mdf_size = mdf.metadata()?.len();

        let track_total: usize = parsed_sessions.iter().map(Vec::len).sum();
        let mut ranges = Vec::with_capacity(track_total);
        let mut session_groups: Vec<Session> = Vec::with_capacity(parsed_sessions.len());
        let mut running_lba = 0u32;
        let mut previous_end: u64 = 0;
        for (session_idx, group) in parsed_sessions.iter().enumerate() {
            let mut tracks = Vec::with_capacity(group.len());
            for (i, t) in group.iter().enumerate() {
                let total_data = t.length as u64 * t.main_sector_size as u64;
                if t.start_offset + total_data > mdf_size {
                    return Err(Error::Invalid(format!(
                        "MDS track {} extends past the end of {} (offset {}, {} bytes, file {})",
                        t.point,
                        mdf_path.display(),
                        t.start_offset,
                        total_data,
                        mdf_size
                    )));
                }
                if i > 0 && t.start_sector != 0 && t.start_sector < group[i - 1].start_sector {
                    warnings.push(format!(
                        "MDS track {} start LBA {} is not increasing",
                        t.point, t.start_sector
                    ));
                }
                let stride = t.sector_size as u64
                    + if t.interleaved_sub {
                        SUBCHANNEL_SECTOR_SIZE as u64
                    } else {
                        0
                    };
                let pregap_bytes = t.pregap as u64 * stride;
                // Alcohol/Aaru may store some or all of a track's pregap just
                // before start_offset. Detect it from the gap after the
                // previous track; otherwise synthesize the missing prefix.
                let stored_pregap = if t.start_offset >= pregap_bytes {
                    if previous_end == 0 {
                        pregap_bytes
                    } else {
                        t.start_offset
                            .saturating_sub(previous_end)
                            .min(pregap_bytes)
                    }
                } else {
                    0
                };
                let stored_sectors = (stored_pregap / stride) as u32;
                let missing_pregap = t.pregap.saturating_sub(stored_sectors);
                let data_start = running_lba + t.pregap;
                let stored_data_start = running_lba + missing_pregap;
                ranges.push(TrackRange {
                    start_lba: running_lba,
                    end_lba: data_start + t.length,
                    data_start_lba: stored_data_start,
                    data_end_lba: data_start + t.length,
                    file_index: 0,
                    file_offset_bytes: t.start_offset - stored_pregap,
                    sector_size: t.sector_size,
                    track_mode: t.mode,
                    interleaved_sub: t.interleaved_sub,
                });
                let mut track = Track::new(
                    t.point,
                    t.mode,
                    running_lba,
                    t.pregap,
                    t.length,
                    t.main_sector_size,
                );
                track.pregap_is_data = stored_sectors > 0;
                track.control = t.control;
                tracks.push(track);
                running_lba = data_start + t.length;
                previous_end = t.start_offset + t.length as u64 * stride;
            }
            if !tracks.is_empty() {
                session_groups.push(Session {
                    number: (session_idx + 1) as u8,
                    tracks,
                    catalog: None,
                });
            }
        }

        let mut meta = ImageMetadata {
            source_format: "mds".into(),
            sessions: session_groups,
            total_sectors: running_lba,
            files: vec![mds_path, mdf_path],
            subchannel_present: parsed_sessions.iter().flatten().any(|t| t.interleaved_sub),
            media_dvd: false,
            warnings,
        };
        if num_sessions > 1 {
            meta.add_warning(format!(
                "MDS has {} sessions; tracks were concatenated without inter-session gaps",
                num_sessions
            ));
        }
        if meta.subchannel_present {
            meta.add_warning("MDS uses interleaved 96-byte subchannel data");
        }

        Ok(Self { mdf, ranges, meta })
    }
}

fn mode_from_byte(mode: u8) -> Option<TrackMode> {
    match mode & 0x0F {
        0x01 | 0x09 => Some(TrackMode::Audio),
        0x02 | 0x0A => Some(TrackMode::Mode1),
        0x00 | 0x03 | 0x08 | 0x0B | 0x0F => Some(TrackMode::Mode2),
        0x04 | 0x0C => Some(TrackMode::Mode2Form1),
        0x05 | 0x0D => Some(TrackMode::Mode2Form2),
        _ => None,
    }
}

fn read_filename(data: &[u8], footer_offset: usize) -> Option<String> {
    let fb = data.get(footer_offset..footer_offset + FOOTER_LEN)?;
    let filename_offset = le32(&fb[0..4]) as usize;
    let widechar = le32(&fb[4..8]) != 0;
    if filename_offset == 0 || filename_offset >= data.len() {
        return None;
    }
    let bytes = &data[filename_offset..];
    if widechar {
        let mut units = Vec::new();
        for chunk in bytes.as_chunks::<2>().0 {
            let u = u16::from_le_bytes([chunk[0], chunk[1]]);
            if u == 0 {
                break;
            }
            units.push(u);
        }
        String::from_utf16(&units).ok()
    } else {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
    }
}

fn locate_mdf(base: &Path, mds_path: &Path, declared: Option<&str>) -> Result<PathBuf> {
    let stem = mds_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("image");
    let declared = declared.unwrap_or("*.mdf");
    let name = if declared == "*.mdf" || declared.is_empty() {
        format!("{}.mdf", stem)
    } else {
        declared.to_string()
    };
    let direct = base.join(&name);
    if direct.exists() {
        return Ok(direct);
    }
    // Case-insensitive fallback for descriptors authored on Windows.
    if let Ok(entries) = std::fs::read_dir(base) {
        let target = name.to_lowercase();
        for entry in entries.flatten() {
            if let Some(n) = entry.file_name().to_str()
                && n.to_lowercase() == target
            {
                return Ok(entry.path());
            }
        }
    }
    Err(Error::Invalid(format!(
        "cannot find MDS data file {} (declared \"{}\")",
        direct.display(),
        declared
    )))
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}
fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}
fn le64(b: &[u8]) -> u64 {
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

impl ImageReader for MdsReader {
    fn metadata(&self) -> &ImageMetadata {
        &self.meta
    }

    fn read_sectors(&mut self, lba: u32, buf: &mut [Sector]) -> Result<usize> {
        if lba >= self.meta.total_sectors {
            return Ok(0);
        }
        let remaining = (self.meta.total_sectors - lba) as usize;
        let n = buf.len().min(remaining);
        for (i, s) in buf.iter_mut().enumerate().take(n) {
            let cur = lba + i as u32;
            let range = find_range(&self.ranges, cur)
                .copied()
                .ok_or_else(|| Error::Invalid(format!("LBA {} outside any track", cur)))?;
            read_sector_from_range(&mut self.mdf, &range, cur, s)?;
        }
        Ok(n)
    }

    fn read_subchannel(&mut self, lba: u32, buf: &mut [SubchannelSector]) -> Result<usize> {
        if !self.meta.subchannel_present {
            return Ok(0);
        }
        if lba >= self.meta.total_sectors {
            return Ok(0);
        }
        let remaining = (self.meta.total_sectors - lba) as usize;
        let n = buf.len().min(remaining);
        for (i, s) in buf.iter_mut().enumerate().take(n) {
            let cur = lba + i as u32;
            let range = find_range(&self.ranges, cur)
                .copied()
                .ok_or_else(|| Error::Invalid(format!("LBA {} outside any track", cur)))?;
            read_subchannel_from_range(&mut self.mdf, &range, cur, s)?;
        }
        Ok(n)
    }
}
