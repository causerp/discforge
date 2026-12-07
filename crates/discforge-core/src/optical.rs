//! Read-only bridge for containers handled by `opticaldiscs` and the
//! Nintendo `nod` crate.
//!
//! These formats are input-only. They can be listed, extracted, zipped, and
//! copied to a flat 2048-byte ISO or a CHD DVD.

use crate::error::{Error, Result};
use crate::progress::{ProgressHandle, ProgressStage, ProgressUnit};
use opticaldiscs::formats::{DiscFormat, FilesystemType};
use opticaldiscs::sector_reader::SectorReader;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

pub fn looks_like_dvd_image(path: &Path) -> bool {
    let Ok(info) = opticaldiscs::detect::DiscImageInfo::open(path) else {
        return false;
    };
    if matches!(
        info.filesystem,
        FilesystemType::Udf
            | FilesystemType::Xdvdfs
            | FilesystemType::GameCube
            | FilesystemType::Wii
    ) {
        return true;
    }
    if let Some(game) = info.game {
        use opticaldiscs::gameid::Console;
        return matches!(game.console, Console::Ps2 | Console::Wii | Console::Xbox);
    }
    false
}

fn is_nintendo(path: &Path) -> bool {
    matches!(DiscFormat::from_path(path), Some(DiscFormat::Nintendo))
}

/// Copy the raw 2048-byte disc stream of a GameCube/Wii container to ISO.
pub fn nintendo_to_iso(
    src: &Path,
    dst: &Path,
    progress: &ProgressHandle,
) -> Result<(u64, Vec<String>)> {
    let options = nod::OpenOptions {
        rebuild_encryption: true,
        validate_hashes: false,
    };
    let mut disc = nod::Disc::new_with_options(src, &options)
        .map_err(|e| Error::Parse(format!("nod: {e}")))?;
    let disc_size = disc.disc_size();
    let mut out = std::io::BufWriter::new(File::create(dst)?);
    let mut buf = vec![0u8; 1024 * 1024];
    let mut total = 0u64;
    let mut warnings = Vec::new();
    progress.update(
        ProgressStage::Converting,
        0,
        Some(disc_size),
        ProgressUnit::Bytes,
    );
    loop {
        progress.check_cancelled()?;
        match disc.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                out.write_all(&buf[..n])?;
                total += n as u64;
                progress.update(
                    ProgressStage::Converting,
                    total,
                    Some(disc_size),
                    ProgressUnit::Bytes,
                );
            }
            Err(e) => {
                // Some `nod` readers signal an error at the exact end of the
                // image; that is not a gap.
                if total >= disc_size {
                    break;
                }
                // RVZ/WIA can drop unused sectors ("junk data"). The original
                // disc contents in those gaps are not recoverable from the
                // container; represent them as zeros and say so.
                warnings.push(format!(
                    "Nintendo container omitted data at byte {total}: {e}; the remaining {} bytes were zero-filled.",
                    disc_size - total
                ));
                if total < disc_size {
                    let mut remaining = disc_size - total;
                    let zeros = vec![0u8; 1024 * 1024];
                    while remaining > 0 {
                        let take = remaining.min(zeros.len() as u64) as usize;
                        out.write_all(&zeros[..take])?;
                        total += take as u64;
                        remaining -= take as u64;
                        progress.update(
                            ProgressStage::Converting,
                            total,
                            Some(disc_size),
                            ProgressUnit::Bytes,
                        );
                        progress.check_cancelled()?;
                    }
                }
                break;
            }
        }
    }
    out.flush()?;
    progress.update(
        ProgressStage::Converting,
        total,
        Some(disc_size),
        ProgressUnit::Bytes,
    );
    Ok((total, warnings))
}

/// Copy a cooked ISO/CSO/GZ image sector stream to a flat 2048 ISO.
pub fn cooked_to_iso(src: &Path, dst: &Path, progress: &ProgressHandle) -> Result<u64> {
    let mut out = std::io::BufWriter::new(File::create(dst)?);
    let mut total = 0u64;
    match DiscFormat::from_path(src) {
        Some(DiscFormat::Cso) => {
            let mut r = opticaldiscs::cso::CsoSectorReader::open(src)
                .map_err(|e| Error::Parse(format!("CSO: {e}")))?;
            let sectors = r.total_size() / 2048;
            progress.update(
                ProgressStage::Converting,
                0,
                Some(r.total_size()),
                ProgressUnit::Bytes,
            );
            for lba in 0..sectors {
                progress.check_cancelled()?;
                let s: Vec<u8> = r
                    .read_sector(lba)
                    .map_err(|e| Error::Parse(format!("CSO sector {lba}: {e}")))?;
                out.write_all(&s)?;
                total += 2048;
                progress.update(
                    ProgressStage::Converting,
                    total,
                    Some(r.total_size()),
                    ProgressUnit::Bytes,
                );
            }
        }
        Some(DiscFormat::Gz) => {
            // GzSectorReader zero-fills past EOF, so copying it sector-by-sector
            // has no end condition. The gzip payload is already the flat ISO
            // stream; decompress it directly.
            let f = File::open(src)?;
            let mut dec = flate2::read::MultiGzDecoder::new(f);
            let mut buf = [0u8; 1024 * 1024];
            loop {
                progress.check_cancelled()?;
                let n = dec.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n])?;
                total += n as u64;
                progress.update(ProgressStage::Converting, total, None, ProgressUnit::Bytes);
            }
        }
        Some(DiscFormat::Iso) => {
            let mut f = File::open(src)?;
            let len = f.metadata()?.len();
            f.seek(SeekFrom::Start(0))?;
            progress.update(ProgressStage::Converting, 0, Some(len), ProgressUnit::Bytes);
            let mut buf = [0u8; 1024 * 1024];
            loop {
                progress.check_cancelled()?;
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n])?;
                total += n as u64;
                progress.update(
                    ProgressStage::Converting,
                    total,
                    Some(len),
                    ProgressUnit::Bytes,
                );
            }
        }
        _ => {
            return Err(Error::Unsupported(format!(
                "direct ISO conversion is not implemented for {}",
                src.display()
            )));
        }
    }
    out.flush()?;
    progress.update(
        ProgressStage::Converting,
        total,
        Some(total.max(1)),
        ProgressUnit::Bytes,
    );
    Ok(total)
}

pub fn is_nintendo_path(path: &Path) -> bool {
    is_nintendo(path)
}

/// Create a CD or DVD CHD from a flat 2048-byte ISO file.
pub fn flat_to_chd(iso: &Path, dst: &Path, dvd: bool, progress: &ProgressHandle) -> Result<()> {
    if dvd {
        let opts = libchdman_rs::dvd::DvdCreateOptions::default();
        let p = progress.clone();
        let cancel = {
            let p = p.clone();
            move || p.is_cancelled()
        };
        let mut report = |x: libchdman_rs::CompressionProgress| {
            p.update(
                ProgressStage::Writing,
                x.bytes_done,
                Some(x.bytes_total),
                ProgressUnit::Bytes,
            );
        };
        libchdman_rs::dvd::create_from_iso(iso, dst, opts, &mut report, &cancel)
            .map_err(|e| Error::Parse(format!("CHD DVD: {e:?}")))?;
    } else {
        let opts = libchdman_rs::cd::CdCreateOptions::default();
        let p = progress.clone();
        let cancel = {
            let p = p.clone();
            move || p.is_cancelled()
        };
        let mut report = |x: libchdman_rs::CompressionProgress| {
            p.update(
                ProgressStage::Writing,
                x.bytes_done,
                Some(x.bytes_total),
                ProgressUnit::Bytes,
            );
        };
        libchdman_rs::cd::create_from_iso(iso, dst, opts, &mut report, &cancel)
            .map_err(|e| Error::Parse(format!("CHD CD: {e:?}")))?;
    }
    Ok(())
}
