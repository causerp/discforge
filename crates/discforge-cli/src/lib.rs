//! CLI entry point, exposed as a library so `discforge-gui` can delegate.

use discforge_core::extract::extract as extract_core;
use discforge_core::image::{ImageMetadata, TrackMode};
use discforge_core::source;
use discforge_core::util::ecc;
use discforge_core::{
    ConversionReport, ConvertRequest, CueEncoding, ProgressHandle, ProgressSink, ProgressStage,
    ProgressUnit, ProgressUpdate, Sector, convert, detect,
};
use discforge_options::{
    CheckArgs, Cli, Command, ConvertArgs, ExtractArgs, ExtractFilesArgs, GlobalArgs, InfoArgs,
    ListArgs,
};
use indicatif::{ProgressBar, ProgressStyle};
use std::io::IsTerminal;
use std::path::Path;

pub const EXIT_OK: i32 = 0;
pub const EXIT_ERR: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_LOSSY_DENIED: i32 = 3;
struct CliProgress {
    enabled: bool,
    fallback: bool,
    bar: Option<ProgressBar>,
    last_percent: Option<u8>,
    last_stage: Option<&'static str>,
}

impl CliProgress {
    fn new(mode: &str) -> anyhow::Result<Self> {
        let enabled = match mode {
            "never" => false,
            "always" => true,
            "auto" => std::io::stderr().is_terminal(),
            other => {
                return Err(anyhow::anyhow!(
                    "invalid --progress '{}'; expected auto, always, or never",
                    other
                ));
            }
        };
        Ok(Self {
            enabled,
            fallback: enabled && !std::io::stderr().is_terminal(),
            bar: None,
            last_percent: None,
            last_stage: None,
        })
    }
}

fn bar_style() -> ProgressStyle {
    ProgressStyle::with_template(
        "{msg} [{wide_bar:.cyan/blue}] {percent}% ({pos}/{len}) {per_sec} ETA {eta}",
    )
    .expect("valid progress template")
    .progress_chars("#>-")
}

fn spinner_style() -> ProgressStyle {
    ProgressStyle::with_template("{spinner:.cyan} {msg} ({pos})")
        .expect("valid spinner template")
        .tick_chars("|/-\\ ")
}

impl ProgressSink for CliProgress {
    fn update(&mut self, update: &ProgressUpdate) {
        if !self.enabled {
            return;
        }
        if self.fallback {
            let percent = update.fraction().map(|f| (f * 100.0) as u8);
            let should_print = self.last_stage != Some(update.stage.as_str())
                || match (self.last_percent, percent) {
                    (Some(last), Some(now)) => now >= last.saturating_add(10),
                    _ => true,
                }
                || update.total.is_some_and(|t| update.done >= t);
            if should_print {
                match update.total {
                    Some(total) if total > 0 => eprintln!(
                        "{}: {}/{} ({}%)",
                        update.stage.as_str(),
                        update.done.min(total),
                        total,
                        percent.unwrap_or(0)
                    ),
                    _ => eprintln!("{}: {}", update.stage.as_str(), update.done),
                }
                self.last_percent = percent;
                self.last_stage = Some(update.stage.as_str());
            }
            return;
        }
        if self.bar.is_none() {
            self.bar = Some(match update.total {
                Some(total) if total > 0 => ProgressBar::new(total),
                _ => ProgressBar::new_spinner(),
            });
        }
        let bar = self.bar.as_mut().expect("initialized above");
        if let Some(total) = update.total.filter(|t| *t > 0) {
            if bar.length() != Some(total) {
                bar.set_length(total);
            }
            bar.set_style(bar_style());
            bar.set_position(update.done.min(total));
        } else {
            bar.set_style(spinner_style());
        }
        bar.set_message(update.stage.as_str());
        let _ = update.unit;
    }

    fn warning(&mut self, msg: &str) {
        let Some(bar) = self.bar.as_ref() else {
            eprintln!("warning: {msg}");
            return;
        };
        bar.suspend(|| eprintln!("warning: {msg}"));
    }
}

impl Drop for CliProgress {
    fn drop(&mut self) {
        if let Some(bar) = self.bar.take() {
            bar.finish_and_clear();
        }
    }
}

fn cli_progress(g: &GlobalArgs) -> anyhow::Result<ProgressHandle> {
    Ok(ProgressHandle::new(CliProgress::new(&g.progress)?))
}

pub fn run_from_env() -> i32 {
    run_from_env_with(std::env::args_os())
}

pub fn run_from_env_with<I, T>(argv: I) -> i32
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    match <Cli as clap::Parser>::try_parse_from(argv) {
        Ok(cli) => run(cli),
        Err(e) => {
            let _ = e.print();
            if e.use_stderr() { EXIT_USAGE } else { EXIT_OK }
        }
    }
}

pub fn run(cli: Cli) -> i32 {
    let result = match cli.command {
        Command::Info(a) => cmd_info(a, &cli.global),
        Command::Convert(a) => cmd_convert(a, &cli.global),
        Command::Check(a) => cmd_check(a, &cli.global),
        Command::Extract(a) => cmd_extract(a, &cli.global),
        Command::List(a) => cmd_list(a, &cli.global),
        Command::ExtractFiles(a) => cmd_extract_files(a, &cli.global),
    };
    match result {
        Ok(()) => EXIT_OK,
        Err(e) => match e.downcast_ref::<discforge_core::Error>() {
            Some(discforge_core::Error::LossyDenied(_)) => {
                eprintln!("error: {:#}", e);
                EXIT_LOSSY_DENIED
            }
            _ => {
                eprintln!("error: {:#}", e);
                EXIT_ERR
            }
        },
    }
}

// ---- info ---------------------------------------------------------------

fn cmd_info(args: InfoArgs, g: &GlobalArgs) -> anyhow::Result<()> {
    let meta = match convert::inspect_with(&args.path, cue_encoding(g)?) {
        Ok(m) => m,
        Err(e) => {
            // Read-only opticaldiscs containers (RVZ/WBFS/CHD DVD/CDI/...).
            return cmd_external_info(&args.path, g, anyhow::Error::new(e));
        }
    };
    if g.json {
        let out = serde_json::json!({
            "format": meta.source_format,
            "total_sectors": meta.total_sectors,
            "subchannel": meta.subchannel_present,
            "media_dvd": meta.media_dvd,
            "catalog": meta.sessions.first().and_then(|s| s.catalog.clone()),
            "warnings": meta.warnings,
            "files": meta.files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
            "tracks": meta.tracks().map(|t| serde_json::json!({
                "number": t.number,
                "mode": t.mode.as_json_str(),
                "start_lba": t.start_lba,
                "pregap": t.pregap,
                "pregap_in_file": t.pregap_is_data,
                "length": t.length,
                "postgap": t.postgap,
                "file_sector_size": t.file_sector_size,
                "isrc": t.isrc,
                "control": t.control,
            })).collect::<Vec<_>>(),
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        println!("format: {}", meta.source_format);
        println!("sectors: {}", meta.total_sectors);
        println!("subchannel: {}", meta.subchannel_present);
        println!("media_dvd: {}", meta.media_dvd);
        if let Some(c) = meta.sessions.first().and_then(|s| s.catalog.as_ref()) {
            println!("catalog: {}", c);
        }
        for w in &meta.warnings {
            println!("warning: {}", w);
        }
        println!("files:");
        for f in &meta.files {
            println!("  {}", f.display());
        }
        println!("tracks:");
        for t in meta.tracks() {
            println!(
                "  {:02} {:?}  start={}  pregap={}  length={}  postgap={}  sector_size={}",
                t.number, t.mode, t.start_lba, t.pregap, t.length, t.postgap, t.file_sector_size
            );
        }
    }
    Ok(())
}

fn cmd_external_info(path: &Path, g: &GlobalArgs, _native: anyhow::Error) -> anyhow::Result<()> {
    let info = opticaldiscs::detect::DiscImageInfo::open(path)
        .map_err(|e| anyhow::anyhow!("opening {}: {e}", path.display()))?;
    if g.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "format": info.format.display_name(),
                "filesystem": info.filesystem.display_name(),
                "volume_name": info.volume_label,
                "game": info.game.as_ref().map(|g| format!("{} - {}", g.console.display_name(), g.title.as_deref().unwrap_or(""))),
                "tracks": info.tracks.len(),
            }))?
        );
    } else {
        println!("format: {}", info.format.display_name());
        println!("filesystem: {}", info.filesystem.display_name());
        if let Some(v) = &info.volume_label {
            println!("volume: {v}");
        }
        if let Some(game) = &info.game {
            println!(
                "game: {} - {}",
                game.console.display_name(),
                game.title.as_deref().unwrap_or("")
            );
        }
    }
    Ok(())
}

// ---- list / extract-files ------------------------------------------------

fn cmd_list(args: ListArgs, g: &GlobalArgs) -> anyhow::Result<()> {
    let entries = discforge_core::tree::list(&args.path)?;
    if g.json {
        println!(
            "{}",
            serde_json::to_string_pretty(
                &entries
                    .iter()
                    .map(|e| serde_json::json!({
                        "path": e.path,
                        "is_dir": e.is_dir,
                        "size": e.size,
                        "symlink_target": e.symlink_target,
                    }))
                    .collect::<Vec<_>>()
            )?
        );
    } else {
        discforge_core::tree::print_tree(&entries);
    }
    Ok(())
}

fn cmd_extract_files(args: ExtractFilesArgs, g: &GlobalArgs) -> anyhow::Result<()> {
    let progress = cli_progress(g)?;
    let count = discforge_core::tree::extract(&args.path, &args.to, args.overwrite, &progress)?;
    if g.json {
        println!("{}", serde_json::json!({ "extracted": count }));
    } else {
        println!("extracted {} entries to {}", count, args.to.display());
    }
    Ok(())
}

// ---- check --------------------------------------------------------------

fn cmd_check(args: CheckArgs, g: &GlobalArgs) -> anyhow::Result<()> {
    let enc = cue_encoding(g)?;
    let meta = convert::inspect_with(&args.path, enc)?;
    let detected = detect::detect(&args.path)?;

    let mut report = serde_json::json!({
        "ok": true,
        "format": detected.as_str(),
        "total_sectors": meta.total_sectors,
    });

    let mut verify_failed = false;
    if args.verify {
        let progress = cli_progress(g)?;
        let verify = verify_all(&args.path, &meta, enc, &progress)?;
        let failed = verify.get("failed").and_then(|v| v.as_u64()).unwrap_or(0);
        verify_failed = failed > 0;
        if verify_failed {
            report["ok"] = serde_json::json!(false);
        }
        report["verify"] = verify;
    }

    if g.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        if verify_failed {
            println!(
                "not ok: {} ({} sectors)",
                detected.as_str(),
                meta.total_sectors
            );
        } else {
            println!("ok: {} ({} sectors)", detected.as_str(), meta.total_sectors);
        }
        if args.verify
            && let Some(v) = report.get("verify")
            && let Some(checked) = v.get("checked").and_then(|x| x.as_u64())
        {
            let failed = v.get("failed").and_then(|x| x.as_u64()).unwrap_or(0);
            println!("verify: {} sectors checked, {} failed", checked, failed);
            if let Some(errors) = v.get("errors").and_then(|x| x.as_array()) {
                for e in errors {
                    let lba = e.get("lba").and_then(|x| x.as_u64()).unwrap_or(0);
                    let kind = e.get("kind").and_then(|x| x.as_str()).unwrap_or("?");
                    println!("  LBA {}: {} mismatch", lba, kind);
                }
            }
        }
    }
    if verify_failed {
        return Err(anyhow::anyhow!("verification failed"));
    }
    Ok(())
}

fn verify_all(
    path: &Path,
    meta: &ImageMetadata,
    cue_encoding: CueEncoding,
    progress: &ProgressHandle,
) -> anyhow::Result<serde_json::Value> {
    const MAX_ERRORS: usize = 100;
    let mut src = source::open_with(path, cue_encoding)?;
    let mut checked = 0u32;
    let mut failed_count = 0u32;
    let mut errors = Vec::new();

    let total_verify: u64 = meta
        .tracks()
        .filter(|t| t.mode.is_data())
        .map(|t| t.length as u64)
        .sum();
    let mut done_verify = 0u64;
    let mut buf = vec![Sector::default(); 64];
    for track in meta.tracks() {
        if !track.mode.is_data() {
            continue;
        }
        let start = track.index01_lba();
        let end = start + track.length;
        let mut lba = start;
        while lba < end {
            let n = src.read_sectors(lba, &mut buf)?;
            if n == 0 {
                break;
            }
            for (i, sector) in buf.iter().take(n).enumerate() {
                let cur = lba + i as u32;
                if cur >= end {
                    break;
                }
                let result = match track.mode {
                    TrackMode::Mode1 => ecc::verify_mode1(&sector.bytes),
                    TrackMode::Mode2Form1 => ecc::verify_mode2_form1(&sector.bytes),
                    TrackMode::Mode2Form2 => ecc::verify_mode2_form2(&sector.bytes),
                    TrackMode::Mode2 => {
                        // Raw Mode 2 can mix Form 1 and Form 2 sectors; the
                        // subheader submode bit 0x20 selects Form 2.
                        if sector.bytes[18] & 0x20 != 0 {
                            ecc::verify_mode2_form2(&sector.bytes)
                        } else {
                            ecc::verify_mode2_form1(&sector.bytes)
                        }
                    }
                    _ => continue,
                };
                checked += 1;
                for (kind, ok) in [
                    ("edc", result.edc_ok),
                    ("p-parity", result.p_ok),
                    ("q-parity", result.q_ok),
                ] {
                    if !ok {
                        failed_count += 1;
                        if errors.len() < MAX_ERRORS {
                            errors.push(serde_json::json!({ "lba": cur, "kind": kind }));
                        }
                    }
                }
            }
            lba += n as u32;
            done_verify += n as u64;
            progress.update(
                ProgressStage::Verifying,
                done_verify,
                Some(total_verify),
                ProgressUnit::Sectors,
            );
            progress.check_cancelled()?;
        }
    }

    Ok(serde_json::json!({
        "checked": checked,
        "failed": failed_count,
        "errors": errors,
    }))
}

// ---- convert ------------------------------------------------------------

fn cmd_convert(args: ConvertArgs, g: &GlobalArgs) -> anyhow::Result<()> {
    let progress = cli_progress(g)?;
    let dst = args
        .destination()
        .ok_or_else(|| anyhow::anyhow!("missing output; pass OUTPUT, -o OUTPUT, or --to FORMAT"))?;
    let req = ConvertRequest {
        src: args.src.clone(),
        dst: dst.clone(),
        target_format: args.to.clone(),
        allow_lossy: args.allow_lossy,
        dry_run: args.dry_run,
        overwrite: args.overwrite,
        split_bin: args.split_bin,
        drop_subchannel: args.drop_subchannel,
        cue_encoding: cue_encoding(g)?,
        track_filter: args.track.clone(),
    };
    let report = convert::convert(&req, &progress)?;
    print_report(&report, &req.dst, g.json)?;
    Ok(())
}

fn print_report(r: &ConversionReport, dst: &Path, json: bool) -> anyhow::Result<()> {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "source_format": r.source_format,
                "target_format": r.target_format,
                "total_sectors": r.total_sectors,
                "is_lossy": r.is_lossy,
                "warnings": r.warnings,
            }))?
        );
    } else {
        println!("{}", r.summary());
        for w in &r.warnings {
            println!("warning: {}", w);
        }
        println!("wrote: {}", dst.display());
    }
    Ok(())
}

// ---- extract ------------------------------------------------------------

fn cmd_extract(args: ExtractArgs, g: &GlobalArgs) -> anyhow::Result<()> {
    let req = discforge_core::ExtractRequest {
        src: args.src.clone(),
        track: args.track,
        output: args.output.clone(),
        raw: args.raw,
        cooked: args.cooked,
        cue_encoding: cue_encoding(g)?,
    };
    let progress = cli_progress(g)?;
    extract_core(&req, &progress)?;
    if g.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "track": req.track,
                "wrote": req.output.display().to_string(),
            }))?
        );
    } else {
        println!("wrote: {}", req.output.display());
    }
    Ok(())
}

fn cue_encoding(g: &GlobalArgs) -> anyhow::Result<CueEncoding> {
    CueEncoding::parse(&g.cue_encoding).ok_or_else(|| {
        anyhow::anyhow!(
            "invalid --cue-encoding '{}'; expected auto, utf8, sjis, cp1252, cp1251, or cp949",
            g.cue_encoding
        )
    })
}
