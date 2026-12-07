use discforge_core::{ConvertRequest, convert};
use std::fs;
use tempfile::tempdir;

fn synthetic_iso(sectors: u32) -> Vec<u8> {
    let mut data = Vec::with_capacity((sectors as usize) * 2048);
    for i in 0..sectors as usize {
        for j in 0..2048 {
            data.push(((i * 2048 + j) % 256) as u8);
        }
    }
    data
}

fn run(req: ConvertRequest) {
    let progress = discforge_core::ProgressHandle::silent();
    convert::convert(&req, &progress).unwrap();
}

#[test]
fn iso_bincue_iso_roundtrip() {
    let dir = tempdir().unwrap();
    let iso_in = dir.path().join("input.iso");
    let cue = dir.path().join("mid.cue");
    let iso_out = dir.path().join("output.iso");

    let payload = synthetic_iso(100);
    fs::write(&iso_in, &payload).unwrap();

    run(ConvertRequest {
        src: iso_in.clone(),
        dst: cue.clone(),
        target_format: None,
        allow_lossy: true,
        dry_run: false,
        overwrite: true,
        split_bin: false,
        drop_subchannel: false,
        cue_encoding: discforge_core::CueEncoding::Auto,
        track_filter: None,
    });

    run(ConvertRequest {
        src: cue,
        dst: iso_out.clone(),
        target_format: None,
        allow_lossy: false,
        dry_run: false,
        overwrite: true,
        split_bin: false,
        drop_subchannel: false,
        cue_encoding: discforge_core::CueEncoding::Auto,
        track_filter: None,
    });

    let out = fs::read(&iso_out).unwrap();
    assert_eq!(payload, out, "ISO round-trip must be byte-identical");
}

#[test]
fn bincue_multi_track_split_roundtrip_preserves_user_data() {
    let dir = tempdir().unwrap();
    let bin = dir.path().join("source.bin");
    let cue = dir.path().join("source.cue");

    // Two tracks totalling 300 sectors: 100 sectors MODE2/2352 at LBA 0
    // (INDEX 01 = 00:02:00 in disc convention), then 200 sectors AUDIO
    // starting at LBA 100 (INDEX 01 = 00:03:25). No pregap, so both tracks'
    // sectors fill the file exactly.
    let mut raw = Vec::with_capacity(300 * 2352);
    for i in 0..300usize {
        for j in 0..2352 {
            raw.push(((i * 2352 + j) % 256) as u8);
        }
    }
    fs::write(&bin, &raw).unwrap();
    fs::write(
        &cue,
        "\
FILE \"source.bin\" BINARY
  TRACK 01 MODE2/2352
    INDEX 01 00:02:00
  TRACK 02 AUDIO
    INDEX 01 00:03:25
",
    )
    .unwrap();

    // Source (single BIN, 2 tracks) → split-BIN (2 files, 2 tracks).
    let split_cue = dir.path().join("split.cue");
    run(ConvertRequest {
        src: cue.clone(),
        dst: split_cue.clone(),
        target_format: Some("bin-cue".into()),
        allow_lossy: true,
        dry_run: false,
        overwrite: true,
        split_bin: true,
        drop_subchannel: false,
        cue_encoding: discforge_core::CueEncoding::Auto,
        track_filter: None,
    });

    // split-BIN → single-BIN again.
    let merged_cue = dir.path().join("merged.cue");
    run(ConvertRequest {
        src: split_cue,
        dst: merged_cue.clone(),
        target_format: Some("bin-cue".into()),
        allow_lossy: true,
        dry_run: false,
        overwrite: true,
        split_bin: false,
        drop_subchannel: false,
        cue_encoding: discforge_core::CueEncoding::Auto,
        track_filter: None,
    });

    let merged_bin = merged_cue.with_extension("bin");
    let out = fs::read(&merged_bin).unwrap();
    assert_eq!(raw.len(), out.len(), "BIN sizes must match");
    assert_eq!(raw, out, "BIN bytes must round-trip through split");
}
