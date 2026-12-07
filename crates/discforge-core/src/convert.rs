use crate::detect::{Format, target_format};
use crate::error::{Error, Result};
use crate::image::{ImageMetadata, Session, SubchannelSector, TrackMode};
use crate::progress::{ProgressHandle, ProgressStage, ProgressUnit};
use crate::sink;
use crate::source::{self, CueEncoding};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct ConvertRequest {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub target_format: Option<String>,
    pub allow_lossy: bool,
    pub dry_run: bool,
    pub overwrite: bool,
    pub split_bin: bool,
    pub drop_subchannel: bool,
    pub cue_encoding: CueEncoding,
    /// Optional track selection for `convert`, e.g. `1,3-5`.
    pub track_filter: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ConversionReport {
    pub source_format: String,
    pub target_format: String,
    pub total_sectors: u32,
    pub is_lossy: bool,
    pub warnings: Vec<String>,
}

impl ConversionReport {
    pub fn summary(&self) -> String {
        format!(
            "{} -> {} ({} sectors){}",
            self.source_format,
            self.target_format,
            self.total_sectors,
            if self.is_lossy { " [LOSSY]" } else { "" }
        )
    }
}

fn target_supports_subchannel(target: Format) -> bool {
    matches!(
        target,
        Format::BinCue | Format::Ccd | Format::Mds | Format::Nrg | Format::Chd
    )
}

pub fn plan_build(
    meta: &ImageMetadata,
    target: Format,
    drop_subchannel: bool,
    split_bin: bool,
) -> Result<ConversionReport> {
    let mut warnings = meta.warnings.clone();
    let mut is_lossy = false;
    if meta.sessions.len() > 1 {
        return Err(Error::Unsupported(
            "multi-session sources are not supported by any writer yet".into(),
        ));
    }

    match target {
        Format::Iso => {
            if !meta.is_single_track() {
                return Err(Error::Unsupported(
                    "ISO target requires a single-track source".into(),
                ));
            }
            let t = &meta.sessions[0].tracks[0];
            if t.mode.is_audio() || t.mode.user_offset().is_none() {
                return Err(Error::Unsupported(
                    "ISO target requires a data track with a 2048-byte user area".into(),
                ));
            }
            if matches!(t.mode, TrackMode::Mode2 | TrackMode::Mode2Form2) {
                warnings.push(
                    "ISO target takes the first 2048 bytes of each Mode 2 sector; Form 2 payload beyond that is dropped."
                        .into(),
                );
                is_lossy = true;
            }
            if t.pregap > 0 {
                warnings.push(format!(
                    "ISO cannot represent {} pregap sector(s); they will be dropped.",
                    t.pregap
                ));
                if t.pregap_is_data {
                    is_lossy = true;
                }
            }
            if t.postgap > 0 {
                warnings.push(format!(
                    "ISO cannot represent {} postgap sector(s); they will be dropped.",
                    t.postgap
                ));
            }
            if meta.subchannel_present {
                warnings.push("ISO cannot store subchannel data; it will be dropped.".into());
                is_lossy = true;
            }
        }
        Format::BinCue => {
            if meta.subchannel_present && drop_subchannel {
                warnings.push("--drop-subchannel: source subchannel will be discarded.".into());
                is_lossy = true;
            } else if meta.subchannel_present && split_bin {
                return Err(Error::Unsupported(
                    "split-BIN output with subchannel is not supported; use --drop-subchannel"
                        .into(),
                ));
            }
            if meta.subchannel_present && !drop_subchannel && !target_supports_subchannel(target) {
                warnings.push("target cannot store subchannel; it will be dropped.".into());
                is_lossy = true;
            }
        }
        Format::Ccd => {
            if !meta.subchannel_present && !drop_subchannel {
                warnings.push(
                    "CCD .sub will be synthesized from the TOC because the source has no subchannel."
                        .into(),
                );
            }
            if meta.subchannel_present && drop_subchannel {
                warnings.push("--drop-subchannel: source subchannel will be discarded.".into());
                is_lossy = true;
            }
            if meta.tracks().any(|t| t.isrc.is_some()) {
                warnings.push("CCD writer does not preserve ISRC values.".into());
            }
            if meta.tracks().any(|t| t.postgap > 0) {
                warnings.push("CCD writer does not preserve postgap counts.".into());
            }
        }
        Format::Mds => {
            if meta.subchannel_present && drop_subchannel {
                warnings.push("--drop-subchannel: source subchannel will be discarded.".into());
                is_lossy = true;
            }
            if meta.tracks().any(|t| t.postgap > 0) {
                warnings
                    .push("MDS cannot represent postgap; postgap sectors will be dropped.".into());
            }
            if meta.tracks().any(|t| t.isrc.is_some()) {
                warnings.push("MDS writer does not preserve ISRC values.".into());
            }
            if meta
                .sessions
                .first()
                .and_then(|s| s.catalog.as_ref())
                .is_some()
            {
                warnings.push("MDS writer does not preserve CATALOG/MCN.".into());
            }
        }
        Format::Nrg => {
            if meta.subchannel_present && drop_subchannel {
                warnings.push("--drop-subchannel: source subchannel will be discarded.".into());
                is_lossy = true;
            }
            if meta.tracks().any(|t| t.isrc.is_some()) {
                warnings.push("NRG writer does not preserve ISRC values.".into());
            }
            if meta.tracks().any(|t| t.postgap > 0) {
                warnings.push("NRG writer does not preserve postgap counts.".into());
            }
        }
        Format::Chd => {
            if !meta.media_dvd && meta.tracks().any(|t| t.file_sector_size != 2352) {
                warnings.push(
                    "CHD CD normalizes cooked/2048-byte tracks to raw 2352-byte sectors; sector data is preserved but the BIN/CUE layout is not byte-identical."
                        .into(),
                );
            }
            if meta.subchannel_present && drop_subchannel {
                warnings.push("--drop-subchannel: CHD subchannel will be discarded.".into());
            }
            if meta.tracks().any(|t| t.postgap > 0) {
                warnings.push("CHD writer cannot represent postgap; it will be dropped.".into());
            }
            if meta
                .sessions
                .first()
                .and_then(|s| s.catalog.as_ref())
                .is_some()
                || meta.tracks().any(|t| t.isrc.is_some())
            {
                warnings.push("CHD does not preserve CUE catalog/ISRC metadata.".into());
            }
        }
        Format::Zip => {
            warnings.push("ZIP contains filesystem files only; disc structure, audio and subchannel are not stored.".into());
        }
    }

    Ok(ConversionReport {
        source_format: meta.source_format.clone(),
        target_format: target.as_str().into(),
        total_sectors: meta.total_sectors,
        is_lossy,
        warnings,
    })
}

pub fn convert(req: &ConvertRequest, progress: &ProgressHandle) -> Result<ConversionReport> {
    let target = target_format(&req.dst, req.target_format.as_deref())?;
    if target == Format::Zip {
        return convert_zip(req, progress);
    }
    if let Err(e) = crate::detect::detect(&req.src) {
        // Native detection failed. Try the read-only opticaldiscs containers.
        return convert_external(req, target, progress, e);
    }
    let mut src = source::open_with_progress(&req.src, req.cue_encoding, progress.clone())?;
    let (meta, segments) = match &req.track_filter {
        Some(spec) => select_tracks(src.metadata(), spec)?,
        None => {
            let meta = src.metadata().clone();
            let segments = vec![Segment {
                src_start: 0,
                dst_start: 0,
                count: meta.total_sectors,
            }];
            (meta, segments)
        }
    };
    refuse_source_overwrite(&req.src, &meta, &req.dst, target, req.split_bin)?;
    if !req.overwrite {
        for out in output_files(&req.dst, target, req.split_bin, &meta) {
            if out.exists() {
                return Err(Error::Invalid(format!(
                    "refusing to overwrite {} (use --overwrite)",
                    out.display()
                )));
            }
        }
    }
    let report = plan_build(&meta, target, req.drop_subchannel, req.split_bin)?;

    for w in &report.warnings {
        progress.warning(w);
    }
    if report.is_lossy && !req.allow_lossy {
        return Err(Error::LossyDenied(format!(
            "{} warning(s); re-run with --allow-lossy after reviewing --dry-run",
            report.warnings.len()
        )));
    }
    if req.dry_run {
        return Ok(report);
    }

    let write_sub =
        meta.subchannel_present && !req.drop_subchannel && target_supports_subchannel(target);

    let generate_sub = target == Format::Ccd && !meta.subchannel_present && !req.drop_subchannel;
    let mut sink = sink::create(
        &req.dst,
        target,
        &meta,
        req.split_bin,
        write_sub,
        generate_sub,
        progress.clone(),
    )?;

    // ISO is the only target that does not represent pregap/postgap. Start at
    // INDEX 01 so the writer only sees user-data sectors.
    let (start_lba, end_lba) = if target == Format::Iso {
        let t = meta
            .first_track()
            .ok_or_else(|| Error::Invalid("source has no tracks".into()))?;
        (t.index01_lba(), t.index01_lba() + t.length)
    } else {
        (0, meta.total_sectors)
    };

    let total = end_lba.saturating_sub(start_lba);
    let mut buf = vec![crate::image::Sector::default(); 256];
    let mut sub_buf = vec![SubchannelSector::default(); 256];
    let mut lba = start_lba;

    while lba < end_lba {
        let (src_lba, remaining_in_segment) = map_segment(&segments, lba)
            .ok_or_else(|| Error::Invalid(format!("selected LBA {} is not mapped", lba)))?;
        let want = buf
            .len()
            .min((end_lba - lba) as usize)
            .min(remaining_in_segment as usize);
        let n = src.read_sectors(src_lba, &mut buf[..want])?;
        if n == 0 {
            break;
        }
        sink.write_sectors(lba, &buf[..n])?;

        if write_sub {
            let sn = src.read_subchannel(src_lba, &mut sub_buf[..n])?;
            if sn > 0 {
                sink.write_subchannel(lba, &sub_buf[..sn])?;
            }
        }

        lba += n as u32;
        progress.update(
            ProgressStage::Converting,
            (lba - start_lba) as u64,
            Some(total as u64),
            ProgressUnit::Sectors,
        );
        progress.check_cancelled()?;
    }
    progress.check_cancelled()?;
    sink.finish()?;
    Ok(report)
}

fn convert_zip(req: &ConvertRequest, progress: &ProgressHandle) -> Result<ConversionReport> {
    if req.dst.exists() && !req.overwrite {
        return Err(Error::Invalid(format!(
            "refusing to overwrite {} (use --overwrite)",
            req.dst.display()
        )));
    }
    let warnings = vec![
        "ZIP contains filesystem files only; disc structure, audio and subchannel are not stored."
            .to_string(),
    ];
    let report = ConversionReport {
        source_format: crate::detect::detect(&req.src)
            .map(|f| f.as_str().to_string())
            .unwrap_or_else(|_| "external".into()),
        target_format: "zip".into(),
        total_sectors: 0,
        is_lossy: false,
        warnings: warnings.clone(),
    };
    for w in &warnings {
        progress.warning(w);
    }
    if req.dry_run {
        return Ok(report);
    }
    crate::tree::write_zip(&req.src, &req.dst, req.overwrite, progress)?;
    Ok(report)
}

fn convert_external(
    req: &ConvertRequest,
    target: Format,
    progress: &ProgressHandle,
    native_err: Error,
) -> Result<ConversionReport> {
    use opticaldiscs::formats::DiscFormat;

    let format = DiscFormat::from_path(&req.src);
    let mut warnings = Vec::new();
    if req.dst.exists() && !req.overwrite {
        return Err(Error::Invalid(format!(
            "refusing to overwrite {} (use --overwrite)",
            req.dst.display()
        )));
    }
    let src_name = format
        .map(|f| f.display_name().to_string())
        .unwrap_or_else(|| "external".into());
    let report = |target: &str, warnings: Vec<String>| ConversionReport {
        source_format: src_name.clone(),
        target_format: target.into(),
        total_sectors: 0,
        is_lossy: false,
        warnings,
    };
    match (format, target) {
        (Some(DiscFormat::Nintendo), Format::Iso) => {
            if req.dry_run {
                return Ok(report("iso", warnings));
            }
            let (_n, w) = crate::optical::nintendo_to_iso(&req.src, &req.dst, progress)?;
            warnings.extend(w);
        }
        (Some(DiscFormat::Cso | DiscFormat::Gz), Format::Iso) => {
            warnings.push("compressed ISO is decompressed to a flat 2048-byte ISO".into());
            if req.dry_run {
                return Ok(report("iso", warnings));
            }
            crate::optical::cooked_to_iso(&req.src, &req.dst, progress)?;
        }
        (Some(DiscFormat::Nintendo), Format::Chd) => {
            warnings
                .push("Nintendo container is copied to a flat 2048-byte ISO for CHD DVD".into());
            if req.dry_run {
                return Ok(report("chd", warnings));
            }
            let dir = tempfile::tempdir()?;
            let iso = dir.path().join("image.iso");
            let (_n, w) = crate::optical::nintendo_to_iso(&req.src, &iso, progress)?;
            warnings.extend(w);
            crate::optical::flat_to_chd(&iso, &req.dst, true, progress)?;
        }
        (Some(DiscFormat::Cso | DiscFormat::Gz), Format::Chd) => {
            warnings.push("compressed ISO is decompressed before CHD creation".into());
            if req.dry_run {
                return Ok(report("chd", warnings));
            }
            let dir = tempfile::tempdir()?;
            let iso = dir.path().join("image.iso");
            crate::optical::cooked_to_iso(&req.src, &iso, progress)?;
            let dvd = crate::optical::looks_like_dvd_image(&iso);
            crate::optical::flat_to_chd(&iso, &req.dst, dvd, progress)?;
        }
        (_, Format::Iso) => {
            return Err(Error::Unsupported(format!(
                "ISO conversion is not implemented for this container: {native_err}"
            )));
        }
        (_, Format::Chd) => {
            return Err(Error::Unsupported(format!(
                "CHD conversion is not implemented for this container: {native_err}"
            )));
        }
        (_, other) => {
            return Err(Error::Unsupported(format!(
                "the {} reader is file-oriented (list/extract/ZIP/ISO/CHD); it cannot write {}",
                src_name,
                other.as_str()
            )));
        }
    }
    for w in &warnings {
        progress.warning(w);
    }
    Ok(report(target.as_str(), warnings))
}

pub fn inspect(path: &Path) -> Result<ImageMetadata> {
    inspect_with(path, CueEncoding::Auto)
}

pub fn inspect_with(path: &Path, cue_encoding: CueEncoding) -> Result<ImageMetadata> {
    let src = source::open_with(path, cue_encoding)?;
    Ok(src.metadata().clone())
}

#[derive(Clone, Copy, Debug)]
struct Segment {
    src_start: u32,
    dst_start: u32,
    count: u32,
}

fn map_segment(segments: &[Segment], dst_lba: u32) -> Option<(u32, u32)> {
    for s in segments {
        if dst_lba >= s.dst_start && dst_lba < s.dst_start + s.count {
            let offset = dst_lba - s.dst_start;
            return Some((s.src_start + offset, s.count - offset));
        }
    }
    None
}

fn parse_track_filter(spec: &str) -> Result<Vec<(u8, u8)>> {
    let mut ranges = Vec::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((a, b)) = part.split_once('-') {
            let a: u8 = a
                .trim()
                .parse()
                .map_err(|_| Error::Invalid(format!("invalid track range '{}'", part)))?;
            let b: u8 = b
                .trim()
                .parse()
                .map_err(|_| Error::Invalid(format!("invalid track range '{}'", part)))?;
            if a == 0 || b > 99 || a > b {
                return Err(Error::Invalid(format!("invalid track range '{}'", part)));
            }
            ranges.push((a, b));
        } else {
            let n: u8 = part
                .parse()
                .map_err(|_| Error::Invalid(format!("invalid track '{}'", part)))?;
            if n == 0 || n > 99 {
                return Err(Error::Invalid(format!("invalid track '{}'", part)));
            }
            ranges.push((n, n));
        }
    }
    ranges.sort_unstable();
    if ranges.is_empty() {
        return Err(Error::Invalid("--track is empty".into()));
    }
    Ok(ranges)
}

fn track_selected(number: u8, ranges: &[(u8, u8)]) -> bool {
    ranges.iter().any(|(a, b)| number >= *a && number <= *b)
}

/// Build a metadata view containing only the selected tracks, renumbered 1..N
/// and re-laid-out with contiguous LBA ranges. `Segment`s map the new LBA
/// space back to the source image.
fn select_tracks(meta: &ImageMetadata, spec: &str) -> Result<(ImageMetadata, Vec<Segment>)> {
    let ranges = parse_track_filter(spec)?;
    let mut tracks = Vec::new();
    let mut segments = Vec::new();
    let mut running = 0u32;
    for t in meta.tracks() {
        if !track_selected(t.number, &ranges) {
            continue;
        }
        let count = t.total_sectors();
        segments.push(Segment {
            src_start: t.start_lba,
            dst_start: running,
            count,
        });
        let mut new_track = t.clone();
        new_track.number = (tracks.len() + 1) as u8;
        new_track.start_lba = running;
        running += count;
        tracks.push(new_track);
    }
    if tracks.is_empty() {
        return Err(Error::Invalid(format!(
            "--track '{}' matched no tracks",
            spec
        )));
    }
    let catalog = meta.sessions.first().and_then(|s| s.catalog.clone());
    let mut out = meta.clone();
    out.sessions = vec![Session {
        number: 1,
        tracks,
        catalog,
    }];
    out.total_sectors = running;
    Ok((out, segments))
}

/// Files a target writer will create/replace. Used to refuse overwriting the
/// source image (e.g. `bare.bin` -> `bare.cue` would resolve to the same BIN).
fn output_files(dst: &Path, target: Format, split_bin: bool, meta: &ImageMetadata) -> Vec<PathBuf> {
    match target {
        Format::Iso | Format::Nrg | Format::Chd | Format::Zip => vec![dst.to_path_buf()],
        Format::BinCue => {
            let bin = if dst
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("cue"))
            {
                dst.with_extension("bin")
            } else {
                dst.to_path_buf()
            };
            let cue = bin.with_extension("cue");
            let mut out = vec![bin.clone(), cue, bin.with_extension("sub")];
            if split_bin {
                let base = dst.with_extension("");
                let stem = base.file_name().and_then(|s| s.to_str()).unwrap_or("image");
                let parent = base.parent().unwrap_or_else(|| Path::new("."));
                for i in 0..meta.sessions[0].tracks.len() {
                    out.push(parent.join(format!("{}-{:02}.bin", stem, i + 1)));
                }
            }
            out
        }
        Format::Ccd => {
            let ccd = if dst
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("ccd"))
            {
                dst.to_path_buf()
            } else {
                dst.with_extension("ccd")
            };
            let img = ccd.with_extension("img");
            vec![ccd, img.clone(), img.with_extension("sub")]
        }
        Format::Mds => {
            let mds = if dst
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("mds"))
            {
                dst.to_path_buf()
            } else {
                dst.with_extension("mds")
            };
            let mdf = mds.with_extension("mdf");
            vec![mds, mdf]
        }
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn refuse_source_overwrite(
    src: &Path,
    meta: &ImageMetadata,
    dst: &Path,
    target: Format,
    split_bin: bool,
) -> Result<()> {
    for out in output_files(dst, target, split_bin, meta) {
        if same_file(&out, src) || meta.files.iter().any(|f| same_file(&out, f)) {
            return Err(Error::Invalid(format!(
                "output would overwrite input file {}; choose a different output name",
                out.display()
            )));
        }
    }
    Ok(())
}
