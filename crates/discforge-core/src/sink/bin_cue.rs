//! BIN/CUE writer. Streams raw 2352-byte sectors and renders a cue sheet with
//! CATALOG, ISRC, FLAGS, INDEX 00/01, and optional split-BIN output.

use crate::error::{Error, Result};
use crate::image::{ImageMetadata, Sector, SubchannelSector, Track};
use crate::sink::ImageWriter;
use crate::util::msf::fmt_msf_local;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
struct WriteRange {
    start_lba: u32,
    end_lba: u32,
    bin_index: usize,
}

pub struct BinCueWriter {
    bins: Vec<BufWriter<File>>,
    sub: Option<BufWriter<File>>,
    bin_paths: Vec<PathBuf>,
    cue_path: PathBuf,
    ranges: Vec<WriteRange>,
    meta: ImageMetadata,
    split: bool,
    current_range: usize,
    postgaps: Vec<(u32, u32)>,
}

impl BinCueWriter {
    pub fn new(
        dst: &Path,
        meta: &ImageMetadata,
        split: bool,
        write_subchannel: bool,
    ) -> Result<Self> {
        if meta.sessions.len() != 1 {
            return Err(Error::Unsupported(
                "BIN/CUE writer does not support multi-session images yet".into(),
            ));
        }
        if split && write_subchannel {
            return Err(Error::Unsupported(
                "split-BIN output with subchannel is not supported; use --drop-subchannel".into(),
            ));
        }
        let (bin_paths, cue_path) = if split {
            split_paths(dst, meta)?
        } else {
            single_paths(dst)
        };
        let mut bins = Vec::with_capacity(bin_paths.len());
        for p in &bin_paths {
            bins.push(BufWriter::new(File::create(p)?));
        }
        let sub = if write_subchannel {
            let sub_path = bin_paths[0].with_extension("sub");
            Some(BufWriter::new(File::create(sub_path)?))
        } else {
            None
        };
        let ranges = if split {
            build_split_ranges(meta)?
        } else {
            vec![WriteRange {
                start_lba: 0,
                end_lba: meta.total_sectors,
                bin_index: 0,
            }]
        };
        let postgaps = meta.sessions[0]
            .tracks
            .iter()
            .filter(|t| t.postgap > 0)
            .map(|t| {
                (
                    t.index01_lba() + t.length,
                    t.index01_lba() + t.length + t.postgap,
                )
            })
            .collect();
        Ok(Self {
            bins,
            sub,
            bin_paths,
            cue_path,
            ranges,
            meta: meta.clone(),
            split,
            current_range: 0,
            postgaps,
        })
    }
}

fn single_paths(dst: &Path) -> (Vec<PathBuf>, PathBuf) {
    let bin_path = if dst
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cue"))
    {
        dst.with_extension("bin")
    } else {
        dst.to_path_buf()
    };
    let cue_path = bin_path.with_extension("cue");
    (vec![bin_path], cue_path)
}

fn split_paths(dst: &Path, meta: &ImageMetadata) -> Result<(Vec<PathBuf>, PathBuf)> {
    let base = dst.with_extension("");
    let cue_path = base.with_extension("cue");
    let stem = base
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| Error::Invalid("invalid output filename".into()))?
        .to_string();
    let parent = base.parent().unwrap_or_else(|| Path::new("."));
    let mut bins = Vec::with_capacity(meta.sessions[0].tracks.len());
    for (i, _) in meta.sessions[0].tracks.iter().enumerate() {
        bins.push(parent.join(format!("{}-{:02}.bin", stem, i + 1)));
    }
    Ok((bins, cue_path))
}

fn build_split_ranges(meta: &ImageMetadata) -> Result<Vec<WriteRange>> {
    let mut ranges = Vec::with_capacity(meta.sessions[0].tracks.len());
    for (i, t) in meta.sessions[0].tracks.iter().enumerate() {
        ranges.push(WriteRange {
            start_lba: t.start_lba,
            end_lba: t.start_lba + t.total_sectors(),
            bin_index: i,
        });
    }
    Ok(ranges)
}

impl ImageWriter for BinCueWriter {
    fn write_sectors(&mut self, lba: u32, sectors: &[Sector]) -> Result<()> {
        for (i, s) in sectors.iter().enumerate() {
            let cur_lba = lba + i as u32;
            if self
                .postgaps
                .iter()
                .any(|(a, b)| cur_lba >= *a && cur_lba < *b)
            {
                continue;
            }
            while self.current_range < self.ranges.len()
                && cur_lba >= self.ranges[self.current_range].end_lba
            {
                self.current_range += 1;
            }
            if self.current_range >= self.ranges.len() {
                return Err(Error::Invalid(format!(
                    "LBA {} outside any output range",
                    cur_lba
                )));
            }
            let r = &self.ranges[self.current_range];
            if cur_lba < r.start_lba {
                return Err(Error::Invalid(format!(
                    "LBA {} before current range start {}",
                    cur_lba, r.start_lba
                )));
            }
            self.bins[r.bin_index].write_all(&s.bytes)?;
        }
        Ok(())
    }

    fn write_subchannel(&mut self, lba: u32, buf: &[SubchannelSector]) -> Result<()> {
        let sub = self
            .sub
            .as_mut()
            .ok_or_else(|| Error::Unsupported("BIN/CUE subchannel output not configured".into()))?;
        for (i, s) in buf.iter().enumerate() {
            let cur = lba + i as u32;
            if self.postgaps.iter().any(|(a, b)| cur >= *a && cur < *b) {
                continue;
            }
            sub.write_all(&s.bytes)?;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        for b in &mut self.bins {
            b.flush()?;
        }
        if let Some(s) = self.sub.as_mut() {
            s.flush()?;
        }
        let cue = self.render_cue()?;
        std::fs::write(&self.cue_path, cue)?;
        Ok(())
    }
}

impl BinCueWriter {
    fn render_cue(&self) -> Result<String> {
        let session = &self.meta.sessions[0];
        let mut out = String::new();
        if let Some(cat) = &session.catalog {
            out.push_str(&format!("CATALOG {}\n", cat));
        }
        if self.split {
            for (i, t) in session.tracks.iter().enumerate() {
                let bin_name = self.bin_paths[i]
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| Error::Invalid("invalid bin filename".into()))?;
                out.push_str(&format!("FILE \"{}\" BINARY\n", bin_name));
                render_track(&mut out, t, true);
            }
        } else {
            let bin_name = self.bin_paths[0]
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| Error::Invalid("invalid bin filename".into()))?;
            out.push_str(&format!("FILE \"{}\" BINARY\n", bin_name));
            for t in &session.tracks {
                render_track(&mut out, t, false);
            }
        }
        Ok(out)
    }
}

fn render_track(out: &mut String, t: &Track, local: bool) {
    out.push_str(&format!(
        "  TRACK {:02} {}\n",
        t.number,
        t.mode.as_cue_str()
    ));
    if let Some(isrc) = &t.isrc
        && !isrc.is_empty()
    {
        out.push_str(&format!("    ISRC {}\n", isrc));
    }
    let flags = cue_flags(t.control);
    if !flags.is_empty() {
        out.push_str(&format!("    FLAGS {}\n", flags));
    }
    if t.pregap > 0 {
        if local {
            out.push_str(&format!("    INDEX 00 {}\n", fmt_msf_local(0)));
            out.push_str(&format!("    INDEX 01 {}\n", fmt_msf_local(t.pregap)));
        } else {
            out.push_str(&format!("    INDEX 00 {}\n", fmt_msf_local(t.start_lba)));
            out.push_str(&format!(
                "    INDEX 01 {}\n",
                fmt_msf_local(t.index01_lba())
            ));
        }
    } else if local {
        out.push_str(&format!("    INDEX 01 {}\n", fmt_msf_local(0)));
    } else {
        out.push_str(&format!(
            "    INDEX 01 {}\n",
            fmt_msf_local(t.index01_lba())
        ));
    }
    if t.postgap > 0 {
        out.push_str(&format!("    POSTGAP {}\n", fmt_msf_local(t.postgap)));
    }
}

fn cue_flags(control: u8) -> String {
    let mut flags = Vec::new();
    if control & 0x02 != 0 {
        flags.push("DCP");
    }
    if control & 0x01 != 0 {
        flags.push("PRE");
    }
    if control & 0x08 != 0 {
        flags.push("4CH");
    }
    flags.join(" ")
}
