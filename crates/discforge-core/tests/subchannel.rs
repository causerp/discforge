use discforge_core::{ConvertRequest, convert};
use std::fs;
use tempfile::tempdir;

#[test]
fn subchannel_roundtrip_preserves_bytes() {
    let dir = tempdir().unwrap();
    let bin = dir.path().join("src.bin");
    let cue = dir.path().join("src.cue");
    let sub = dir.path().join("src.sub");

    let sectors = 20u32;
    let mut raw_bin = Vec::with_capacity((sectors as usize) * 2352);
    for i in 0..sectors as usize {
        for j in 0..2352 {
            raw_bin.push(((i * 2352 + j) % 256) as u8);
        }
    }
    fs::write(&bin, &raw_bin).unwrap();
    fs::write(
        &cue,
        "FILE \"src.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:02:00\n",
    )
    .unwrap();

    let mut raw_sub = Vec::with_capacity((sectors as usize) * 96);
    for i in 0..sectors as usize {
        for j in 0..96 {
            raw_sub.push(((i * 96 + j) % 256) as u8);
        }
    }
    fs::write(&sub, &raw_sub).unwrap();

    // Round-trip: BIN/CUE → BIN/CUE (should preserve subchannel).
    let mid = dir.path().join("mid.cue");
    let progress = discforge_core::ProgressHandle::silent();
    convert::convert(
        &ConvertRequest {
            src: cue,
            dst: mid.clone(),
            target_format: Some("bin-cue".into()),
            allow_lossy: false,
            dry_run: false,
            overwrite: true,
            split_bin: false,
            drop_subchannel: false,
            cue_encoding: discforge_core::CueEncoding::Auto,
            track_filter: None,
        },
        &progress,
    )
    .unwrap();

    let mid_sub = mid.with_extension("sub");
    let sub_out = fs::read(&mid_sub).unwrap();
    assert_eq!(sub_out.len(), raw_sub.len());
    assert_eq!(sub_out, raw_sub);
}
