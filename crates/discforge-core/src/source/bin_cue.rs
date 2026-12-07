//! BIN/CUE reader: CUE parser plus sector normalization.
//!
//! CUE MSF values are validated (seconds 0..=59, frames 0..=74). In a
//! single-FILE CUE the values are usually absolute disc positions
//! (`00:02:00` = LBA 0); some tools emit file-local values instead. We detect
//! the convention from the first track's `INDEX 01`: `>= 150` is treated as
//! absolute, otherwise file-local. Multi-FILE CUEs are always file-local.
//!
//! Supported track modes: AUDIO, CDG, MODE1/2048, MODE1/2352, MODE2/2048,
//! MODE2/2336, MODE2/2352, CDI/2352, CDI/2336. Unsupported modes fail with a
//! clear error. PREGAP/POSTGAP are supported; PREGAP sectors are synthesized.

use crate::error::{Error, Result};
use crate::image::{
    ImageMetadata, SECTOR_MODE2_FORM2_SIZE_U32, SECTOR_RAW_SIZE, SECTOR_RAW_SIZE_U32,
    SECTOR_USER_SIZE, SECTOR_USER_SIZE_U32, SUBCHANNEL_SECTOR_SIZE, Sector, Session,
    SubchannelSector, Track, TrackMode,
};
use crate::source::{
    ImageReader, TrackRange, find_range, read_sector_from_range, read_subchannel_from_range,
};
use crate::util::msf::parse_msf_raw;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CueEncoding {
    #[default]
    Auto,
    Utf8,
    ShiftJis,
    Windows1252,
    Windows1251,
    Cp949,
}

impl CueEncoding {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().replace('_', "-").as_str() {
            "auto" => Some(Self::Auto),
            "utf8" | "utf-8" => Some(Self::Utf8),
            "sjis" | "shift-jis" | "shiftjis" | "cp932" => Some(Self::ShiftJis),
            "cp1252" | "windows-1252" | "latin1" | "latin-1" => Some(Self::Windows1252),
            "cp1251" | "windows-1251" => Some(Self::Windows1251),
            "cp949" | "euc-kr" | "euckr" => Some(Self::Cp949),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Utf8 => "UTF-8",
            Self::ShiftJis => "Shift-JIS",
            Self::Windows1252 => "Windows-1252",
            Self::Windows1251 => "Windows-1251",
            Self::Cp949 => "CP949",
        }
    }
}

fn decode_cue(bytes: &[u8], encoding: CueEncoding, warnings: &mut Vec<String>) -> Result<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8(rest.to_vec())
            .map_err(|_| Error::Parse("CUE has a UTF-8 BOM but is not valid UTF-8".into()));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let (text, _, had_errors) = encoding_rs::UTF_16LE.decode(rest);
        if had_errors {
            warnings.push("CUE UTF-16LE text contains invalid code units".into());
        }
        return Ok(text.into_owned());
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let (text, _, had_errors) = encoding_rs::UTF_16BE.decode(rest);
        if had_errors {
            warnings.push("CUE UTF-16BE text contains invalid code units".into());
        }
        return Ok(text.into_owned());
    }

    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok(text.to_string());
    }

    let (encoding, label): (_, &str) = match encoding {
        CueEncoding::Utf8 => {
            return Err(Error::Parse("CUE is not valid UTF-8".into()));
        }
        CueEncoding::ShiftJis => (encoding_rs::SHIFT_JIS, "Shift-JIS"),
        CueEncoding::Windows1252 => (encoding_rs::WINDOWS_1252, "Windows-1252"),
        CueEncoding::Windows1251 => (encoding_rs::WINDOWS_1251, "Windows-1251"),
        CueEncoding::Cp949 => (encoding_rs::EUC_KR, "CP949"),
        CueEncoding::Auto => {
            for (enc, name) in [
                (encoding_rs::SHIFT_JIS, "Shift-JIS"),
                (encoding_rs::WINDOWS_1252, "Windows-1252"),
                (encoding_rs::WINDOWS_1251, "Windows-1251"),
                (encoding_rs::EUC_KR, "CP949"),
            ] {
                let (text, _, had_errors) = enc.decode(bytes);
                if !had_errors {
                    warnings.push(format!(
                        "CUE encoding guessed as {}; pass --cue-encoding to override",
                        name
                    ));
                    return Ok(text.into_owned());
                }
            }
            warnings.push("CUE has undecodable bytes; falling back to Windows-1252".into());
            (encoding_rs::WINDOWS_1252, "Windows-1252")
        }
    };
    let (text, _, had_errors) = encoding.decode(bytes);
    if had_errors {
        warnings.push(format!(
            "CUE {} decoding produced replacement characters",
            label
        ));
    } else {
        warnings.push(format!(
            "CUE encoding read as {}; pass --cue-encoding to override",
            label
        ));
    }
    Ok(text.into_owned())
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CueFileType {
    Binary,
    Unsupported(String),
}

#[derive(Clone, Debug)]
struct CueTrack {
    number: u8,
    mode: TrackMode,
    file_sector_size: u32,
    indices: BTreeMap<u8, u32>,
    pregap: u32,
    postgap: u32,
    isrc: Option<String>,
    flags: u8,
}

#[derive(Clone, Debug)]
struct CueFile {
    name: String,
    file_type: CueFileType,
    tracks: Vec<CueTrack>,
}

#[derive(Clone, Debug, Default)]
struct CueSheet {
    catalog: Option<String>,
    files: Vec<CueFile>,
}

fn parse_cue(text: &str, warnings: &mut Vec<String>) -> Result<CueSheet> {
    let mut sheet = CueSheet::default();
    let mut unknown: Vec<String> = Vec::new();
    let mut current_file: Option<CueFile> = None;
    let mut current_track: Option<CueTrack> = None;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.to_ascii_uppercase().starts_with("REM") {
            if let Some(num) = line
                .get(3..)
                .map(str::trim)
                .and_then(|r| {
                    r.strip_prefix("SESSION")
                        .or_else(|| r.strip_prefix("session"))
                })
                .and_then(|r| r.trim().parse::<u32>().ok())
                && num > 1
            {
                return Err(Error::Unsupported(
                    "multi-session CUE sheets are not supported yet".into(),
                ));
            }
            continue;
        }
        let (kw, rest) = match line.split_once(char::is_whitespace) {
            Some((k, r)) => (k.to_ascii_uppercase(), r.trim()),
            None => continue,
        };
        match kw.as_str() {
            "FILE" => {
                finish_track(&mut current_track, &mut current_file)?;
                if let Some(f) = current_file.take() {
                    sheet.files.push(f);
                }
                let (name, ty) = parse_file(rest)?;
                let file_type = if ty.eq_ignore_ascii_case("BINARY") {
                    CueFileType::Binary
                } else {
                    CueFileType::Unsupported(ty.to_string())
                };
                current_file = Some(CueFile {
                    name,
                    file_type,
                    tracks: Vec::new(),
                });
            }
            "TRACK" => {
                finish_track(&mut current_track, &mut current_file)?;
                let _file = current_file
                    .as_mut()
                    .ok_or_else(|| Error::Parse("TRACK before FILE".into()))?;
                let mut it = rest.split_whitespace();
                let number: u8 = it
                    .next()
                    .ok_or_else(|| Error::Parse("TRACK missing number".into()))?
                    .parse()
                    .map_err(|_| Error::Parse("TRACK number invalid".into()))?;
                let mode_s = it
                    .next()
                    .ok_or_else(|| Error::Parse("TRACK missing mode".into()))?
                    .to_ascii_uppercase();
                let (mode, fss) = parse_mode(&mode_s)?;
                current_track = Some(CueTrack {
                    number,
                    mode,
                    file_sector_size: fss,
                    indices: BTreeMap::new(),
                    pregap: 0,
                    postgap: 0,
                    isrc: None,
                    flags: 0,
                });
            }
            "INDEX" => {
                let track = current_track
                    .as_mut()
                    .ok_or_else(|| Error::Parse("INDEX before TRACK".into()))?;
                let mut it = rest.split_whitespace();
                let idx: u8 = it
                    .next()
                    .ok_or_else(|| Error::Parse("INDEX missing number".into()))?
                    .parse()
                    .map_err(|_| Error::Parse("INDEX number invalid".into()))?;
                let time = it
                    .next()
                    .ok_or_else(|| Error::Parse("INDEX missing time".into()))?;
                let raw = parse_msf_raw(time)?;
                track.indices.insert(idx, raw);
            }
            "PREGAP" | "POSTGAP" => {
                let track = current_track
                    .as_mut()
                    .ok_or_else(|| Error::Parse(format!("{} before TRACK", kw)))?;
                let time = rest
                    .split_whitespace()
                    .next()
                    .ok_or_else(|| Error::Parse(format!("{} missing MM:SS:FF", kw)))?;
                let sectors = parse_msf_raw(time)?;
                if kw == "PREGAP" {
                    if track.pregap != 0 {
                        return Err(Error::Parse("duplicate PREGAP".into()));
                    }
                    track.pregap = sectors;
                } else {
                    if track.postgap != 0 {
                        return Err(Error::Parse("duplicate POSTGAP".into()));
                    }
                    track.postgap = sectors;
                }
            }
            "CATALOG" => {
                let v = rest.trim().trim_matches('"');
                if v.len() == 13 && v.bytes().all(|b| b.is_ascii_digit()) {
                    sheet.catalog = Some(v.to_string());
                } else if !v.is_empty() {
                    warnings.push(format!("ignoring invalid CATALOG '{}'", v));
                }
            }
            "ISRC" => {
                let track = current_track
                    .as_mut()
                    .ok_or_else(|| Error::Parse("ISRC before TRACK".into()))?;
                let v = rest.trim().trim_matches('"');
                if !v.is_empty() {
                    track.isrc = Some(v.to_string());
                }
            }
            "FLAGS" => {
                let track = current_track
                    .as_mut()
                    .ok_or_else(|| Error::Parse("FLAGS before TRACK".into()))?;
                track.flags |= parse_cue_flags(rest);
            }
            "TITLE" | "PERFORMER" | "SONGWRITER" | "CDTEXTFILE" | "ARRANGER" | "MESSAGE"
            | "DISC_ID" | "GENRE" | "UPC_EAN" => {}
            other => {
                if !unknown.iter().any(|u| u == other) {
                    unknown.push(other.to_string());
                }
            }
        }
    }
    finish_track(&mut current_track, &mut current_file)?;
    if let Some(f) = current_file.take() {
        sheet.files.push(f);
    }
    for u in unknown {
        warnings.push(format!("ignoring unknown CUE directive '{}'", u));
    }

    if sheet.files.is_empty() {
        return Err(Error::Parse("CUE has no FILE directive".into()));
    }
    let mut last_number = 0u8;
    for f in &sheet.files {
        if f.tracks.is_empty() {
            return Err(Error::Parse(format!("FILE \"{}\" has no TRACK", f.name)));
        }
        for t in &f.tracks {
            if t.number == 0 || t.number > 99 {
                return Err(Error::Parse(format!("invalid track number {}", t.number)));
            }
            if t.number <= last_number {
                return Err(Error::Parse(format!(
                    "track numbers are not increasing ({} after {})",
                    t.number, last_number
                )));
            }
            last_number = t.number;
            if !t.indices.contains_key(&1) {
                return Err(Error::Parse(format!("TRACK {} has no INDEX 01", t.number)));
            }
            if let (Some(i0), Some(i1)) = (t.indices.get(&0), t.indices.get(&1))
                && i0 > i1
            {
                return Err(Error::Parse(format!(
                    "TRACK {} INDEX 00 is after INDEX 01",
                    t.number
                )));
            }
            if t.pregap > 0 && t.indices.contains_key(&0) {
                return Err(Error::Parse(format!(
                    "TRACK {} mixes PREGAP with INDEX 00",
                    t.number
                )));
            }
        }
    }
    Ok(sheet)
}

fn finish_track(current: &mut Option<CueTrack>, file: &mut Option<CueFile>) -> Result<()> {
    if let Some(t) = current.take()
        && let Some(f) = file.as_mut()
    {
        f.tracks.push(t);
    }
    Ok(())
}

fn parse_file(rest: &str) -> Result<(String, String)> {
    if let Some(start) = rest.find('"') {
        let after = &rest[start + 1..];
        let end = after
            .find('"')
            .ok_or_else(|| Error::Parse("FILE missing closing quote".into()))?;
        let name = after[..end].to_string();
        let ty = rest[start + 1 + end + 1..].trim().to_string();
        if ty.is_empty() {
            return Err(Error::Parse("FILE missing type".into()));
        }
        Ok((name, ty))
    } else {
        let mut it = rest.split_whitespace();
        let name = it
            .next()
            .ok_or_else(|| Error::Parse("FILE missing name".into()))?
            .to_string();
        let ty = it.next().unwrap_or("BINARY").to_string();
        Ok((name, ty))
    }
}

fn parse_mode(mode: &str) -> Result<(TrackMode, u32)> {
    match mode {
        "AUDIO" => Ok((TrackMode::Audio, SECTOR_RAW_SIZE_U32)),
        "CDG" => Ok((TrackMode::Audio, 2448)),
        "MODE1/2048" => Ok((TrackMode::Mode1, SECTOR_USER_SIZE_U32)),
        "MODE1/2352" => Ok((TrackMode::Mode1, SECTOR_RAW_SIZE_U32)),
        "MODE2/2048" => Ok((TrackMode::Mode2Form1, SECTOR_USER_SIZE_U32)),
        "MODE2/2324" => Ok((TrackMode::Mode2Form2, SECTOR_MODE2_FORM2_SIZE_U32)),
        "MODE2/2336" => Ok((TrackMode::Mode2, 2336)),
        "MODE2/2352" => Ok((TrackMode::Mode2, SECTOR_RAW_SIZE_U32)),
        "CDI/2352" => Ok((TrackMode::Mode2, SECTOR_RAW_SIZE_U32)),
        "CDI/2336" => Ok((TrackMode::Mode2, 2336)),
        other => Err(Error::Unsupported(format!(
            "CUE mode '{}' not supported",
            other
        ))),
    }
}

fn parse_cue_flags(rest: &str) -> u8 {
    let mut flags = 0;
    for f in rest.split_whitespace() {
        match f.to_ascii_uppercase().as_str() {
            "DCP" => flags |= 0x02,
            "PRE" => flags |= 0x01,
            "4CH" => flags |= 0x08,
            _ => {}
        }
    }
    flags
}

pub struct BinCueReader {
    files: Vec<File>,
    sub_file: Option<File>,
    ranges: Vec<TrackRange>,
    meta: ImageMetadata,
}

impl BinCueReader {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with(path, CueEncoding::Auto)
    }

    pub fn open_with(path: &Path, encoding: CueEncoding) -> Result<Self> {
        let cue_path: PathBuf = if path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("cue"))
        {
            path.to_path_buf()
        } else {
            path.with_extension("cue")
        };
        if !cue_path.exists()
            && path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("bin"))
        {
            return Self::open_bare_bin(path);
        }
        let bytes = std::fs::read(&cue_path).map_err(Error::Io)?;
        let mut warnings = Vec::new();
        let text = decode_cue(&bytes, encoding, &mut warnings)?;
        let sheet = parse_cue(&text, &mut warnings)?;

        let base = cue_path.parent().unwrap_or_else(|| Path::new("."));
        let single_file = sheet.files.len() == 1;
        let mut files = Vec::with_capacity(sheet.files.len());
        let mut file_sizes = Vec::with_capacity(sheet.files.len());
        let mut file_paths = Vec::with_capacity(sheet.files.len());
        for f in &sheet.files {
            if let CueFileType::Unsupported(t) = &f.file_type {
                return Err(Error::Unsupported(format!(
                    "CUE FILE \"{}\" uses unsupported type '{}'; decode it to raw BINARY first",
                    f.name, t
                )));
            }
            let resolved = resolve_companion(base, &f.name, single_file).ok_or_else(|| {
                Error::Invalid(format!(
                    "cannot open {} (referenced by {})",
                    base.join(&f.name).display(),
                    cue_path.display()
                ))
            })?;
            let file = File::open(&resolved).map_err(|e| {
                Error::Invalid(format!("cannot open {}: {}", resolved.display(), e))
            })?;
            let size = file.metadata()?.len();
            files.push(file);
            file_sizes.push(size);
            file_paths.push(resolved);
        }

        let (mut meta, ranges) = build_layout(&sheet, &file_sizes, &file_paths, warnings)?;

        // Separate .sub companion for single-BIN BIN/CUE.
        let interleaved = meta
            .tracks()
            .any(|t| t.mode == TrackMode::Audio && t.file_sector_size == 2448);
        if !interleaved && let Some(first) = file_paths.first() {
            let sub_path = first.with_extension("sub");
            let sub_path = if sub_path.exists() {
                Some(sub_path)
            } else {
                find_sibling_ci(base, first, "sub")
            };
            if let Some(sub_path) = sub_path {
                let f = File::open(&sub_path)?;
                let sub_size = f.metadata()?.len();
                let expected = meta.total_sectors as u64 * SUBCHANNEL_SECTOR_SIZE as u64;
                if sub_size == expected {
                    meta.files.push(sub_path);
                    meta.subchannel_present = true;
                    return Ok(Self {
                        files,
                        sub_file: Some(f),
                        ranges,
                        meta,
                    });
                }
                meta.add_warning(format!(
                    "ignoring {}: size {} does not match {} sectors",
                    sub_path.display(),
                    sub_size,
                    meta.total_sectors
                ));
            }
        }
        if interleaved {
            meta.subchannel_present = true;
            meta.add_warning("CUE CDG tracks contain interleaved 96-byte subchannel data");
        }
        Ok(Self {
            files,
            sub_file: None,
            ranges,
            meta,
        })
    }

    fn open_bare_bin(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        if size == 0 {
            return Err(Error::Invalid("empty .bin file".into()));
        }
        let mut probe = [0u8; 24];
        let mut f = file.try_clone()?;
        f.seek(SeekFrom::Start(0))?;
        let head = f.read(&mut probe)?;
        let has_sync =
            head >= 12 && probe[0] == 0x00 && probe[1..11] == [0xFF; 10] && probe[11] == 0x00;
        let (fss, mode) = if has_sync {
            let mode = if head >= 24 && probe[15] == 0x02 {
                if probe[18] & 0x20 != 0 {
                    TrackMode::Mode2Form2
                } else {
                    TrackMode::Mode2Form1
                }
            } else {
                TrackMode::Mode1
            };
            if size.is_multiple_of(2448) && !size.is_multiple_of(2352) {
                (2448u32, mode)
            } else {
                (2352u32, mode)
            }
        } else if size.is_multiple_of(2048) {
            (2048u32, TrackMode::Mode1)
        } else if size.is_multiple_of(2336) {
            (2336u32, TrackMode::Mode2)
        } else {
            return Err(Error::Unsupported(
                ".bin has no CUE and its size/sync pattern does not identify a raw CD image".into(),
            ));
        };
        if !size.is_multiple_of(fss as u64) {
            return Err(Error::Invalid(format!(
                ".bin size {} is not a multiple of {} bytes",
                size, fss
            )));
        }
        let sectors = (size / fss as u64) as u32;
        let (main_size, interleaved) = if fss == 2448 {
            (2352, true)
        } else {
            (fss, false)
        };
        let mut track = Track::new(1, mode, 0, 0, sectors, fss);
        track.pregap_is_data = false;
        let ranges = vec![TrackRange {
            start_lba: 0,
            end_lba: sectors,
            data_start_lba: 0,
            data_end_lba: sectors,
            file_index: 0,
            file_offset_bytes: 0,
            sector_size: main_size,
            track_mode: mode,
            interleaved_sub: interleaved,
        }];
        let mut meta = ImageMetadata {
            source_format: "bin-cue".into(),
            sessions: vec![Session::new(vec![track])],
            total_sectors: sectors,
            files: vec![path.to_path_buf()],
            subchannel_present: interleaved,
            media_dvd: false,
            warnings: vec!["standalone .bin has no .cue; interpreted as a single track".into()],
        };
        let base = path.parent().unwrap_or_else(|| Path::new("."));
        let sub_path = path.with_extension("sub");
        let sub_path = if sub_path.exists() {
            Some(sub_path)
        } else {
            find_sibling_ci(base, path, "sub")
        };
        let sub_file = if !interleaved {
            if let Some(p) = sub_path {
                let f = File::open(&p)?;
                if f.metadata()?.len() == sectors as u64 * SUBCHANNEL_SECTOR_SIZE as u64 {
                    meta.files.push(p);
                    meta.subchannel_present = true;
                    Some(f)
                } else {
                    meta.add_warning(format!(
                        "ignoring {}: size does not match {} sectors",
                        p.display(),
                        sectors
                    ));
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        Ok(Self {
            files: vec![file],
            sub_file,
            ranges,
            meta,
        })
    }
}

fn build_layout(
    sheet: &CueSheet,
    file_sizes: &[u64],
    file_paths: &[PathBuf],
    mut warnings: Vec<String>,
) -> Result<(ImageMetadata, Vec<TrackRange>)> {
    let single_file = sheet.files.len() == 1;
    let origin = if single_file {
        let first = sheet.files[0]
            .tracks
            .first()
            .ok_or_else(|| Error::Parse("CUE has no tracks".into()))?;
        let idx01 = *first
            .indices
            .get(&1)
            .ok_or_else(|| Error::Parse(format!("TRACK {} has no INDEX 01", first.number)))?;
        let idx00 = first.indices.get(&0).copied();
        // A first INDEX 01 below 00:02:00 is file-local. So is a leading
        // INDEX 00 below 00:02:00 with a later INDEX 01: that is an embedded
        // pregap at the start of the BIN (cue2ccd/Redump style). Without
        // INDEX 00, 00:02:00 means the usual absolute convention where the
        // lead-in pregap is not stored in the file.
        if idx01 < 150 || idx00.is_some_and(|v| v < 150) {
            0
        } else {
            150
        }
    } else {
        0
    };

    let mut tracks = Vec::new();
    let mut ranges = Vec::new();
    let mut running_lba = 0u32;
    let mut subchannel = false;

    for (fi, file) in sheet.files.iter().enumerate() {
        if file.tracks.is_empty() {
            return Err(Error::Parse(format!("FILE \"{}\" has no TRACK", file.name)));
        }
        let size = file_sizes[fi];
        let mut cursor: u64 = 0;
        for (ti, t) in file.tracks.iter().enumerate() {
            let fss = t.file_sector_size;
            let (main_size, interleaved) = if fss == 2448 {
                (2352, true)
            } else {
                (fss, false)
            };
            let idx01_raw = *t
                .indices
                .get(&1)
                .ok_or_else(|| Error::Parse(format!("TRACK {} has no INDEX 01", t.number)))?;
            let idx00_raw = t.indices.get(&0).copied();
            let idx01 = if single_file {
                idx01_raw.saturating_sub(origin)
            } else {
                idx01_raw
            };
            let idx00 = idx00_raw.map(|v| {
                if single_file {
                    v.saturating_sub(origin)
                } else {
                    v
                }
            });
            let embedded = idx00.map(|i0| idx01.saturating_sub(i0)).unwrap_or(0);
            let pregap = if t.pregap > 0 { t.pregap } else { embedded };
            let pregap_in_file = t.pregap == 0 && embedded > 0;
            let file_offset = cursor;
            let pregap_bytes = if pregap_in_file {
                pregap as u64 * fss as u64
            } else {
                0
            };

            let next_start = if let Some(next) = file.tracks.get(ti + 1) {
                let n = next
                    .indices
                    .get(&0)
                    .or_else(|| next.indices.get(&1))
                    .copied()
                    .ok_or_else(|| Error::Parse(format!("TRACK {} has no INDEX", next.number)))?;
                Some(if single_file {
                    n.saturating_sub(origin)
                } else {
                    n
                })
            } else {
                None
            };
            let length = if let Some(next_start) = next_start {
                if next_start < idx01 {
                    return Err(Error::Parse(format!(
                        "TRACK {} ends after the next track begins",
                        t.number
                    )));
                }
                next_start - idx01
            } else {
                let remaining = size
                    .checked_sub(file_offset + pregap_bytes)
                    .ok_or_else(|| {
                        Error::Invalid(format!(
                            "TRACK {} starts past the end of FILE \"{}\"",
                            t.number, file.name
                        ))
                    })?;
                if !remaining.is_multiple_of(fss as u64) {
                    warnings.push(format!(
                        "FILE \"{}\" has {} trailing byte(s) after TRACK {}",
                        file.name,
                        remaining % fss as u64,
                        t.number
                    ));
                }
                (remaining / fss as u64) as u32
            };

            let track_bytes = length as u64 * fss as u64;
            if file_offset
                .saturating_add(pregap_bytes)
                .saturating_add(track_bytes)
                > size
            {
                return Err(Error::Invalid(format!(
                    "TRACK {} extends past the end of FILE \"{}\"",
                    t.number, file.name
                )));
            }

            let start_lba = running_lba;
            let data_start = start_lba + pregap;
            let data_end = data_start + length;
            let range_data_start = if pregap_in_file {
                start_lba
            } else {
                data_start
            };
            ranges.push(TrackRange {
                start_lba,
                end_lba: data_end + t.postgap,
                data_start_lba: range_data_start,
                data_end_lba: data_end,
                file_index: fi,
                file_offset_bytes: file_offset,
                sector_size: main_size,
                track_mode: t.mode,
                interleaved_sub: interleaved,
            });
            let mut track = Track::new(t.number, t.mode, start_lba, pregap, length, fss);
            track.postgap = t.postgap;
            track.pregap_is_data = pregap_in_file;
            track.control = t.flags | t.mode.default_control();
            track.isrc = t.isrc.clone();
            tracks.push(track);
            running_lba = data_end + t.postgap;
            cursor = file_offset + pregap_bytes + track_bytes;
            subchannel |= interleaved;
        }
        if cursor < size {
            warnings.push(format!(
                "FILE \"{}\" has {} trailing byte(s) after the last track",
                file.name,
                size - cursor
            ));
        }
    }

    let meta = ImageMetadata {
        source_format: "bin-cue".into(),
        sessions: vec![Session {
            number: 1,
            tracks,
            catalog: sheet.catalog.clone(),
        }],
        total_sectors: running_lba,
        files: file_paths.to_vec(),
        subchannel_present: subchannel,
        media_dvd: false,
        warnings,
    };
    Ok((meta, ranges))
}

fn resolve_companion(base: &Path, name: &str, single_file: bool) -> Option<PathBuf> {
    let exact = base.join(name);
    if exact.exists() {
        return Some(exact);
    }
    let entries: Vec<PathBuf> = std::fs::read_dir(base)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();

    let target_lower = name.to_lowercase();
    let ci: Vec<&PathBuf> = entries
        .iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.to_lowercase() == target_lower)
        })
        .collect();
    if ci.len() == 1 {
        return Some(ci[0].clone());
    }

    let target_pad = normalize_padding(name);
    let padded: Vec<&PathBuf> = entries
        .iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| normalize_padding(n) == target_pad)
        })
        .collect();
    if padded.len() == 1 && padded[0].file_name().and_then(|n| n.to_str()) != Some(name) {
        return Some(padded[0].clone());
    }

    let stem = Path::new(name).file_stem().and_then(|s| s.to_str())?;
    let candidates: Vec<&PathBuf> = entries
        .iter()
        .filter(|p| {
            p.file_stem().and_then(|s| s.to_str()) == Some(stem)
                && matches!(
                    p.extension().and_then(|s| s.to_str()).map(|s| s.to_lowercase()),
                    Some(ref e) if e == "bin" || e == "img" || e == "raw" || e == "wav"
                )
        })
        .collect();
    if candidates.len() == 1 {
        return Some(candidates[0].clone());
    }

    if single_file && !stem.is_empty() {
        let plausible: Vec<&PathBuf> = entries
            .iter()
            .filter(|p| {
                matches!(
                    p.extension().and_then(|s| s.to_str()).map(|s| s.to_lowercase()),
                    Some(ref e) if e == "bin" || e == "img" || e == "raw"
                )
            })
            .collect();
        if plausible.len() == 1 {
            return Some(plausible[0].clone());
        }
    }
    None
}

fn find_sibling_ci(base: &Path, source: &Path, ext: &str) -> Option<PathBuf> {
    let stem = source.file_stem()?.to_str()?;
    for entry in std::fs::read_dir(base).ok()?.flatten() {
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

fn normalize_padding(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut num_buf = String::new();
    let flush_num = |buf: &mut String, out: &mut String| {
        if buf.is_empty() {
            return;
        }
        if let Ok(n) = buf.parse::<u32>() {
            if n < 10 {
                out.push('0');
            }
            out.push_str(&n.to_string());
        } else {
            out.push_str(buf);
        }
        buf.clear();
    };
    for ch in name.chars() {
        if ch.is_ascii_digit() {
            num_buf.push(ch);
        } else {
            flush_num(&mut num_buf, &mut out);
            out.push(ch);
        }
    }
    flush_num(&mut num_buf, &mut out);
    out
}

impl ImageReader for BinCueReader {
    fn metadata(&self) -> &ImageMetadata {
        &self.meta
    }

    fn read_sectors(&mut self, lba: u32, buf: &mut [Sector]) -> Result<usize> {
        if lba >= self.meta.total_sectors {
            return Ok(0);
        }
        let mut read = 0usize;
        while read < buf.len() {
            let cur_lba = lba + read as u32;
            if cur_lba >= self.meta.total_sectors {
                break;
            }
            let range = self
                .ranges
                .iter()
                .find(|r| r.contains(cur_lba))
                .copied()
                .ok_or_else(|| Error::Invalid(format!("LBA {} outside any track", cur_lba)))?;
            let remaining_in_range = (range.end_lba - cur_lba) as usize;
            let to_read = (buf.len() - read).min(remaining_in_range);
            let file = &mut self.files[range.file_index];
            for (i, s) in buf[read..read + to_read].iter_mut().enumerate() {
                read_sector_from_range(file, &range, cur_lba + i as u32, s)?;
            }
            read += to_read;
        }
        Ok(read)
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
        if let Some(sub) = self.sub_file.as_mut() {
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
            let file = &mut self.files[range.file_index];
            read_subchannel_from_range(file, &range, cur, s)?;
        }
        Ok(n)
    }
}

// Keep these constants referenced so the on-disk size table is documented in
// one place even when the shared helper grows.
const _: (usize, usize, u32) = (
    SECTOR_RAW_SIZE,
    SECTOR_USER_SIZE,
    SECTOR_RAW_SIZE_U32 + SECTOR_USER_SIZE_U32,
);
