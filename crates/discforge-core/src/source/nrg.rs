//! Nero (`.nrg`) reader.
//!
//! NRG is a footer-terminated IFF-like container. Disc data starts at byte 0;
//! the last 12 bytes (`NER5`) or 8 bytes (`NERO`) hold the absolute
//! big-endian offset of the chunk chain. DAO images use CUEX + DAOX (or
//! CUES + DAOI in v1); TAO images use ETN2/ETNF. DAOX/ETN offsets are
//! absolute file offsets. Nero DAO images include a 150-sector lead-in at the
//! start of the file; CUEX's lead-in entry (`track 0, index 0, LBA -150`)
//! identifies it. We strip that lead-in so internal LBA 0 is the program area.

use crate::error::{Error, Result};
use crate::image::{ImageMetadata, Sector, Session, SubchannelSector, Track, TrackMode};
use crate::source::{
    ImageReader, TrackRange, find_range, read_sector_from_range, read_subchannel_from_range,
};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Debug, Clone, Copy)]
struct CueEntry {
    index: u8,
    lba: i32,
}

#[derive(Debug)]
struct CueChunk {
    entries: Vec<CueEntry>,
}

#[derive(Debug)]
struct DaoTrack {
    index0: u64,
    index1: u64,
    index2: u64,
    sector_size: u32,
    mode_code: u8,
    isrc: Option<String>,
}

#[derive(Debug)]
struct DaoChunk {
    first_track: u8,
    mcn: Option<String>,
    tracks: Vec<DaoTrack>,
}

#[derive(Debug)]
struct EtnTrack {
    offset: u64,
    length_bytes: u64,
    mode_code: u8,
    start_lba: u32,
}

#[derive(Debug)]
struct EtnChunk {
    tracks: Vec<EtnTrack>,
}

#[derive(Debug, Clone, Copy)]
struct DecodedMode {
    mode: TrackMode,
    main_size: u32,
    interleaved_sub: bool,
}

pub struct NrgReader {
    file: File,
    ranges: Vec<TrackRange>,
    meta: ImageMetadata,
}

impl NrgReader {
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = File::open(path)?;
        let file_size = file.metadata()?.len();
        if file_size < 8 {
            return Err(Error::Invalid("NRG file too small".into()));
        }

        let (chunks_start, chunk_end) = footer(&mut file, file_size)?;
        let chunks = read_chunks(&mut file, chunks_start, chunk_end)?;

        let mut cue_chunks: Vec<CueChunk> = Vec::new();
        let mut dao_chunks: Vec<DaoChunk> = Vec::new();
        let mut etn_chunks: Vec<EtnChunk> = Vec::new();
        let mut warnings = Vec::new();
        let mut mtyp = None;

        for (id, data) in &chunks {
            match id.as_slice() {
                b"CUEX" => cue_chunks.push(parse_cue(data, true)?),
                b"CUES" => cue_chunks.push(parse_cue(data, false)?),
                b"DAOX" => dao_chunks.push(parse_dao(data, 8)?),
                b"DAOI" => dao_chunks.push(parse_dao(data, 4)?),
                b"ETN2" => etn_chunks.push(parse_etn(data, 8)?),
                b"ETNF" => etn_chunks.push(parse_etn(data, 4)?),
                b"MTYP" if data.len() >= 4 => {
                    mtyp = Some(u32::from_be_bytes([data[0], data[1], data[2], data[3]]));
                }
                _ => {}
            }
        }

        if dao_chunks.is_empty() && etn_chunks.is_empty() {
            return Err(Error::Unsupported(
                "NRG has no DAOX/DAOI or ETN2/ETNF track information".into(),
            ));
        }
        if !dao_chunks.is_empty() && !etn_chunks.is_empty() {
            warnings.push("NRG contains both DAO and TAO track chunks; using DAO chunks".into());
        }

        let sessions = dao_chunks.len().max(etn_chunks.len());
        let mut tracks = Vec::new();
        let mut session_groups: Vec<Session> = Vec::new();
        let mut ranges = Vec::new();
        let mut running_lba = 0u32;
        let mut subchannel_present = false;

        for s in 0..sessions {
            let cue = cue_chunks.get(s);
            let mut session_tracks: Vec<Track> = Vec::new();
            let mut session_catalog: Option<String> = None;
            if let Some(dao) = dao_chunks.get(s) {
                session_catalog = dao.mcn.clone();
                let lead_in = lead_in_bytes(cue, dao);
                for (i, t) in dao.tracks.iter().enumerate() {
                    let decoded = decode_mode(t.mode_code).ok_or_else(|| {
                        Error::Unsupported(format!(
                            "NRG DAO track has unknown mode code 0x{:02x}",
                            t.mode_code
                        ))
                    })?;
                    let file_stride =
                        decoded.main_size as u64 + if decoded.interleaved_sub { 96 } else { 0 };
                    let file_sector_size = if t.sector_size != 0 {
                        t.sector_size
                    } else {
                        file_stride as u32
                    };
                    if file_sector_size
                        != decoded.main_size + if decoded.interleaved_sub { 96 } else { 0 }
                    {
                        warnings.push(format!(
                            "NRG DAO track mode 0x{:02x} expects {} bytes/sector but header says {}",
                            t.mode_code,
                            decoded.main_size + if decoded.interleaved_sub { 96 } else { 0 },
                            file_sector_size
                        ));
                    }
                    // Keep the file offsets absolute; clamp the program range
                    // to the end of the lead-in so internal LBA 0 is the first
                    // program-area sector.
                    let idx0 = t.index0.max(lead_in);
                    let idx1 = t.index1.max(lead_in);
                    let idx2 = t.index2.max(idx1);
                    if idx2 < idx1 {
                        return Err(Error::Invalid(format!(
                            "NRG DAO track {} end offset is before its start",
                            dao.first_track + i as u8
                        )));
                    }
                    let pregap = ((idx1 - idx0.min(idx1)) / file_stride) as u32;
                    let length = ((idx2 - idx1) / file_stride) as u32;
                    let start_lba = running_lba;
                    let data_start = start_lba + pregap;
                    ranges.push(TrackRange {
                        start_lba,
                        end_lba: data_start + length,
                        data_start_lba: start_lba, // DAO pregap bytes are in the file
                        data_end_lba: data_start + length,
                        file_index: 0,
                        file_offset_bytes: idx0,
                        sector_size: decoded.main_size,
                        track_mode: decoded.mode,
                        interleaved_sub: decoded.interleaved_sub,
                    });
                    let mut track = Track::new(
                        dao.first_track + i as u8,
                        decoded.mode,
                        start_lba,
                        pregap,
                        length,
                        decoded.main_size,
                    );
                    track.pregap_is_data = true;
                    track.isrc = t.isrc.clone();
                    track.control = decoded.mode.default_control();
                    session_tracks.push(track.clone());
                    tracks.push(track);
                    running_lba = data_start + length;
                    subchannel_present |= decoded.interleaved_sub;
                }
            } else if let Some(etn) = etn_chunks.get(s) {
                for (i, t) in etn.tracks.iter().enumerate() {
                    let decoded = decode_mode(t.mode_code).ok_or_else(|| {
                        Error::Unsupported(format!(
                            "NRG ETN track has unknown mode code 0x{:02x}",
                            t.mode_code
                        ))
                    })?;
                    let file_stride =
                        decoded.main_size as u64 + if decoded.interleaved_sub { 96 } else { 0 };
                    let length = (t.length_bytes / file_stride) as u32;
                    let declared_start = t.start_lba.max(running_lba);
                    let pregap = declared_start - running_lba;
                    let start_lba = running_lba;
                    let data_start = start_lba + pregap;
                    ranges.push(TrackRange {
                        start_lba,
                        end_lba: data_start + length,
                        data_start_lba: data_start,
                        data_end_lba: data_start + length,
                        file_index: 0,
                        file_offset_bytes: t.offset,
                        sector_size: decoded.main_size,
                        track_mode: decoded.mode,
                        interleaved_sub: decoded.interleaved_sub,
                    });
                    let mut track = Track::new(
                        (i + 1) as u8,
                        decoded.mode,
                        start_lba,
                        pregap,
                        length,
                        decoded.main_size,
                    );
                    track.pregap_is_data = false;
                    track.control = decoded.mode.default_control();
                    session_tracks.push(track.clone());
                    tracks.push(track);
                    running_lba = data_start + length;
                    subchannel_present |= decoded.interleaved_sub;
                }
            }
            if !session_tracks.is_empty() {
                session_groups.push(Session {
                    number: (s + 1) as u8,
                    tracks: session_tracks,
                    catalog: session_catalog,
                });
            }
        }

        if tracks.is_empty() {
            return Err(Error::Unsupported(
                "NRG contains no usable track entries".into(),
            ));
        }
        if sessions > 1 {
            warnings.push(format!(
                "NRG has {} sessions; tracks were concatenated without inter-session gaps",
                sessions
            ));
        }
        if let Some(mtyp) = mtyp
            && mtyp & 0x0000_0001 == 0
        {
            warnings.push(format!(
                "NRG MTYP=0x{:08x} is not a CD-ROM medium; treating as CD",
                mtyp
            ));
        }

        let mut meta = ImageMetadata {
            source_format: "nrg".into(),
            sessions: session_groups,
            total_sectors: running_lba,
            files: vec![path.to_path_buf()],
            subchannel_present,
            media_dvd: false,
            warnings,
        };
        if subchannel_present {
            meta.add_warning("NRG tracks use interleaved 96-byte subchannel data");
        }

        Ok(Self { file, ranges, meta })
    }
}

fn footer(file: &mut File, file_size: u64) -> Result<(u64, u64)> {
    if file_size >= 12 {
        file.seek(SeekFrom::End(-12))?;
        let mut magic = [0u8; 4];
        file.read_exact(&mut magic)?;
        if &magic == b"NER5" {
            let mut buf = [0u8; 8];
            file.read_exact(&mut buf)?;
            let off = u64::from_be_bytes(buf);
            if off >= file_size {
                return Err(Error::Invalid(
                    "NRG chunk offset is beyond end of file".into(),
                ));
            }
            return Ok((off, file_size - 12));
        }
    }
    if file_size >= 8 {
        file.seek(SeekFrom::End(-8))?;
        let mut magic = [0u8; 4];
        file.read_exact(&mut magic)?;
        if &magic == b"NERO" {
            let mut buf = [0u8; 4];
            file.read_exact(&mut buf)?;
            let off = u32::from_be_bytes(buf) as u64;
            if off >= file_size {
                return Err(Error::Invalid(
                    "NRG chunk offset is beyond end of file".into(),
                ));
            }
            return Ok((off, file_size - 8));
        }
    }
    Err(Error::Invalid(
        "not an NRG file (no NERO/NER5 footer)".into(),
    ))
}

fn read_chunks(file: &mut File, start: u64, end: u64) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    const MAX_CHUNK: u32 = 16 * 1024 * 1024;
    let mut out = Vec::new();
    let mut pos = start;
    file.seek(SeekFrom::Start(start))?;
    while pos + 8 <= end {
        let mut header = [0u8; 8];
        file.read_exact(&mut header)?;
        let id = header[0..4].to_vec();
        let size = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
        pos += 8;
        if id == b"END!" {
            break;
        }
        if size > MAX_CHUNK {
            return Err(Error::Invalid(format!(
                "NRG chunk '{}' size {} exceeds sanity limit",
                String::from_utf8_lossy(&id),
                size
            )));
        }
        if pos + size as u64 > end {
            return Err(Error::Invalid(format!(
                "NRG chunk '{}' extends past the chunk chain",
                String::from_utf8_lossy(&id)
            )));
        }
        let mut data = vec![0u8; size as usize];
        file.read_exact(&mut data)?;
        pos += size as u64;
        out.push((id, data));
    }
    Ok(out)
}

fn parse_cue(data: &[u8], bcd: bool) -> Result<CueChunk> {
    let mut entries = Vec::new();
    for chunk in data.as_chunks::<8>().0 {
        let index = if bcd { bcd_to_u8(chunk[2]) } else { chunk[2] };
        let lba = i32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        entries.push(CueEntry { index, lba });
    }
    Ok(CueChunk { entries })
}

fn bcd_to_u8(v: u8) -> u8 {
    if v == 0xAA {
        return v;
    }
    ((v >> 4) * 10) + (v & 0x0F)
}

fn parse_dao(data: &[u8], offset_size: usize) -> Result<DaoChunk> {
    if data.len() < 22 {
        return Err(Error::Invalid("NRG DAO chunk is too small".into()));
    }
    let first_track = data[20];
    let mcn_end = data[4..17].iter().position(|&b| b == 0).unwrap_or(13);
    let mcn = if mcn_end > 0 {
        Some(String::from_utf8_lossy(&data[4..4 + mcn_end]).into_owned())
    } else {
        None
    };
    let entry_size = 18 + offset_size * 3;
    let mut tracks = Vec::new();
    for entry in data[22..].chunks_exact(entry_size) {
        let sector_size = u16::from_be_bytes([entry[12], entry[13]]) as u32;
        let mode_code = entry[14];
        let read_off = |pos: usize| -> u64 {
            if offset_size == 8 {
                u64::from_be_bytes([
                    entry[pos],
                    entry[pos + 1],
                    entry[pos + 2],
                    entry[pos + 3],
                    entry[pos + 4],
                    entry[pos + 5],
                    entry[pos + 6],
                    entry[pos + 7],
                ])
            } else {
                u32::from_be_bytes([entry[pos], entry[pos + 1], entry[pos + 2], entry[pos + 3]])
                    as u64
            }
        };
        let index0 = read_off(18);
        let index1 = read_off(18 + offset_size);
        let index2 = read_off(18 + 2 * offset_size);
        let isrc = isrc_string(&entry[0..12]);
        tracks.push(DaoTrack {
            index0,
            index1,
            index2,
            sector_size,
            mode_code,
            isrc,
        });
    }
    Ok(DaoChunk {
        first_track,
        mcn,
        tracks,
    })
}

fn parse_etn(data: &[u8], offset_size: usize) -> Result<EtnChunk> {
    let entry_size = offset_size * 2 + 12 + if offset_size == 8 { 4 } else { 0 };
    let mut tracks = Vec::new();
    for entry in data.chunks_exact(entry_size) {
        let read_off = |pos: usize| -> u64 {
            if offset_size == 8 {
                u64::from_be_bytes([
                    entry[pos],
                    entry[pos + 1],
                    entry[pos + 2],
                    entry[pos + 3],
                    entry[pos + 4],
                    entry[pos + 5],
                    entry[pos + 6],
                    entry[pos + 7],
                ])
            } else {
                u32::from_be_bytes([entry[pos], entry[pos + 1], entry[pos + 2], entry[pos + 3]])
                    as u64
            }
        };
        let offset = read_off(0);
        let length_bytes = read_off(offset_size);
        let mode = u32::from_be_bytes([
            entry[2 * offset_size],
            entry[2 * offset_size + 1],
            entry[2 * offset_size + 2],
            entry[2 * offset_size + 3],
        ]);
        let start_lba = u32::from_be_bytes([
            entry[2 * offset_size + 4],
            entry[2 * offset_size + 5],
            entry[2 * offset_size + 6],
            entry[2 * offset_size + 7],
        ]);
        tracks.push(EtnTrack {
            offset,
            length_bytes,
            mode_code: (mode & 0xFF) as u8,
            start_lba,
        });
    }
    Ok(EtnChunk { tracks })
}

fn isrc_string(raw: &[u8]) -> Option<String> {
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    if end == 0 {
        return None;
    }
    let s: String = raw[..end]
        .iter()
        .filter(|b| b.is_ascii_graphic())
        .map(|&b| b as char)
        .collect();
    if s.is_empty() { None } else { Some(s) }
}

fn decode_mode(code: u8) -> Option<DecodedMode> {
    let (mode, main_size, sub) = match code {
        0x00 => (TrackMode::Mode1, 2048, false),
        0x02 => (TrackMode::Mode2Form1, 2048, false),
        0x03 => (TrackMode::Mode2Form2, 2336, false),
        0x05 => (TrackMode::Mode1, 2352, false),
        0x06 => (TrackMode::Mode2, 2352, false),
        0x07 | 0x08 => (TrackMode::Audio, 2352, false),
        0x0F => (TrackMode::Mode1, 2352, true),
        0x10 => (TrackMode::Audio, 2352, true),
        0x11 => (TrackMode::Mode2, 2352, true),
        _ => return None,
    };
    Some(DecodedMode {
        mode,
        main_size,
        interleaved_sub: sub,
    })
}

fn lead_in_bytes(cue: Option<&CueChunk>, dao: &DaoChunk) -> u64 {
    // Some writers (e.g. cyanrip) put the negative index-0 entry on track 1
    // instead of a separate track-0 lead-in entry; accept either.
    let sector_size = dao
        .tracks
        .first()
        .map_or(2352, |t| t.sector_size.max(1) as u64);
    if let Some(cue) = cue
        && let Some(e) = cue.entries.iter().find(|e| e.index == 0 && e.lba < 0)
    {
        return (-e.lba) as u64 * sector_size;
    }
    0
}

impl ImageReader for NrgReader {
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
            read_sector_from_range(&mut self.file, &range, cur, s)?;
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
            read_subchannel_from_range(&mut self.file, &range, cur, s)?;
        }
        Ok(n)
    }
}
