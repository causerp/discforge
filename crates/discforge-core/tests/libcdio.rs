//! Tests against real-world fixtures from libcdio.
//!
//! Skipped if `data/libcdio/` is absent. Local contributors fetch it per
//! `data/README.md`; CI without fixtures still passes.

use discforge_core::convert::{ConvertRequest, convert};
use discforge_core::source;
use discforge_core::util::ecc;
use discforge_core::{Sector, TrackMode};
use std::fs;
use std::path::PathBuf;
use tempfile::tempdir;

fn fixture_path(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/libcdio")
        .join(name);
    if p.exists() { Some(p) } else { None }
}

macro_rules! require_fixture {
    ($name:expr) => {
        match fixture_path($name) {
            Some(p) => p,
            None => {
                eprintln!("skip: fixture {} not present", $name);
                return;
            }
        }
    };
}

// ---- parsing ------------------------------------------------------------

#[test]
fn libcdio_cdda_cue_parses() {
    let cue = require_fixture!("cdda.cue");
    let meta = discforge_core::convert::inspect(&cue).unwrap();
    assert_eq!(meta.source_format, "bin-cue");
    assert!(meta.total_sectors > 0);
    let tracks: Vec<_> = meta.tracks().collect();
    assert!(!tracks.is_empty());
    assert!(
        tracks.iter().all(|t| t.mode == TrackMode::Audio),
        "cdda.cue should contain only audio tracks"
    );
}

#[test]
fn libcdio_isofs_m1_cue_parses() {
    let cue = require_fixture!("isofs-m1.cue");
    let meta = discforge_core::convert::inspect(&cue).unwrap();
    assert!(meta.total_sectors > 0);
    let tracks: Vec<_> = meta.tracks().collect();
    assert!(!tracks.is_empty());
    assert!(tracks.iter().any(|t| t.mode == TrackMode::Mode1));
}

#[test]
fn libcdio_p1_cue_parses() {
    let cue = require_fixture!("p1.cue");
    match discforge_core::convert::inspect(&cue) {
        Ok(meta) => {
            assert!(meta.total_sectors > 0);
        }
        Err(discforge_core::Error::Invalid(msg))
            if msg.contains("cannot open") && msg.contains("BOING") =>
        {
            eprintln!(
                "skip: p1.cue references BOING.BIN but the fixture ships as p1.bin; \
                 create data/libcdio/boing.bin as a copy or symlink of p1.bin to run this test"
            );
        }
        Err(e) => panic!("unexpected error parsing p1.cue: {}", e),
    }
}

#[test]
fn libcdio_p1_cue_layout_with_companion() {
    let cue = require_fixture!("p1.cue");
    let bin = require_fixture!("p1.bin");
    let dir = tempdir().unwrap();
    let cue_copy = dir.path().join("p1.cue");
    let bin_copy = dir.path().join("BOING.BIN");
    fs::copy(&cue, &cue_copy).unwrap();
    fs::copy(&bin, &bin_copy).unwrap();
    let meta = discforge_core::convert::inspect(&cue_copy).unwrap();
    assert_eq!(meta.total_sectors, 302);
    let tracks: Vec<_> = meta.tracks().collect();
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0].pregap, 75);
    assert_eq!(tracks[0].length, 75);
    assert_eq!(tracks[1].pregap, 75);
    assert_eq!(tracks[1].length, 77);
}

// ---- ECC verification on real data --------------------------------------

#[test]
fn libcdio_isofs_m1_bin_edc_p_q_pass() {
    // isofs-m1.bin was produced by a real tool (genisoimage / similar).
    // Its EDC, P-parity, and Q-parity must match standard ECMA-130
    // computation, or our math is wrong.
    let cue = require_fixture!("isofs-m1.cue");
    let meta = discforge_core::convert::inspect(&cue).unwrap();
    let mut src = source::open(&cue).unwrap();

    let mut buf = vec![Sector::default(); 64];
    let total = meta.total_sectors;
    let mut lba = 0u32;
    let mut checked = 0u32;
    while lba < total {
        let n = src.read_sectors(lba, &mut buf).unwrap();
        if n == 0 {
            break;
        }
        for (i, sector) in buf.iter().take(n).enumerate() {
            let result = ecc::verify_mode1(&sector.bytes);
            assert!(
                result.edc_ok,
                "EDC mismatch at LBA {} — our EDC math may be wrong",
                lba + i as u32
            );
            assert!(
                result.p_ok,
                "P-parity mismatch at LBA {} — our P-parity math may be wrong",
                lba + i as u32
            );
            assert!(
                result.q_ok,
                "Q-parity mismatch at LBA {} — our Q-parity math may be wrong",
                lba + i as u32
            );
            checked += 1;
        }
        lba += n as u32;
    }
    assert!(checked > 0, "no data sectors verified");
    eprintln!("verified {} sectors from isofs-m1.bin", checked);
}

// ---- ISO reading --------------------------------------------------------

#[test]
fn libcdio_copying_iso_parses() {
    let iso = require_fixture!("copying.iso");
    let meta = discforge_core::convert::inspect(&iso).unwrap();
    assert_eq!(meta.source_format, "iso");
    assert!(meta.total_sectors > 0);
    assert!(meta.is_single_track());
}

#[test]
fn libcdio_joliet_iso_parses() {
    let iso = require_fixture!("joliet.iso");
    let meta = discforge_core::convert::inspect(&iso).unwrap();
    assert!(meta.total_sectors > 0);
}

// ---- Round-trip against real data ---------------------------------------

#[test]
fn libcdio_copying_iso_roundtrip_via_bincue() {
    let iso_in = require_fixture!("copying.iso");
    let dir = tempdir().unwrap();
    let cue = dir.path().join("mid.cue");
    let iso_out = dir.path().join("out.iso");

    let progress = discforge_core::ProgressHandle::silent();
    convert(
        &ConvertRequest {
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
        },
        &progress,
    )
    .unwrap();

    convert(
        &ConvertRequest {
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
        },
        &progress,
    )
    .unwrap();

    let original = fs::read(&iso_in).unwrap();
    let roundtrip = fs::read(&iso_out).unwrap();
    assert_eq!(
        original, roundtrip,
        "copying.iso must round-trip byte-identically"
    );
}

#[test]
fn libcdio_isofs_m1_bin_to_iso_roundtrip() {
    // isofs-m1.bin is raw 2352; converting to ISO strips to user data.
    // Converting back synthesizes headers + EDC/ECC; user data must match.
    let cue = require_fixture!("isofs-m1.cue");
    let dir = tempdir().unwrap();
    let iso_mid = dir.path().join("mid.iso");
    let cue_out = dir.path().join("back.cue");

    let progress = discforge_core::ProgressHandle::silent();
    convert(
        &ConvertRequest {
            src: cue.clone(),
            dst: iso_mid.clone(),
            target_format: None,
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

    convert(
        &ConvertRequest {
            src: iso_mid.clone(),
            dst: cue_out.clone(),
            target_format: Some("bin-cue".into()),
            allow_lossy: true,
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

    // Compare user data at the same LBA between the original .bin and our
    // freshly-written .bin.
    let bin_out = cue_out.with_extension("bin");
    let orig = fs::read(cue.with_extension("bin")).unwrap();
    let ours = fs::read(&bin_out).unwrap();
    assert_eq!(orig.len(), ours.len(), "BIN size mismatch");

    let sectors = orig.len() / 2352;
    for s in 0..sectors {
        let base = s * 2352;
        assert_eq!(
            &orig[base + 16..base + 16 + 2048],
            &ours[base + 16..base + 16 + 2048],
            "user data mismatch at sector {}",
            s
        );
    }
}

// ---- Extraction from real audio ----------------------------------------

#[test]
fn libcdio_cdda_extract_track1_wav() {
    let cue = require_fixture!("cdda.cue");
    let dir = tempdir().unwrap();
    let wav = dir.path().join("track01.wav");

    discforge_core::extract::extract(
        &discforge_core::ExtractRequest {
            src: cue,
            track: 1,
            output: wav.clone(),
            raw: false,
            cooked: false,
            cue_encoding: discforge_core::CueEncoding::Auto,
        },
        &discforge_core::ProgressHandle::silent(),
    )
    .unwrap();

    let bytes = fs::read(&wav).unwrap();
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WAVE");
    assert!(bytes.len() > 44);
}

// ---- Negative tests -----------------------------------------------------

#[test]
fn libcdio_bad_msf_rejected() {
    let Some(cue) = fixture_path("bad-msf-1.cue") else {
        eprintln!("skip: bad-msf-1.cue not present");
        return;
    };
    let result = discforge_core::convert::inspect(&cue);
    assert!(
        result.is_err(),
        "bad-msf-1.cue should be rejected by the CUE parser"
    );
}

fn nrg_magic(path: &std::path::Path) -> Option<[u8; 4]> {
    // NRG footer is at the end: last 12 bytes if NER5, last 8 bytes if NERO.
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let size = f.metadata().ok()?.len();
    if size < 12 {
        return None;
    }
    f.seek(SeekFrom::End(-12)).ok()?;
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic).ok()?;
    if &magic == b"NER5" {
        return Some(magic);
    }
    f.seek(SeekFrom::End(-8)).ok()?;
    f.read_exact(&mut magic).ok()?;
    Some(magic)
}

fn is_real_nrg(path: &std::path::Path) -> bool {
    match nrg_magic(path) {
        Some(m) => &m == b"NERO" || &m == b"NER5",
        None => false,
    }
}

#[test]
fn libcdio_nrg_fixtures_are_valid_or_absent() {
    // Diagnostic: tells us at a glance whether the fixtures are real NRGs.
    for name in ["p1.nrg", "videocd.nrg"] {
        if let Some(p) = fixture_path(name) {
            match nrg_magic(&p) {
                Some(m) => {
                    let as_str = String::from_utf8_lossy(&m);
                    let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                    eprintln!("{}: {} bytes, magic = {:02x?} ({})", name, size, m, as_str);
                }
                None => eprintln!("{}: fewer than 4 bytes", name),
            }
        } else {
            eprintln!("{}: absent", name);
        }
    }
}

#[test]
fn libcdio_p1_nrg_parses() {
    let nrg = match fixture_path("p1.nrg") {
        Some(p) if is_real_nrg(&p) => p,
        Some(_) => {
            eprintln!("skip: p1.nrg is not a real NRG container (no NERO/NER5 magic)");
            return;
        }
        None => {
            eprintln!("skip: p1.nrg not present");
            return;
        }
    };
    let meta = discforge_core::convert::inspect(&nrg).unwrap();
    assert_eq!(meta.source_format, "nrg");
    assert!(meta.total_sectors > 0, "p1.nrg total_sectors should be > 0");
    let tracks: Vec<_> = meta.tracks().collect();
    assert!(!tracks.is_empty(), "p1.nrg should have at least one track");
}

#[test]
fn libcdio_videocd_nrg_parses() {
    let nrg = match fixture_path("videocd.nrg") {
        Some(p) if is_real_nrg(&p) => p,
        Some(_) => {
            eprintln!("skip: videocd.nrg is not a real NRG container");
            return;
        }
        None => {
            eprintln!("skip: videocd.nrg not present");
            return;
        }
    };
    let meta = discforge_core::convert::inspect(&nrg).unwrap();
    assert_eq!(meta.source_format, "nrg");
    assert!(meta.total_sectors > 0);
    assert!(meta.tracks().count() >= 1);
}

#[test]
fn libcdio_p1_nrg_to_bincue_roundtrip() {
    let nrg = match fixture_path("p1.nrg") {
        Some(p) if is_real_nrg(&p) => p,
        Some(_) => {
            eprintln!("skip: p1.nrg is not a real NRG container");
            return;
        }
        None => {
            eprintln!("skip: p1.nrg not present");
            return;
        }
    };
    let dir = tempdir().unwrap();
    let cue = dir.path().join("mid.cue");

    let progress = discforge_core::ProgressHandle::silent();
    convert(
        &ConvertRequest {
            src: nrg.clone(),
            dst: cue.clone(),
            target_format: Some("bin-cue".into()),
            allow_lossy: true,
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

    let meta_in = discforge_core::convert::inspect(&nrg).unwrap();
    let meta_out = discforge_core::convert::inspect(&cue).unwrap();
    assert_eq!(
        meta_in.total_sectors, 302,
        "p1.nrg program area is 302 sectors"
    );
    assert_eq!(meta_out.total_sectors, 302);
    let tracks: Vec<_> = meta_out.tracks().collect();
    assert_eq!(tracks[0].pregap, 150);
    assert_eq!(tracks[0].length, 75);
    assert_eq!(tracks[1].pregap, 75);
    assert_eq!(tracks[1].length, 2);

    // The program area of p1.nrg is byte-identical to p1.bin.
    if let Some(expected) = fixture_path("p1.bin") {
        let out = fs::read(cue.with_extension("bin")).unwrap();
        let expected = fs::read(expected).unwrap();
        assert_eq!(out, expected, "p1.nrg -> BIN/CUE must reproduce p1.bin");
    }
}

#[test]
fn libcdio_videocd_nrg_layout_and_payload() {
    let nrg = match fixture_path("videocd.nrg") {
        Some(p) if is_real_nrg(&p) => p,
        Some(_) => {
            eprintln!("skip: videocd.nrg is not a real NRG container");
            return;
        }
        None => {
            eprintln!("skip: videocd.nrg not present");
            return;
        }
    };
    let meta = discforge_core::convert::inspect(&nrg).unwrap();
    assert_eq!(meta.total_sectors, 1126);
    let tracks: Vec<_> = meta.tracks().collect();
    assert_eq!(tracks.len(), 5);
    assert_eq!(tracks[0].length, 676);
    assert_eq!(tracks[1].length, 75);
    assert_eq!(tracks[4].length, 225);
    assert!(tracks.iter().all(|t| t.mode == TrackMode::Mode2Form2));
    assert!(tracks.iter().all(|t| t.file_sector_size == 2336));

    let dir = tempdir().unwrap();
    let cue = dir.path().join("vcd.cue");
    let progress = discforge_core::ProgressHandle::silent();
    convert(
        &ConvertRequest {
            src: nrg.clone(),
            dst: cue.clone(),
            target_format: Some("bin-cue".into()),
            allow_lossy: true,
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
    let out = fs::read(cue.with_extension("bin")).unwrap();
    assert_eq!(out.len(), 1126 * 2352);
    let nrg_data = fs::read(&nrg).unwrap();
    // Each 2336-byte source payload is wrapped as sync+header (16 bytes) +
    // the original 2336-byte Mode 2 payload.
    for i in 0..1126usize {
        assert_eq!(
            &out[i * 2352 + 16..(i + 1) * 2352],
            &nrg_data[i * 2336..(i + 1) * 2336],
            "videocd payload mismatch at sector {}",
            i
        );
    }
}
