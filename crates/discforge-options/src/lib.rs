//! Shared clap argument structs.

use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser, Debug, Clone)]
#[command(
    name = "discforge",
    version,
    about = "Convert between disc image formats"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,

    #[command(flatten)]
    pub global: GlobalArgs,
}

#[derive(Args, Debug, Clone)]
pub struct GlobalArgs {
    #[arg(short, long, global = true)]
    pub verbose: bool,

    #[arg(long, global = true)]
    pub json: bool,

    /// CUE text encoding: auto, utf8, sjis, cp1252, cp1251, cp949.
    #[arg(long, global = true, value_name = "ENC", default_value = "auto")]
    pub cue_encoding: String,

    /// Progress rendering: auto, always, never.
    #[arg(long, global = true, value_name = "MODE", default_value = "auto")]
    pub progress: String,
}

#[derive(Subcommand, Debug, Clone)]
pub enum Command {
    /// Show metadata for an image.
    Info(InfoArgs),
    /// Convert an image to another format.
    Convert(ConvertArgs),
    /// Open an image and report structural issues.
    Check(CheckArgs),
    /// Extract a single track from an image.
    Extract(ExtractArgs),
    /// List the file tree of an image (any supported container).
    List(ListArgs),
    /// Extract the filesystem tree of an image to a folder.
    ExtractFiles(ExtractFilesArgs),
}

#[derive(Args, Debug, Clone)]
pub struct InfoArgs {
    pub path: PathBuf,
}

#[derive(Args, Debug, Clone)]
pub struct ConvertArgs {
    pub src: PathBuf,

    /// Optional positional destination. Equivalent to `-o/--output`.
    #[arg(value_name = "OUTPUT", conflicts_with = "output")]
    pub dest: Option<PathBuf>,

    /// Destination path. Equivalent to the positional `OUTPUT`.
    #[arg(short, long, value_name = "OUTPUT", conflicts_with = "dest")]
    pub output: Option<PathBuf>,

    /// Explicit target format: `iso`, `bin-cue`, `ccd`, `mds`, `nrg`,
    /// `chd`, `zip`. Overrides the extension.
    #[arg(long)]
    pub to: Option<String>,

    #[arg(long)]
    pub dry_run: bool,

    #[arg(long, conflicts_with = "deny_lossy")]
    pub allow_lossy: bool,

    #[arg(long, conflicts_with = "allow_lossy")]
    pub deny_lossy: bool,

    #[arg(long)]
    pub overwrite: bool,

    #[arg(long)]
    pub split_bin: bool,

    /// Drop subchannel data (acknowledges the loss).
    #[arg(long)]
    pub drop_subchannel: bool,

    /// Select tracks to convert, e.g. `1,3-5` (output tracks are renumbered).
    #[arg(long, value_name = "LIST")]
    pub track: Option<String>,
}

impl ConvertArgs {
    /// Resolve an explicit destination or derive one from `--to` and the
    /// source name. `--to` is needed when the destination is omitted.
    pub fn destination(&self) -> Option<PathBuf> {
        if let Some(path) = &self.output {
            return Some(path.clone());
        }
        if let Some(path) = &self.dest {
            return Some(path.clone());
        }
        derived_output(&self.src, self.to.as_deref()?)
    }
}

/// Derive a destination from the source basename and a target format name.
pub fn derived_output(src: &std::path::Path, target: &str) -> Option<PathBuf> {
    let extension = match target {
        "iso" => "iso",
        "bin-cue" | "bincue" | "cue" | "bin" => "cue",
        "ccd" => "ccd",
        "mds" => "mds",
        "nrg" => "nrg",
        "chd" => "chd",
        "zip" => "zip",
        _ => return None,
    };
    Some(src.with_extension(extension))
}

#[derive(Args, Debug, Clone)]
pub struct CheckArgs {
    pub path: PathBuf,

    /// Verify EDC and ECC on data sectors.
    #[arg(long)]
    pub verify: bool,
}

#[derive(Args, Debug, Clone)]
pub struct ExtractArgs {
    pub src: PathBuf,

    /// Track number to extract.
    #[arg(long)]
    pub track: u8,

    #[arg(short, long)]
    pub output: PathBuf,

    /// Write raw 2352-byte sectors (default for data; WAV for audio).
    #[arg(long, conflicts_with = "cooked")]
    pub raw: bool,

    /// Write 2048-byte cooked user data (data tracks only).
    #[arg(long, conflicts_with = "raw")]
    pub cooked: bool,
}

#[derive(Args, Debug, Clone)]
pub struct ListArgs {
    pub path: PathBuf,
}

#[derive(Args, Debug, Clone)]
pub struct ExtractFilesArgs {
    pub path: PathBuf,

    /// Destination folder.
    #[arg(short = 'o', long)]
    pub to: PathBuf,

    #[arg(long)]
    pub overwrite: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn convert(args: &[&str]) -> ConvertArgs {
        let cli = Cli::try_parse_from(args).expect("arguments should parse");
        match cli.command {
            Command::Convert(args) => args,
            _ => panic!("expected convert"),
        }
    }

    #[test]
    fn convert_accepts_positional_or_option_output() {
        let positional = convert(&["discforge", "convert", "game.cue", "game.iso"]);
        assert_eq!(
            positional.destination().as_deref(),
            Some(Path::new("game.iso"))
        );

        let option = convert(&[
            "discforge",
            "convert",
            "-o",
            "game.iso",
            "game.cue",
            "--overwrite",
        ]);
        assert!(option.overwrite);
        assert_eq!(option.destination().as_deref(), Some(Path::new("game.iso")));
    }

    #[test]
    fn convert_options_are_interspersed() {
        let first = convert(&[
            "discforge",
            "convert",
            "--overwrite",
            "game.cue",
            "game.iso",
            "--allow-lossy",
        ]);
        assert!(first.overwrite);
        assert!(first.allow_lossy);

        let second = convert(&[
            "discforge",
            "convert",
            "game.cue",
            "--to",
            "iso",
            "--overwrite",
        ]);
        assert!(second.overwrite);
        assert_eq!(second.destination().as_deref(), Some(Path::new("game.iso")));
    }

    #[test]
    fn convert_derives_output_from_target() {
        let args = convert(&["discforge", "convert", "game.cue", "--to", "iso"]);
        assert_eq!(args.destination().as_deref(), Some(Path::new("game.iso")));

        let args = convert(&["discforge", "convert", "game.cue", "--to", "bin-cue"]);
        assert_eq!(args.destination().as_deref(), Some(Path::new("game.cue")));
    }

    #[test]
    fn convert_accepts_hyphen_paths_after_double_dash() {
        let args = convert(&["discforge", "convert", "--", "-weird.cue", "-weird.iso"]);
        assert_eq!(args.src.as_os_str(), "-weird.cue");
        assert_eq!(args.destination().as_deref(), Some(Path::new("-weird.iso")));
    }

    #[test]
    fn convert_rejects_two_output_syntaxes() {
        assert!(
            Cli::try_parse_from(["discforge", "convert", "-o", "a.iso", "game.cue", "b.iso",])
                .is_err()
        );
    }

    #[test]
    fn global_options_work_before_and_after_subcommand() {
        let cli = Cli::try_parse_from([
            "discforge",
            "--progress",
            "never",
            "convert",
            "game.cue",
            "--to",
            "iso",
        ])
        .expect("before subcommand");
        assert_eq!(cli.global.progress, "never");

        let cli = Cli::try_parse_from([
            "discforge",
            "convert",
            "game.cue",
            "--to",
            "iso",
            "--progress",
            "never",
        ])
        .expect("after positional");
        assert_eq!(cli.global.progress, "never");
    }
}
