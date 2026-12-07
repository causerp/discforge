//! Real third-party fixtures from open-source projects.
//!
//! * `data/cue2ccd/` — output of `cue2ccd` (GPL-2.0), vendored test data.
//! * `data/cyanrip/` — output of cyanrip's fixture generator (LGPL-2.1),
//!   vendored test data.
//!
//! Tests skip when the fixtures are absent (they are test-only, not shipped).

use discforge_core::{ConvertRequest, CueEncoding, convert, source};
use std::fs;
use std::path::PathBuf;
use tempfile::tempdir;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data")
}

fn convert_to(src: &std::path::Path, dst: &std::path::Path, to: &str) {
    let progress = discforge_core::ProgressHandle::silent();
    convert(
        &ConvertRequest {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
            target_format: Some(to.into()),
            allow_lossy: false,
            dry_run: false,
            overwrite: true,
            split_bin: false,
            drop_subchannel: false,
            cue_encoding: CueEncoding::Auto,
            track_filter: None,
        },
        &progress,
    )
    .unwrap();
}

#[test]
fn cue2ccd_onedtrack_fixture_parses_and_roundtrips() {
    let dir = root().join("cue2ccd/onetrack");
    let ccd = dir.join("basic_image.ccd");
    let img = dir.join("basic_image.img");
    let sub = dir.join("basic_image.sub");
    if !ccd.exists() || !img.exists() || !sub.exists() {
        eprintln!("skip: cue2ccd fixture not present");
        return;
    }

    let meta = discforge_core::convert::inspect(&ccd).unwrap();
    assert_eq!(meta.source_format, "ccd");
    assert_eq!(meta.total_sectors, 316);
    assert!(meta.subchannel_present);
    let tracks: Vec<_> = meta.tracks().collect();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].mode, discforge_core::TrackMode::Mode1);
    assert_eq!(tracks[0].length, 316);

    let out = tempdir().unwrap();
    let cue = out.path().join("out.cue");
    convert_to(&ccd, &cue, "bin-cue");
    assert_eq!(
        fs::read(cue.with_extension("bin")).unwrap(),
        fs::read(&img).unwrap()
    );
    assert_eq!(
        fs::read(cue.with_extension("sub")).unwrap(),
        fs::read(&sub).unwrap()
    );

    let mut src = source::open(&ccd).unwrap();
    let mut buf = vec![discforge_core::Sector::default(); 4];
    let n = src.read_sectors(0, &mut buf).unwrap();
    assert_eq!(n, 4);
    assert_eq!(buf[0].bytes.as_slice(), &fs::read(&img).unwrap()[0..2352]);
}

#[test]
fn cyanrip_nrg_fixture_strips_lead_in_and_matches_audio() {
    let dir = root().join("cyanrip");
    let nrg = dir.join("cdda.nrg");
    let bin = dir.join("cdda.bin");
    if !nrg.exists() || !bin.exists() {
        eprintln!("skip: cyanrip fixture not present");
        return;
    }

    let meta = discforge_core::convert::inspect(&nrg).unwrap();
    assert_eq!(meta.source_format, "nrg");
    assert_eq!(meta.total_sectors, 450);
    let tracks: Vec<_> = meta.tracks().collect();
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0].pregap, 0);
    assert_eq!(tracks[0].length, 150);
    assert_eq!(tracks[1].pregap, 75);
    assert_eq!(tracks[1].length, 225);

    let out = tempdir().unwrap();
    let cue = out.path().join("out.cue");
    convert_to(&nrg, &cue, "bin-cue");
    let expected = fs::read(&bin).unwrap();
    let expected = &expected[..450 * 2352];
    assert_eq!(fs::read(cue.with_extension("bin")).unwrap(), expected);
}

#[test]
fn ccd_subchannel_survives_nrg_roundtrip() {
    let dir = root().join("cue2ccd/onetrack");
    let ccd = dir.join("basic_image.ccd");
    let img = dir.join("basic_image.img");
    let sub = dir.join("basic_image.sub");
    if !ccd.exists() || !img.exists() || !sub.exists() {
        eprintln!("skip: cue2ccd fixture not present");
        return;
    }

    let out = tempdir().unwrap();
    let nrg = out.path().join("sub.nrg");
    convert_to(&ccd, &nrg, "nrg");
    let nrg_meta = discforge_core::convert::inspect(&nrg).unwrap();
    assert!(nrg_meta.subchannel_present);
    assert_eq!(nrg_meta.total_sectors, 316);

    let back = out.path().join("back.ccd");
    convert_to(&nrg, &back, "ccd");
    assert_eq!(
        fs::read(back.with_extension("img")).unwrap(),
        fs::read(&img).unwrap()
    );
    assert_eq!(
        fs::read(back.with_extension("sub")).unwrap(),
        fs::read(&sub).unwrap()
    );
}
