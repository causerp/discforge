//! CHD and ZIP integration tests.

use discforge_core::{ConvertRequest, CueEncoding, convert};
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::tempdir;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn pattern(sectors: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(sectors as usize * 2352);
    for i in 0..sectors as usize {
        for j in 0..2352 {
            out.push(((i * 2352 + j) % 251) as u8);
        }
    }
    out
}

fn run(src: PathBuf, dst: PathBuf, to: &str) -> discforge_core::ConversionReport {
    let progress = discforge_core::ProgressHandle::silent();
    convert(
        &ConvertRequest {
            src,
            dst,
            target_format: Some(to.into()),
            allow_lossy: true,
            dry_run: false,
            overwrite: true,
            split_bin: false,
            drop_subchannel: false,
            cue_encoding: CueEncoding::Auto,
            track_filter: None,
        },
        &progress,
    )
    .unwrap()
}

#[test]
fn chd_cd_preserves_raw_bin_cue() {
    let dir = tempdir().unwrap();
    let bin = dir.path().join("src.bin");
    fs::write(&bin, pattern(20)).unwrap();
    let cue = dir.path().join("src.cue");
    fs::write(
        &cue,
        "FILE \"src.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n",
    )
    .unwrap();
    let original = fs::read(&bin).unwrap();

    let chd = dir.path().join("out.chd");
    run(cue.clone(), chd.clone(), "chd");
    let back = dir.path().join("back.cue");
    run(chd, back.clone(), "bin-cue");
    assert_eq!(fs::read(back.with_extension("bin")).unwrap(), original);
}

#[test]
fn chd_preserves_pregap_and_audio_layout() {
    let dir = tempdir().unwrap();
    let mut data = Vec::with_capacity(90 * 2352);
    for i in 0..90 * 2352 {
        data.push((i % 251) as u8);
    }
    fs::write(dir.path().join("src.bin"), &data).unwrap();
    let cue = dir.path().join("src.cue");
    fs::write(
        &cue,
        "FILE \"src.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 00 00:02:00\n    INDEX 01 00:02:10\n  TRACK 02 AUDIO\n    INDEX 00 00:03:00\n    INDEX 01 00:03:05\n",
    )
    .unwrap();
    let chd = dir.path().join("pregap.chd");
    run(cue.clone(), chd.clone(), "chd");
    let back = dir.path().join("back.cue");
    run(chd, back.clone(), "bin-cue");
    assert_eq!(fs::read(back.with_extension("bin")).unwrap(), data);
}

#[test]
fn chd_preserves_subchannel() {
    let dir = tempdir().unwrap();
    let sectors = 20usize;
    let mut bin = Vec::with_capacity(sectors * 2352);
    let mut sub = Vec::with_capacity(sectors * 96);
    for i in 0..sectors * 2352 {
        bin.push((i % 251) as u8);
    }
    for i in 0..sectors * 96 {
        sub.push((i % 239) as u8);
    }
    fs::write(dir.path().join("src.bin"), &bin).unwrap();
    fs::write(dir.path().join("src.sub"), &sub).unwrap();
    let cue = dir.path().join("src.cue");
    fs::write(
        &cue,
        "FILE \"src.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n",
    )
    .unwrap();
    let chd = dir.path().join("sub.chd");
    run(cue, chd.clone(), "chd");
    let meta = discforge_core::convert::inspect(&chd).unwrap();
    assert!(meta.subchannel_present);
    let back = dir.path().join("back.cue");
    run(chd, back.clone(), "bin-cue");
    assert_eq!(fs::read(back.with_extension("bin")).unwrap(), bin);
    assert_eq!(fs::read(back.with_extension("sub")).unwrap(), sub);
}

#[test]
fn chd_dvd_preserves_iso() {
    let dir = tempdir().unwrap();
    let iso = repo().join("data/libcdio/copying.iso");
    let original = fs::read(&iso).unwrap();
    let chd = dir.path().join("dvd.chd");
    discforge_core::optical::flat_to_chd(
        &iso,
        &chd,
        true,
        &discforge_core::ProgressHandle::silent(),
    )
    .unwrap();
    let out = dir.path().join("out.iso");
    run(chd, out.clone(), "iso");
    assert_eq!(fs::read(out).unwrap(), original);
}

#[test]
fn vendored_mame_tiny_hd_map_roundtrips() {
    // This exercises libchdman-rs's patched MAME `compress_v5_map` sizing:
    // a one/two-hunk CHD would otherwise overflow the map buffer and abort.
    let dir = tempdir().unwrap();
    let input = dir.path().join("tiny.img");
    let data: Vec<u8> = (0..8192).map(|i| (i % 251) as u8).collect();
    fs::write(&input, &data).unwrap();
    let chd = dir.path().join("tiny.chd");
    libchdman_rs::hd::create_from_path(
        &input,
        &chd,
        libchdman_rs::hd::HdCreateOptions::default(),
        &mut |_| {},
        &|| false,
    )
    .unwrap();
    let output = dir.path().join("out.img");
    libchdman_rs::hd::extract_to_path(&chd, &output, &mut |_| {}).unwrap();
    assert_eq!(fs::read(output).unwrap(), data);
}

#[test]
fn zip_matches_folder_extraction() {
    use std::io::Read;
    let dir = tempdir().unwrap();
    let iso = repo().join("data/libcdio/copying-rr.iso");
    let entries = discforge_core::tree::list(&iso).unwrap();
    assert!(entries.iter().any(|e| e.path == "COPYING"));

    let folder = dir.path().join("folder");
    discforge_core::tree::extract(
        &iso,
        &folder,
        false,
        &discforge_core::ProgressHandle::silent(),
    )
    .unwrap();
    let zip_path = dir.path().join("tree.zip");
    discforge_core::tree::write_zip(
        &iso,
        &zip_path,
        false,
        &discforge_core::ProgressHandle::silent(),
    )
    .unwrap();

    let f = fs::File::open(&zip_path).unwrap();
    let mut archive = zip::ZipArchive::new(f).unwrap();
    assert!(archive.by_name("COPYING").is_ok());
    assert!(archive.by_name("copy/").is_ok());
    let mut zipped = Vec::new();
    archive
        .by_name("COPYING")
        .unwrap()
        .read_to_end(&mut zipped)
        .unwrap();
    assert_eq!(zipped, fs::read(folder.join("COPYING")).unwrap());
}
