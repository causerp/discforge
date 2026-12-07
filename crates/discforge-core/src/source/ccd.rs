//! CloneCD (`.ccd` + `.img` + optional `.sub`) reader.
//!
//! The `.ccd` descriptor is INI-style text. Track positions come from the
//! `PLBA` field of each `[Entry N]` and the `INDEX 0`/`INDEX 1` values of the
//! corresponding `[TRACK N]` section. `ALBA` is deliberately *not* used for
//! file offsets: real writers such as `cue-2-ccd` set `ALBA=-150` for every
//! entry and put the real 0-based positions in `PLBA`.
//!
//! Track mode is taken from the sector header when the image is raw; for
//! cooked 2048-byte images the `[TRACK N] MODE` value (0 audio, 1 Mode 1,
//! 2 Mode 2) is used.

use crate::error::{Error, Result};
use crate::image::{
    ImageMetadata, SECTOR_RAW_SIZE_U32, SECTOR_USER_SIZE, SECTOR_USER_SIZE_U32,
    SUBCHANNEL_SECTOR_SIZE, Sector, Session, SubchannelSector, Track, TrackMode,
};
use crate::source::{
    ImageReader, TrackRange, find_range, peek_sector_mode, read_sector_from_range,
    read_subchannel_from_range,
};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
struct CcdEntry {
    session: u8,
    point: u8,
    control: u8,
    alba: i32,
    plba: Option<i64>,
    pmin: u8,
    psec: u8,
    pframe: u8,
    track_no: u8,
}

#[derive(Debug, Default, Clone)]
struct CcdTrackSection {
    mode: Option<u8>,
    index0: Option<u32>,
    index1: Option<u32>,
    isrc: Option<String>,
    flags: u8,
}

#[derive(Debug, Default)]
struct CcdSheet {
    entries: Vec<CcdEntry>,
    tracks: BTreeMap<u8, CcdTrackSection>,
    data_tracks_scrambled: bool,
    sessions_declared: u8,
    catalog: Option<String>,
}

fn parse_ccd(text: &str) -> Result<CcdSheet> {
    let mut sheet = CcdSheet::default();
    let mut section = String::new();
    let mut current_entry: Option<CcdEntry> = None;
    let mut current_track: Option<u8> = None;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if let Some(e) = current_entry.take() {
                sheet.entries.push(e);
            }
            current_track = None;
            section = line[1..line.len() - 1].trim().to_ascii_uppercase();
            if let Some(n) = section.strip_prefix("ENTRY ") {
                current_entry = Some(CcdEntry {
                    session: 1,
                    point: n.trim().parse().unwrap_or(0),
                    ..CcdEntry::default()
                });
            } else if let Some(n) = section.strip_prefix("TRACK ")
                && let Ok(n) = n.trim().parse::<u8>()
            {
                current_track = Some(n);
            }
            continue;
        }
        let (key, value) = match line.split_once('=') {
            Some((k, v)) => (k.trim().to_ascii_uppercase(), v.trim()),
            None => continue,
        };

        if let Some(entry) = current_entry.as_mut() {
            match key.as_str() {
                "SESSION" => entry.session = parse_u8_auto(value)?,
                "POINT" => entry.point = parse_u8_auto(value)?,
                "CONTROL" => entry.control = parse_u8_auto(value)?,
                "ALBA" => entry.alba = parse_i32_auto(value)?,
                "PLBA" => entry.plba = Some(parse_i64_auto(value)?),
                "TRACKNO" => entry.track_no = parse_u8_auto(value)?,
                "PMIN" => entry.pmin = parse_u8_auto(value)?,
                "PSEC" => entry.psec = parse_u8_auto(value)?,
                "PFRAME" => entry.pframe = parse_u8_auto(value)?,
                _ => {}
            }
        } else if section == "DISC" {
            match key.as_str() {
                "DATATRACKSSCRAMBLED" => sheet.data_tracks_scrambled = value == "1",
                "SESSIONS" => sheet.sessions_declared = value.parse().unwrap_or(1),
                "CATALOG" => {
                    let v = value.trim().trim_matches('"');
                    if !v.is_empty() {
                        sheet.catalog = Some(v.to_string());
                    }
                }
                _ => {}
            }
        } else if let Some(track_no) = current_track {
            let ts = sheet.tracks.entry(track_no).or_default();
            match key.as_str() {
                "MODE" => ts.mode = value.parse().ok(),
                "INDEX 0" => ts.index0 = Some(parse_u32_auto(value)?),
                "INDEX 1" => ts.index1 = Some(parse_u32_auto(value)?),
                "ISRC" => {
                    if !value.is_empty() {
                        ts.isrc = Some(value.to_string());
                    }
                }
                "FLAGS" => ts.flags = parse_flags(value),
                _ => {}
            }
        }
    }
    if let Some(e) = current_entry.take() {
        sheet.entries.push(e);
    }
    Ok(sheet)
}

fn parse_flags(s: &str) -> u8 {
    let mut flags = 0;
    for f in s.split_whitespace() {
        match f.to_ascii_uppercase().as_str() {
            "DCP" | "COPY" => flags |= 0x02,
            "PRE" | "PREEMPHASIS" => flags |= 0x01,
            "4CH" => flags |= 0x08,
            _ => {}
        }
    }
    flags
}

fn parse_u8_auto(s: &str) -> Result<u8> {
    parse_u32_auto(s).and_then(|v| {
        u8::try_from(v).map_err(|_| Error::Parse(format!("number '{}' out of range", s)))
    })
}
fn parse_u32_auto(s: &str) -> Result<u32> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).map_err(|_| Error::Parse(format!("invalid number '{}'", s)))
    } else {
        s.parse::<u32>()
            .map_err(|_| Error::Parse(format!("invalid number '{}'", s)))
    }
}
fn parse_i32_auto(s: &str) -> Result<i32> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        i32::from_str_radix(hex, 16).map_err(|_| Error::Parse(format!("invalid number '{}'", s)))
    } else {
        s.parse::<i32>()
            .map_err(|_| Error::Parse(format!("invalid number '{}'", s)))
    }
}
fn parse_i64_auto(s: &str) -> Result<i64> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).map_err(|_| Error::Parse(format!("invalid number '{}'", s)))
    } else {
        s.parse::<i64>()
            .map_err(|_| Error::Parse(format!("invalid number '{}'", s)))
    }
}

pub struct CcdReader {
    img: File,
    sub: Option<File>,
    ranges: Vec<TrackRange>,
    meta: ImageMetadata,
}

impl CcdReader {
    pub fn open(path: &Path) -> Result<Self> {
        let ccd_path = if path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("ccd"))
        {
            path.to_path_buf()
        } else {
            path.with_extension("ccd")
        };
        let text = std::fs::read_to_string(&ccd_path).map_err(Error::Io)?;
        let sheet = parse_ccd(&text)?;
        if sheet.entries.is_empty() {
            return Err(Error::Invalid("CCD has no [Entry N] sections".into()));
        }

        let base = ccd_path.parent().unwrap_or_else(|| Path::new("."));
        let img_path = find_sibling(base, &ccd_path, "img").ok_or_else(|| {
            Error::Invalid(format!(
                "cannot find .img companion for {}",
                ccd_path.display()
            ))
        })?;
        let mut img = File::open(&img_path)
            .map_err(|e| Error::Invalid(format!("cannot open {}: {}", img_path.display(), e)))?;
        let img_size = img.metadata()?.len();
        let sector_size = infer_sector_size(&mut img, img_size)?;
        let main_size = if sector_size == 2448 {
            2352
        } else {
            sector_size
        };
        let interleaved_sub = sector_size == 2448;

        // Group by session and sort: 0xA0, 0xA1, 0xA2, then tracks.
        let mut sessions: BTreeMap<u8, Vec<&CcdEntry>> = BTreeMap::new();
        for e in &sheet.entries {
            sessions.entry(e.session).or_default().push(e);
        }

        let mut session_groups: Vec<Session> = Vec::new();
        let mut ranges = Vec::new();
        let mut running_lba = 0u32;
        let mut warnings = Vec::new();
        let mut session_count = 0usize;
        let global_img_base = sheet
            .entries
            .iter()
            .filter(|e| (1..=99).contains(&e.point))
            .map(|e| track_index0(e, &sheet))
            .min()
            .unwrap_or(0);

        for (session_no, mut entries) in sessions {
            session_count += 1;
            let mut session_tracks = Vec::new();
            entries.sort_by_key(|e| entry_order(e.point));
            let leadout = entries.iter().find(|e| e.point == 0xA2).copied();
            let track_entries: Vec<&CcdEntry> = entries
                .iter()
                .copied()
                .filter(|e| (1..=99).contains(&e.point))
                .collect();
            if track_entries.is_empty() {
                continue;
            }
            let img_base = global_img_base;

            for (i, e) in track_entries.iter().enumerate() {
                let ts = sheet.tracks.get(&e.point).cloned().unwrap_or_default();
                let index1 = track_index1(e, &ts);
                let index0 = track_index0(e, &sheet);
                let pregap = index1.saturating_sub(index0);
                let next_index = if let Some(next) = track_entries.get(i + 1) {
                    track_index0(next, &sheet)
                } else if let Some(lo) = leadout.and_then(|e| e.plba.or(Some(e.alba as i64))) {
                    u32::try_from(lo).unwrap_or(img_sectors(img_size, main_size))
                } else {
                    img_sectors(img_size, main_size)
                };
                let length = next_index.saturating_sub(index1);
                let file_start = index0.max(img_base);
                let file_offset = (file_start - img_base) as u64 * main_size as u64;
                let fallback = fallback_mode(e.control, ts.mode);
                let track_mode = if matches!(sector_size, 2352 | 2448) && ts.mode == Some(2) {
                    // CCD's MODE=2 covers both Form 1 and Form 2; keep the
                    // track as mixed Mode 2 so per-sector verification and
                    // extraction can inspect the subheader.
                    TrackMode::Mode2
                } else {
                    peek_sector_mode(&mut img, file_offset, sector_size, fallback)?
                };

                let start_lba = running_lba;
                let data_start = start_lba + pregap;
                ranges.push(TrackRange {
                    start_lba,
                    end_lba: data_start + length,
                    data_start_lba: start_lba, // INDEX 00 bytes are in the .img
                    data_end_lba: data_start + length,
                    file_index: 0,
                    file_offset_bytes: file_offset,
                    sector_size: main_size,
                    track_mode,
                    interleaved_sub,
                });
                let mut track =
                    Track::new(e.point, track_mode, start_lba, pregap, length, main_size);
                track.pregap_is_data = true;
                track.control = if e.control != 0 {
                    e.control & 0x0F
                } else {
                    ts.flags | track_mode.default_control()
                };
                track.isrc = ts.isrc.clone();
                session_tracks.push(track);
                running_lba = data_start + length;
            }

            let _ = leadout;
            if session_no > 1 {
                warnings.push(format!(
                    "CCD session {} tracks were concatenated without inter-session gaps",
                    session_no
                ));
            }
            if !session_tracks.is_empty() {
                session_groups.push(Session {
                    number: session_no,
                    tracks: session_tracks,
                    catalog: sheet.catalog.clone(),
                });
            }
        }

        let sub_path = find_sibling(base, &ccd_path, "sub");
        let mut meta = ImageMetadata {
            source_format: "ccd".into(),
            sessions: session_groups,
            total_sectors: running_lba,
            files: vec![ccd_path, img_path],
            subchannel_present: interleaved_sub,
            media_dvd: false,
            warnings,
        };
        let sub = if !interleaved_sub {
            if let Some(p) = sub_path {
                let f = File::open(&p)?;
                let sub_size = f.metadata()?.len();
                let expected = running_lba as u64 * SUBCHANNEL_SECTOR_SIZE as u64;
                if sub_size == expected {
                    meta.files.push(p);
                    meta.subchannel_present = true;
                    Some(f)
                } else {
                    meta.add_warning(format!(
                        "ignoring {}: size {} does not match {} sectors",
                        p.display(),
                        sub_size,
                        running_lba
                    ));
                    None
                }
            } else {
                None
            }
        } else {
            meta.add_warning("CCD .img contains interleaved 96-byte subchannel data");
            None
        };
        if sheet.data_tracks_scrambled {
            meta.add_warning(
                "CCD declares DataTracksScrambled=1; data sectors are NOT descrambled",
            );
        }
        if sheet.sessions_declared > 1 {
            meta.add_warning(format!(
                "CCD declares {} sessions; only sequential track layout is reconstructed",
                sheet.sessions_declared
            ));
        }
        if session_count > 1 {
            meta.add_warning("CCD multi-session gaps may be missing");
        }

        Ok(Self {
            img,
            sub,
            ranges,
            meta,
        })
    }
}

fn entry_order(point: u8) -> u16 {
    match point {
        0xA0 => 0,
        0xA1 => 1,
        0xA2 => 2,
        p if (1..=99).contains(&p) => 3 + p as u16,
        _ => 1000 + point as u16,
    }
}

fn track_index0(e: &CcdEntry, sheet: &CcdSheet) -> u32 {
    let ts = sheet.tracks.get(&e.point);
    ts.and_then(|t| t.index0)
        .or_else(|| ts.and_then(|t| t.index1))
        .or_else(|| e.plba.and_then(|v| u32::try_from(v).ok()))
        .unwrap_or(0)
}

fn track_index1(e: &CcdEntry, ts: &CcdTrackSection) -> u32 {
    ts.index1
        .or_else(|| e.plba.and_then(|v| u32::try_from(v).ok()))
        .or_else(|| u32::try_from(e.alba).ok())
        .unwrap_or(0)
}

fn fallback_mode(control: u8, ccd_mode: Option<u8>) -> TrackMode {
    if control & 0x04 == 0 && control != 0 {
        return TrackMode::Audio;
    }
    match ccd_mode {
        Some(1) => TrackMode::Mode1,
        Some(2) => TrackMode::Mode2Form1,
        Some(0) => TrackMode::Audio,
        _ => {
            if control & 0x04 == 0 {
                TrackMode::Audio
            } else {
                TrackMode::Mode1
            }
        }
    }
}

fn img_sectors(img_size: u64, sector_size: u32) -> u32 {
    if sector_size == 0 {
        0
    } else {
        (img_size / sector_size as u64) as u32
    }
}

fn infer_sector_size(img: &mut File, file_size: u64) -> Result<u32> {
    let saved = img.stream_position()?;
    let mut head = [0u8; 12];
    img.seek(SeekFrom::Start(0))?;
    let has_sync = img.read_exact(&mut head).is_ok()
        && head
            == [
                0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00,
            ];
    let _ = img.seek(SeekFrom::Start(saved));
    if has_sync {
        if file_size.is_multiple_of(2448) && !file_size.is_multiple_of(2352) {
            return Ok(2448);
        }
        return Ok(SECTOR_RAW_SIZE_U32);
    }
    if file_size.is_multiple_of(SECTOR_USER_SIZE as u64) {
        Ok(SECTOR_USER_SIZE_U32)
    } else if file_size.is_multiple_of(2352) {
        Ok(SECTOR_RAW_SIZE_U32)
    } else if file_size.is_multiple_of(2448) {
        Ok(2448)
    } else {
        Err(Error::Invalid(
            "cannot determine CCD .img sector size (not 2048, 2352, or 2448)".into(),
        ))
    }
}

fn find_sibling(base: &Path, ccd_path: &Path, ext: &str) -> Option<PathBuf> {
    let direct = ccd_path.with_extension(ext);
    if direct.exists() {
        return Some(direct);
    }
    let stem = ccd_path.file_stem().and_then(|s| s.to_str())?;
    let entries = std::fs::read_dir(base).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file()
            && p.file_stem().and_then(|s| s.to_str()) == Some(stem)
            && p.extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        {
            return Some(p);
        }
    }
    None
}

impl ImageReader for CcdReader {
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
            read_sector_from_range(&mut self.img, &range, cur, s)?;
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
        if let Some(sub) = self.sub.as_mut() {
            sub.seek(SeekFrom::Start(lba as u64 * SUBCHANNEL_SECTOR_SIZE as u64))?;
            for s in buf.iter_mut().take(n) {
                sub.read_exact(&mut s.bytes)?;
            }
            return Ok(n);
        }
        for (i, s) in buf.iter_mut().enumerate().take(n) {
            let cur = lba + i as u32;
            let range = find_range(&self.ranges, cur)
                .copied()
                .ok_or_else(|| Error::Invalid(format!("LBA {} outside any track", cur)))?;
            read_subchannel_from_range(&mut self.img, &range, cur, s)?;
        }
        Ok(n)
    }
}
