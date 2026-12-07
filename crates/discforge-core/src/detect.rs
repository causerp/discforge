use crate::error::{Error, Result};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Iso,
    BinCue,
    Ccd,
    Mds,
    Nrg,
    Chd,
    /// ZIP of a disc filesystem (output only).
    Zip,
}

impl Format {
    pub fn as_str(self) -> &'static str {
        match self {
            Format::Iso => "iso",
            Format::BinCue => "bin-cue",
            Format::Ccd => "ccd",
            Format::Mds => "mds",
            Format::Nrg => "nrg",
            Format::Chd => "chd",
            Format::Zip => "zip",
        }
    }
}

pub fn detect(path: &Path) -> Result<Format> {
    if !path.exists() {
        return Err(Error::Invalid(format!("no such file: {}", path.display())));
    }

    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());

    match ext.as_deref() {
        Some("iso") => return Ok(Format::Iso),
        Some("cue") => return Ok(Format::BinCue),
        Some("ccd") => return Ok(Format::Ccd),
        Some("mds") => return Ok(Format::Mds),
        Some("nrg") => return Ok(Format::Nrg),
        Some("chd") => return Ok(Format::Chd),
        Some("zip") => return Ok(Format::Zip),
        Some("bin") => {
            if companion(path, "cue").is_some() {
                return Ok(Format::BinCue);
            }
            if looks_like_raw_cd(path)? || looks_like_cooked_bin(path) {
                return Ok(Format::BinCue);
            }
            return Err(Error::Unsupported(
                "standalone .bin without a .cue is not a recognizable raw CD image".into(),
            ));
        }
        Some("img") => {
            if companion(path, "ccd").is_some() {
                return Ok(Format::Ccd);
            }
            return Err(Error::Unsupported(
                "standalone .img without a .ccd is not supported".into(),
            ));
        }
        Some("mdf") => {
            if companion(path, "mds").is_some() {
                return Ok(Format::Mds);
            }
            return Err(Error::Unsupported(
                "standalone .mdf without a .mds is not supported".into(),
            ));
        }
        _ => {}
    }

    // Magic sniff fallback.
    if is_nrg(path) {
        return Ok(Format::Nrg);
    }
    if is_mds(path) {
        return Ok(Format::Mds);
    }
    if is_ccd_text(path) {
        return Ok(Format::Ccd);
    }
    if crate::source::chd::is_chd(path) {
        return Ok(Format::Chd);
    }
    if looks_like_raw_cd(path)? {
        return Ok(Format::BinCue);
    }

    Err(Error::Unsupported(format!(
        "cannot detect format for {}",
        path.display()
    )))
}

pub fn target_format(dst: &Path, explicit: Option<&str>) -> Result<Format> {
    if let Some(s) = explicit {
        return match s.to_ascii_lowercase().as_str() {
            "iso" => Ok(Format::Iso),
            "bin-cue" | "bincue" | "cue" | "bin" => Ok(Format::BinCue),
            "ccd" | "clonecd" => Ok(Format::Ccd),
            "mds" | "mdf" | "alcohol" => Ok(Format::Mds),
            "nrg" | "nero" => Ok(Format::Nrg),
            "chd" => Ok(Format::Chd),
            "zip" => Ok(Format::Zip),
            other => Err(Error::Unsupported(format!("target format '{}'", other))),
        };
    }
    let ext = dst
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "iso" => Ok(Format::Iso),
        "cue" | "bin" => Ok(Format::BinCue),
        "ccd" | "img" => Ok(Format::Ccd),
        "mds" | "mdf" => Ok(Format::Mds),
        "nrg" => Ok(Format::Nrg),
        "chd" => Ok(Format::Chd),
        "zip" => Ok(Format::Zip),
        _ => Err(Error::Invalid(format!(
            "cannot infer target format from {}; pass --to",
            dst.display()
        ))),
    }
}

fn companion(path: &Path, ext: &str) -> Option<PathBuf> {
    let direct = path.with_extension(ext);
    if direct.exists() {
        return Some(direct);
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path.file_stem()?;
    for entry in std::fs::read_dir(parent).ok()?.flatten() {
        let p = entry.path();
        if p.file_stem() == Some(stem)
            && p.extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        {
            return Some(p);
        }
    }
    None
}

fn read_head(path: &Path, len: usize) -> Result<Vec<u8>> {
    let mut f = std::fs::File::open(path)?;
    let mut buf = vec![0u8; len];
    let n = f.read(&mut buf)?;
    buf.truncate(n);
    Ok(buf)
}

fn read_tail(path: &Path, len: u64) -> Result<Vec<u8>> {
    let mut f = std::fs::File::open(path)?;
    let size = f.metadata()?.len();
    if size < len {
        return Ok(Vec::new());
    }
    f.seek(SeekFrom::End(-(len as i64)))?;
    let mut buf = vec![0u8; len as usize];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

fn is_nrg(path: &Path) -> bool {
    let tail = read_tail(path, 12).unwrap_or_default();
    if tail.len() == 12 && &tail[0..4] == b"NER5" {
        return true;
    }
    if tail.len() >= 8 && &tail[4..8] == b"NERO" {
        return true;
    }
    let tail = read_tail(path, 8).unwrap_or_default();
    tail.len() == 8 && &tail[0..4] == b"NERO"
}

fn is_mds(path: &Path) -> bool {
    match read_head(path, 17) {
        Ok(head) => head.len() == 17 && &head[0..16] == b"MEDIA DESCRIPTOR" && head[16] == 1,
        Err(_) => false,
    }
}

fn is_ccd_text(path: &Path) -> bool {
    match read_head(path, 16) {
        Ok(head) => head.starts_with(b"[CloneCD]") || head.starts_with(b"[CLONECD]"),
        Err(_) => false,
    }
}

fn looks_like_cooked_bin(path: &Path) -> bool {
    match std::fs::metadata(path) {
        Ok(m) => {
            let size = m.len();
            size > 0 && (size.is_multiple_of(2048) || size.is_multiple_of(2336))
        }
        Err(_) => false,
    }
}

fn looks_like_raw_cd(path: &Path) -> Result<bool> {
    let head = read_head(path, 12)?;
    Ok(head.len() == 12 && head[0] == 0x00 && head[1..11] == [0xFF; 10] && head[11] == 0x00)
}
