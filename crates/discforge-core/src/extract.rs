//! Track-level extraction. Writes raw 2352-byte sectors, cooked 2048-byte
//! user data, or WAV (for audio tracks).

use crate::error::{Error, Result};
use crate::image::{Sector, Track, TrackMode};
use crate::progress::{ProgressHandle, ProgressStage, ProgressUnit};
use crate::source::{self, CueEncoding};
use crate::util::wav::WavHeader;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct ExtractRequest {
    pub src: PathBuf,
    pub track: u8,
    pub output: PathBuf,
    pub raw: bool,
    pub cooked: bool,
    pub cue_encoding: CueEncoding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OutputMode {
    Raw,
    Cooked,
    Wav,
}

fn determine_output_mode(track: &Track, req: &ExtractRequest) -> Result<OutputMode> {
    if req.raw && req.cooked {
        return Err(Error::Invalid(
            "--raw and --cooked are mutually exclusive".into(),
        ));
    }
    if req.cooked {
        if track.mode == TrackMode::Audio {
            return Err(Error::Invalid(
                "--cooked cannot be used on an audio track".into(),
            ));
        }
        if track.mode.user_offset().is_none() {
            return Err(Error::Unsupported(format!(
                "cannot extract cooked data from {:?} track",
                track.mode
            )));
        }
        return Ok(OutputMode::Cooked);
    }
    if req.raw {
        return Ok(OutputMode::Raw);
    }
    // Default: WAV for audio, raw for data.
    Ok(match track.mode {
        TrackMode::Audio => OutputMode::Wav,
        _ => OutputMode::Raw,
    })
}

pub fn extract(req: &ExtractRequest, progress: &ProgressHandle) -> Result<()> {
    let mut src = source::open_with(&req.src, req.cue_encoding)?;
    let track = src
        .metadata()
        .tracks()
        .find(|t| t.number == req.track)
        .cloned()
        .ok_or_else(|| Error::Invalid(format!("track {} not found", req.track)))?;

    let mode = determine_output_mode(&track, req)?;
    let start = track.index01_lba();
    let end = start + track.length;

    let out_file = File::create(&req.output)?;
    let mut out = BufWriter::new(out_file);

    let data_size = (track.length as u64) * 2352;
    if mode == OutputMode::Wav {
        WavHeader::for_cdda(data_size).write(&mut out)?;
    }
    let total_bytes = if mode == OutputMode::Cooked {
        (track.length as u64) * 2048
    } else {
        data_size
    };
    progress.update(
        ProgressStage::Extracting,
        0,
        Some(total_bytes),
        ProgressUnit::Bytes,
    );

    let mut buf = vec![Sector::default(); 64];
    let mut lba = start;
    while lba < end {
        let n = src.read_sectors(lba, &mut buf)?;
        if n == 0 {
            break;
        }
        let n = n.min((end - lba) as usize);
        for s in buf.iter().take(n) {
            match mode {
                OutputMode::Raw | OutputMode::Wav => {
                    out.write_all(&s.bytes)?;
                }
                OutputMode::Cooked => {
                    let off = track
                        .mode
                        .user_offset()
                        .ok_or_else(|| Error::Unsupported("no user offset".into()))?;
                    out.write_all(&s.bytes[off..off + 2048])?;
                }
            }
        }
        lba += n as u32;
        let written = if mode == OutputMode::Cooked {
            (lba - start) as u64 * 2048
        } else {
            (lba - start) as u64 * 2352
        };
        progress.update(
            ProgressStage::Extracting,
            written.min(total_bytes),
            Some(total_bytes),
            ProgressUnit::Bytes,
        );
        progress.check_cancelled()?;
    }
    out.flush()?;
    Ok(())
}
