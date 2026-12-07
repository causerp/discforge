//! Format-level tests: byte-preserving round-trips, reference-shaped
//! descriptors, raw-sector sniffing, CUE semantics, and negative cases.

use discforge_core::{ConvertRequest, CueEncoding, Error, convert, source};
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::tempdir;

fn pattern(sectors: u32, seed: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(sectors as usize * 2352);
    for i in 0..sectors as usize {
        for j in 0..2352 {
            out.push(((i * 2352 + j + seed) % 256) as u8);
        }
    }
    out
}

fn write_cue(dir: &Path, name: &str, bin_name: &str, cue: &str) -> PathBuf {
    let bin = dir.join(bin_name);
    fs::write(&bin, pattern(90, 0)).unwrap();
    let cue_path = dir.join(name);
    fs::write(&cue_path, cue).unwrap();
    cue_path
}

fn pregap_cue(dir: &Path) -> PathBuf {
    // 90 sectors: track 1 embedded pregap 10 + data 65; track 2 pregap 5 +
    // data 10. MSF values are absolute (00:02:00 = LBA 0).
    write_cue(
        dir,
        "src.cue",
        "src.bin",
        "\
FILE \"src.bin\" BINARY
  TRACK 01 MODE1/2352
    INDEX 00 00:02:00
    INDEX 01 00:02:10
  TRACK 02 AUDIO
    INDEX 00 00:03:00
    INDEX 01 00:03:05
",
    )
}

fn generated_pregap_cue(dir: &Path) -> PathBuf {
    // 15 sectors: track 1 data 10; track 2 generated pregap 5 + data 5.
    let bin = dir.join("gen.bin");
    fs::write(&bin, pattern(15, 7)).unwrap();
    let cue = dir.join("gen.cue");
    fs::write(
        &cue,
        "\
FILE \"gen.bin\" BINARY
  TRACK 01 AUDIO
    INDEX 01 00:02:00
  TRACK 02 AUDIO
    PREGAP 00:00:05
    INDEX 01 00:02:10
",
    )
    .unwrap();
    cue
}

fn run(src: PathBuf, dst: PathBuf, to: &str, lossy: bool) -> discforge_core::ConversionReport {
    let progress = discforge_core::ProgressHandle::silent();
    convert(
        &ConvertRequest {
            src,
            dst,
            target_format: Some(to.into()),
            allow_lossy: lossy,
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

fn bin_of(cue: &Path) -> Vec<u8> {
    fs::read(cue.with_extension("bin")).unwrap()
}

/// Read the normalized sector stream (including synthesized pregap/postgap)
/// so generated-gap sources can be compared with their converted output.
fn read_all(cue: &Path) -> Vec<u8> {
    let mut src = source::open(cue).unwrap();
    let total = src.metadata().total_sectors;
    let mut out = Vec::with_capacity(total as usize * 2352);
    let mut buf = vec![discforge_core::Sector::default(); 64];
    let mut lba = 0;
    while lba < total {
        let n = src.read_sectors(lba, &mut buf).unwrap();
        if n == 0 {
            break;
        }
        for s in buf.iter().take(n) {
            out.extend_from_slice(&s.bytes);
        }
        lba += n as u32;
    }
    out
}

#[test]
fn ccd_roundtrip_preserves_embedded_pregap_bytes() {
    let dir = tempdir().unwrap();
    let cue = pregap_cue(dir.path());
    let ccd = dir.path().join("out.ccd");
    let back = dir.path().join("back.cue");

    run(cue.clone(), ccd.clone(), "ccd", false);
    assert!(ccd.exists() && ccd.with_extension("img").exists());
    run(ccd, back.clone(), "bin-cue", false);

    assert_eq!(bin_of(&cue), bin_of(&back), "CCD must preserve all sectors");
    let meta = discforge_core::convert::inspect(&back).unwrap();
    let tracks: Vec<_> = meta.tracks().collect();
    assert_eq!(tracks[0].pregap, 10);
    assert_eq!(tracks[0].length, 65);
    assert_eq!(tracks[1].pregap, 5);
    assert_eq!(tracks[1].length, 10);
}

#[test]
fn ccd_mode2_track_stays_mixed() {
    use discforge_core::util::ecc;
    use discforge_core::util::sector::write_mode2_sync_header;

    let dir = tempdir().unwrap();
    let mut img = vec![0u8; 2 * 2352];
    // Sector 0: Mode 2 Form 1.
    let mut s0 = [0u8; 2352];
    write_mode2_sync_header(&mut s0, 0);
    s0[18] = 0x08;
    for i in 0..2048 {
        s0[24 + i] = (i as u8).wrapping_mul(3);
    }
    ecc::generate_mode2_form1(&mut s0);
    img[0..2352].copy_from_slice(&s0);
    // Sector 1: Mode 2 Form 2.
    let mut s1 = [0u8; 2352];
    write_mode2_sync_header(&mut s1, 1);
    s1[18] = 0x20;
    for i in 0..2324 {
        s1[24 + i] = (i as u8).wrapping_add(9);
    }
    ecc::generate_mode2_form2(&mut s1);
    img[2352..].copy_from_slice(&s1);
    fs::write(dir.path().join("mixed.img"), &img).unwrap();
    fs::write(
        dir.path().join("mixed.ccd"),
        "\
[CloneCD]
Version=3
[Disc]
TocEntries=4
Sessions=1
[Session 1]
PreGapMode=2
PreGapSubC=0
[Entry 0]
Session=1
Point=0xa0
Control=0x04
ALBA=-150
PMin=1
PSec=0x20
PFrame=0
PLBA=-150
[Entry 1]
Session=1
Point=0xa1
Control=0x04
ALBA=-150
PMin=1
PSec=0
PFrame=0
PLBA=-150
[Entry 2]
Session=1
Point=0xa2
Control=0x04
ALBA=-150
PMin=0
PSec=0
PFrame=2
PLBA=2
[Entry 3]
Session=1
Point=1
Control=0x04
ALBA=-150
PMin=0
PSec=2
PFrame=0
PLBA=0
[TRACK 1]
MODE=2
INDEX 1=0
",
    )
    .unwrap();
    let meta = discforge_core::convert::inspect(&dir.path().join("mixed.ccd")).unwrap();
    assert_eq!(
        meta.tracks().next().unwrap().mode,
        discforge_core::TrackMode::Mode2
    );
    let mut src = source::open(&dir.path().join("mixed.ccd")).unwrap();
    let mut buf = vec![discforge_core::Sector::default(); 2];
    src.read_sectors(0, &mut buf).unwrap();
    assert!(ecc::verify_mode2_form1(&buf[0].bytes).edc_ok);
    assert!(ecc::verify_mode2_form1(&buf[0].bytes).p_ok);
    assert!(ecc::verify_mode2_form2(&buf[1].bytes).edc_ok);
}

#[test]
fn ccd_writer_synthesizes_subchannel() {
    let dir = tempdir().unwrap();
    let cue = pregap_cue(dir.path());
    let ccd = dir.path().join("out.ccd");
    run(cue, ccd.clone(), "ccd", false);
    let sub = fs::read(ccd.with_extension("sub")).unwrap();
    assert_eq!(sub.len(), 90 * 96);

    // Sector 0 is inside track 1's 10-sector pregap: P is high, Q is
    // index 0 with a relative position of 00:00:10.
    assert_eq!(&sub[0..12], &[0xFF; 12]);
    assert_eq!(
        &sub[12..22],
        &[0x41, 0x01, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x02, 0x00]
    );
    assert_eq!(crc16(&sub[12..22]), u16::from_be_bytes([sub[22], sub[23]]));

    // Sector 10 is the track 1 data start: P high, index 1, relative 0.
    let s10 = &sub[10 * 96..11 * 96];
    assert_eq!(&s10[0..12], &[0xFF; 12]);
    assert_eq!(
        &s10[12..22],
        &[0x41, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x10]
    );

    // Sector 75 starts track 2's pregap: index 0, relative 00:00:05.
    let s75 = &sub[75 * 96..76 * 96];
    assert_eq!(
        &s75[12..22],
        &[0x01, 0x02, 0x00, 0x00, 0x00, 0x05, 0x00, 0x00, 0x03, 0x00]
    );
}

fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc ^ 0xFFFF
}

#[test]
fn ccd_reference_shaped_descriptor_parses() {
    let dir = tempdir().unwrap();
    let img = dir.path().join("ref.img");
    fs::write(&img, pattern(90, 0)).unwrap();
    let ccd = dir.path().join("ref.ccd");
    fs::write(
        &ccd,
        "\
[CloneCD]
Version=3

[Disc]
TocEntries=5
Sessions=1
DataTracksScrambled=0
CDTextLength=0

[Session 1]
PreGapMode=1
PreGapSubC=1

[Entry 0]
Session=1
Point=0xa0
ADR=0x01
Control=0x04
TrackNo=0
ALBA=-150
PMin=1
PSec=0
PFrame=0
PLBA=-150

[Entry 1]
Session=1
Point=0xa1
ADR=0x01
Control=0x00
TrackNo=0
ALBA=-150
PMin=2
PSec=0
PFrame=0
PLBA=2

[Entry 2]
Session=1
Point=0xa2
ADR=0x01
Control=0x00
TrackNo=0
ALBA=-150
PMin=0
PSec=4
PFrame=2
PLBA=90

[Entry 3]
Session=1
Point=1
ADR=0x01
Control=0x04
TrackNo=0
ALBA=-150
PMin=0
PSec=2
PFrame=10
PLBA=10

[Entry 4]
Session=1
Point=2
ADR=0x01
Control=0x00
TrackNo=0
ALBA=-150
PMin=0
PSec=3
PFrame=5
PLBA=80

[TRACK 1]
MODE=1
INDEX 0=0
INDEX 1=10

[TRACK 2]
MODE=0
INDEX 0=75
INDEX 1=80
",
    )
    .unwrap();

    let meta = discforge_core::convert::inspect(&ccd).unwrap();
    assert_eq!(meta.total_sectors, 90);
    let tracks: Vec<_> = meta.tracks().collect();
    assert_eq!(tracks[0].pregap, 10);
    assert_eq!(tracks[0].length, 65);
    assert_eq!(tracks[1].pregap, 5);
    assert_eq!(tracks[1].length, 10);

    let mut src = source::open(&ccd).unwrap();
    let mut buf = vec![discforge_core::Sector::default(); 3];
    src.read_sectors(10, &mut buf).unwrap();
    let expected = pattern(90, 0);
    assert_eq!(buf[0].bytes.as_slice(), &expected[10 * 2352..11 * 2352]);
    assert_eq!(buf[2].bytes.as_slice(), &expected[12 * 2352..13 * 2352]);
}

#[test]
fn mds_output_is_binary_v1_and_roundtrips() {
    let dir = tempdir().unwrap();
    let cue = generated_pregap_cue(dir.path());
    let mds = dir.path().join("out.mds");
    let back = dir.path().join("back.cue");

    run(cue.clone(), mds.clone(), "mds", false);
    let bytes = fs::read(&mds).unwrap();
    assert_eq!(&bytes[0..16], b"MEDIA DESCRIPTOR");
    assert_eq!(bytes[16], 1);
    assert!(mds.with_extension("mdf").exists());
    // Track 1 starts at 0: 0-based MSF 00:00:00, absolute 00:02:00.
    let tb = 112 + 3 * 80;
    assert_eq!(&bytes[tb + 5..tb + 8], &[0, 0, 0]);
    assert_eq!(&bytes[tb + 9..tb + 12], &[0, 2, 0]);
    // Track 2 starts at 10: 0-based 00:00:10, absolute 00:02:10.
    let tb2 = tb + 80;
    assert_eq!(&bytes[tb2 + 5..tb2 + 8], &[0, 0, 10]);
    assert_eq!(&bytes[tb2 + 9..tb2 + 12], &[0, 2, 10]);

    run(mds, back.clone(), "bin-cue", false);
    let meta = discforge_core::convert::inspect(&back).unwrap();
    let tracks: Vec<_> = meta.tracks().collect();
    assert_eq!(tracks[0].length, 10);
    assert_eq!(tracks[1].pregap, 5);
    assert_eq!(tracks[1].length, 5);
    // The source has generated pregap zeros, which MDS records as a count and
    // the reader synthesizes again; every stored sector must match.
    assert_eq!(read_all(&cue), bin_of(&back));
}

#[test]
fn mds_preserves_embedded_pregap_bytes() {
    let dir = tempdir().unwrap();
    let cue = pregap_cue(dir.path());
    let mds = dir.path().join("pregap.mds");
    let back = dir.path().join("back.cue");
    // Embedded INDEX 00 bytes are now stored in the MDF, so this is lossless.
    run(cue.clone(), mds.clone(), "mds", false);
    run(mds, back.clone(), "bin-cue", false);
    assert_eq!(bin_of(&cue), bin_of(&back));
    let meta = discforge_core::convert::inspect(&back).unwrap();
    let tracks: Vec<_> = meta.tracks().collect();
    assert_eq!(tracks[0].pregap, 10);
    assert_eq!(tracks[1].pregap, 5);
}

#[test]
fn mds_reference_binary_descriptor_parses() {
    let dir = tempdir().unwrap();
    let mds = dir.path().join("ref.mds");
    let mdf = dir.path().join("ref.mdf");
    let data = pattern(10, 3);
    fs::write(&mdf, &data).unwrap();

    let mut out = vec![0u8; 88 + 24 + 4 * 80 + 8 + 16 + 20];
    out[0..16].copy_from_slice(b"MEDIA DESCRIPTOR");
    out[16] = 1;
    out[17] = 5;
    out[20..22].copy_from_slice(&1u16.to_le_bytes());
    out[80..84].copy_from_slice(&88u32.to_le_bytes());
    let so = 88;
    out[so..so + 4].copy_from_slice(&(-150i32).to_le_bytes());
    out[so + 4..so + 8].copy_from_slice(&160i32.to_le_bytes());
    out[so + 8..so + 10].copy_from_slice(&1u16.to_le_bytes());
    out[so + 10] = 4;
    out[so + 11] = 3;
    out[so + 12..so + 14].copy_from_slice(&1u16.to_le_bytes());
    out[so + 14..so + 16].copy_from_slice(&1u16.to_le_bytes());
    out[so + 20..so + 24].copy_from_slice(&112u32.to_le_bytes());
    let track_block = 112 + 3 * 80;
    out[track_block] = 0xAA;
    out[track_block + 2] = 0x14;
    out[track_block + 3] = 1;
    out[track_block + 4] = 1;
    out[track_block + 12..track_block + 16].copy_from_slice(&432u32.to_le_bytes());
    out[track_block + 16..track_block + 18].copy_from_slice(&2352u16.to_le_bytes());
    out[track_block + 48..track_block + 52].copy_from_slice(&1u32.to_le_bytes());
    out[track_block + 52..track_block + 56].copy_from_slice(&440u32.to_le_bytes());
    out[432..436].copy_from_slice(&150u32.to_le_bytes());
    out[436..440].copy_from_slice(&10u32.to_le_bytes());
    out[440..444].copy_from_slice(&456u32.to_le_bytes());
    out[456..464].copy_from_slice(b"ref.mdf\0");
    fs::write(&mds, out).unwrap();

    let meta = discforge_core::convert::inspect(&mds).unwrap();
    assert_eq!(meta.total_sectors, 160);
    let tracks: Vec<_> = meta.tracks().collect();
    assert_eq!(tracks[0].pregap, 150);
    assert_eq!(tracks[0].length, 10);
    assert_eq!(tracks[0].file_sector_size, 2352);

    let mut src = source::open(&mds).unwrap();
    let mut buf = vec![discforge_core::Sector::default(); 2];
    // Pregap is synthesized as zero sectors.
    src.read_sectors(0, &mut buf).unwrap();
    assert_eq!(buf[0].bytes, [0u8; 2352]);
    // Data comes from the MDF.
    src.read_sectors(150, &mut buf).unwrap();
    assert_eq!(buf[0].bytes.as_slice(), &data[0..2352]);
}

#[test]
fn mds_interleaved_subchannel_2448_parses() {
    let dir = tempdir().unwrap();
    let mds = dir.path().join("sub.mds");
    let mdf = dir.path().join("sub.mdf");
    let mut data = vec![0u8; 10 * 2448];
    for s in 0..10usize {
        for j in 0..2352 {
            data[s * 2448 + j] = ((s * 2352 + j + 1) % 256) as u8;
        }
        data[s * 2448 + 2352] = 0x42;
        data[s * 2448 + 2353] = s as u8;
    }
    fs::write(&mdf, &data).unwrap();

    let mut out = vec![0u8; 464];
    out[0..16].copy_from_slice(b"MEDIA DESCRIPTOR");
    out[16] = 1;
    out[17] = 5;
    out[20..22].copy_from_slice(&1u16.to_le_bytes());
    out[80..84].copy_from_slice(&88u32.to_le_bytes());
    let so = 88;
    out[so..so + 4].copy_from_slice(&(-150i32).to_le_bytes());
    out[so + 4..so + 8].copy_from_slice(&160i32.to_le_bytes());
    out[so + 8..so + 10].copy_from_slice(&1u16.to_le_bytes());
    out[so + 10] = 4;
    out[so + 11] = 3;
    out[so + 12..so + 14].copy_from_slice(&1u16.to_le_bytes());
    out[so + 14..so + 16].copy_from_slice(&1u16.to_le_bytes());
    out[so + 20..so + 24].copy_from_slice(&112u32.to_le_bytes());
    let tb = 112 + 3 * 80;
    out[tb] = 0xEC; // Mode 2 Form 1 variant
    out[tb + 1] = 8; // interleaved subchannel
    out[tb + 2] = 0x14;
    out[tb + 4] = 1;
    out[tb + 12..tb + 16].copy_from_slice(&432u32.to_le_bytes());
    out[tb + 16..tb + 18].copy_from_slice(&2448u16.to_le_bytes());
    out[tb + 48..tb + 52].copy_from_slice(&1u32.to_le_bytes());
    out[tb + 52..tb + 56].copy_from_slice(&440u32.to_le_bytes());
    out[432..436].copy_from_slice(&150u32.to_le_bytes());
    out[436..440].copy_from_slice(&10u32.to_le_bytes());
    out[440..444].copy_from_slice(&456u32.to_le_bytes());
    out[456..464].copy_from_slice(b"sub.mdf\0");
    fs::write(&mds, out).unwrap();

    let meta = discforge_core::convert::inspect(&mds).unwrap();
    assert!(meta.subchannel_present);
    assert_eq!(meta.total_sectors, 160);
    let tracks: Vec<_> = meta.tracks().collect();
    assert_eq!(tracks[0].mode, discforge_core::TrackMode::Mode2Form1);
    assert_eq!(tracks[0].pregap, 150);
    assert_eq!(tracks[0].length, 10);

    let mut src = source::open(&mds).unwrap();
    let mut buf = vec![discforge_core::Sector::default(); 1];
    src.read_sectors(150, &mut buf).unwrap();
    assert_eq!(buf[0].bytes.as_slice(), &data[0..2352]);
    let mut sub = vec![discforge_core::SubchannelSector::default(); 1];
    src.read_subchannel(150, &mut sub).unwrap();
    assert_eq!(sub[0].bytes[0], 0x42);
    assert_eq!(sub[0].bytes[1], 0);

    // Rewriting the MDS must preserve both the main channel and the 96-byte
    // subchannel (the writer used to reject this).
    let rewritten = dir.path().join("rewritten.mds");
    let back = dir.path().join("back.cue");
    run(mds.clone(), rewritten.clone(), "mds", false);
    run(rewritten, back.clone(), "bin-cue", false);
    let mut src_bin = source::open(&mds).unwrap();
    let mut back_src = source::open(&back).unwrap();
    let mut a = vec![discforge_core::Sector::default(); 1];
    let mut b = vec![discforge_core::Sector::default(); 1];
    let mut sa = vec![discforge_core::SubchannelSector::default(); 1];
    let mut sb = vec![discforge_core::SubchannelSector::default(); 1];
    src_bin.read_sectors(150, &mut a).unwrap();
    back_src.read_sectors(150, &mut b).unwrap();
    assert_eq!(a[0].bytes, b[0].bytes);
    src_bin.read_subchannel(150, &mut sa).unwrap();
    back_src.read_subchannel(150, &mut sb).unwrap();
    assert_eq!(sa[0].bytes, sb[0].bytes);
}

#[test]
fn mds_v2_is_rejected_clearly() {
    let dir = tempdir().unwrap();
    let mds = dir.path().join("v2.mds");
    let mut bytes = vec![0u8; 128];
    bytes[0..16].copy_from_slice(b"MEDIA DESCRIPTOR");
    bytes[16] = 2;
    fs::write(&mds, bytes).unwrap();
    match discforge_core::convert::inspect(&mds) {
        Err(Error::Unsupported(msg)) => assert!(msg.contains("MDS v2")),
        other => panic!("expected unsupported MDS v2, got {:?}", other),
    }
}

#[test]
fn nrg_writer_emits_lead_in_and_roundtrips() {
    let dir = tempdir().unwrap();
    let cue = pregap_cue(dir.path());
    let nrg = dir.path().join("out.nrg");
    let back = dir.path().join("back.cue");

    run(cue.clone(), nrg.clone(), "nrg", false);
    let bytes = fs::read(&nrg).unwrap();
    assert_eq!(&bytes[bytes.len() - 12..bytes.len() - 8], b"NER5");
    assert!(contains(&bytes, b"CUEX"));
    assert!(contains(&bytes, b"DAOX"));
    // 90 program sectors + 150 lead-in sectors, plus the descriptor chunk
    // chain. The data area must be exactly 240 sectors before the first chunk.
    let footer = u64::from_be_bytes(bytes[bytes.len() - 8..].try_into().unwrap());
    assert_eq!(footer, (150 + 90) * 2352);

    run(nrg, back.clone(), "bin-cue", false);
    assert_eq!(bin_of(&cue), bin_of(&back));
    let meta = discforge_core::convert::inspect(&back).unwrap();
    let tracks: Vec<_> = meta.tracks().collect();
    assert_eq!(tracks[0].pregap, 10);
    assert_eq!(tracks[1].pregap, 5);
}

#[test]
fn nrg_etn2_32_byte_entries_parse() {
    let dir = tempdir().unwrap();
    let nrg = dir.path().join("etn2.nrg");
    let mut data = Vec::new();
    // Two TAO tracks, 2 and 3 sectors of 2336-byte Mode 2 Form 2 payload.
    for s in 0..2usize {
        for j in 0..2336 {
            data.push(((s * 2336 + j + 3) % 256) as u8);
        }
    }
    for s in 0..3usize {
        for j in 0..2336 {
            data.push(((s * 2336 + j + 9) % 256) as u8);
        }
    }
    let data_len = data.len() as u64;
    let mut etn = Vec::new();
    let mut off = 0u64;
    for (len_sectors, start_lba) in [(2u64, 0u32), (3, 2)] {
        etn.extend_from_slice(&off.to_be_bytes());
        etn.extend_from_slice(&(len_sectors * 2336).to_be_bytes());
        etn.extend_from_slice(&3u32.to_be_bytes()); // Mode 2 Form 2 / 2336
        etn.extend_from_slice(&start_lba.to_be_bytes());
        etn.extend_from_slice(&0u32.to_be_bytes());
        etn.extend_from_slice(&(len_sectors as u32).to_be_bytes());
        off += len_sectors * 2336;
    }
    data.extend_from_slice(b"ETN2");
    data.extend_from_slice(&(etn.len() as u32).to_be_bytes());
    data.extend_from_slice(&etn);
    data.extend_from_slice(b"MTYP");
    data.extend_from_slice(&4u32.to_be_bytes());
    data.extend_from_slice(&1u32.to_be_bytes());
    data.extend_from_slice(b"END!");
    data.extend_from_slice(&0u32.to_be_bytes());
    data.extend_from_slice(b"NER5");
    data.extend_from_slice(&data_len.to_be_bytes());
    fs::write(&nrg, data).unwrap();

    let meta = discforge_core::convert::inspect(&nrg).unwrap();
    assert_eq!(meta.total_sectors, 5);
    let tracks: Vec<_> = meta.tracks().collect();
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0].length, 2);
    assert_eq!(tracks[1].length, 3);
    assert!(
        tracks
            .iter()
            .all(|t| t.mode == discforge_core::TrackMode::Mode2Form2)
    );
    assert!(tracks.iter().all(|t| t.file_sector_size == 2336));
}

#[test]
fn raw_iso_is_sniffed_and_converts_to_cooked() {
    let dir = tempdir().unwrap();
    let iso = dir.path().join("original.iso");
    let payload = pattern(20, 11);
    // Write 2048-byte sectors from the pattern.
    let mut cooked = Vec::with_capacity(20 * 2048);
    for i in 0..20usize {
        cooked.extend_from_slice(&payload[i * 2352 + 16..i * 2352 + 16 + 2048]);
    }
    fs::write(&iso, &cooked).unwrap();

    let cue = dir.path().join("raw.cue");
    run(iso.clone(), cue.clone(), "bin-cue", false);
    let raw_bin = bin_of(&cue);
    let raw_iso = dir.path().join("raw.iso");
    fs::write(&raw_iso, &raw_bin).unwrap();

    let meta = discforge_core::convert::inspect(&raw_iso).unwrap();
    assert_eq!(meta.source_format, "iso");
    assert_eq!(meta.total_sectors, 20);
    assert_eq!(meta.sessions[0].tracks[0].file_sector_size, 2352);

    let cooked_out = dir.path().join("cooked.iso");
    run(raw_iso, cooked_out.clone(), "iso", false);
    assert_eq!(fs::read(cooked_out).unwrap(), cooked);
}

#[test]
fn bare_bin_is_single_track_and_convertible() {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/libcdio/isofs-m1.bin");
    if !source.exists() {
        eprintln!("skip: isofs-m1.bin not present");
        return;
    }
    let raw = fs::read(source).unwrap();
    let dir = tempdir().unwrap();
    let bin = dir.path().join("bare.bin");
    fs::write(&bin, &raw).unwrap();
    let meta = discforge_core::convert::inspect(&bin).unwrap();
    assert_eq!(meta.total_sectors, 302);
    let cue = dir.path().join("converted.cue");
    run(bin, cue.clone(), "bin-cue", false);
    assert_eq!(bin_of(&cue), raw);
}

#[test]
fn catalog_survives_ccd_and_nrg() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("cat.bin"), pattern(10, 0)).unwrap();
    let cue = dir.path().join("cat.cue");
    fs::write(
        &cue,
        "CATALOG 0000010271955\nFILE \"cat.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:02:00\n",
    )
    .unwrap();
    for fmt in ["ccd", "nrg"] {
        let out = dir.path().join(format!("cat.{fmt}"));
        run(cue.clone(), out.clone(), fmt, false);
        let meta = discforge_core::convert::inspect(&out).unwrap();
        assert_eq!(
            meta.sessions[0].catalog.as_deref(),
            Some("0000010271955"),
            "{fmt} catalog"
        );
        let back = dir.path().join(format!("back-{fmt}.cue"));
        run(out, back.clone(), "bin-cue", false);
        let meta = discforge_core::convert::inspect(&back).unwrap();
        assert_eq!(
            meta.sessions[0].catalog.as_deref(),
            Some("0000010271955"),
            "{fmt} -> CUE catalog"
        );
    }
}

#[test]
fn cue_writer_uses_zero_based_single_bin_indices() {
    // A source CUE using absolute MSF (`00:02:00` = LBA 0) must be re-emitted
    // with file-local/zero-based indices, matching cue2ccd/Redump conventions.
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("src.bin"), pattern(90, 0)).unwrap();
    let cue = dir.path().join("abs.cue");
    fs::write(
        &cue,
        "\
FILE \"src.bin\" BINARY
  TRACK 01 MODE1/2352
    INDEX 00 00:02:00
    INDEX 01 00:02:10
  TRACK 02 AUDIO
    INDEX 00 00:03:00
    INDEX 01 00:03:05
",
    )
    .unwrap();
    let out = dir.path().join("out.cue");
    run(cue, out.clone(), "bin-cue", false);
    let text = fs::read_to_string(&out).unwrap();
    assert!(text.contains("TRACK 01 MODE1/2352"));
    assert!(text.contains("INDEX 00 00:00:00"));
    assert!(text.contains("INDEX 01 00:00:10"));
    assert!(text.contains("INDEX 00 00:01:00"));
    assert!(text.contains("INDEX 01 00:01:05"));
    // The output must still parse back to the same layout.
    let meta = discforge_core::convert::inspect(&out).unwrap();
    let tracks: Vec<_> = meta.tracks().collect();
    assert_eq!(tracks[0].pregap, 10);
    assert_eq!(tracks[0].length, 65);
    assert_eq!(tracks[1].pregap, 5);
    assert_eq!(tracks[1].length, 10);
}

#[test]
fn cue_pregap_and_postgap_survive_roundtrip() {
    let dir = tempdir().unwrap();
    let bin = dir.path().join("pg.bin");
    fs::write(&bin, pattern(20, 0)).unwrap();
    let cue = dir.path().join("pg.cue");
    fs::write(
        &cue,
        "\
FILE \"pg.bin\" BINARY
  TRACK 01 AUDIO
    INDEX 01 00:02:00
  TRACK 02 AUDIO
    PREGAP 00:00:05
    INDEX 01 00:02:10
    POSTGAP 00:00:03
",
    )
    .unwrap();
    let meta = discforge_core::convert::inspect(&cue).unwrap();
    assert_eq!(meta.total_sectors, 28);
    let tracks: Vec<_> = meta.tracks().collect();
    assert_eq!(tracks[0].length, 10);
    assert_eq!(tracks[1].pregap, 5);
    assert_eq!(tracks[1].length, 10);
    assert_eq!(tracks[1].postgap, 3);

    let out = dir.path().join("out.cue");
    run(cue, out.clone(), "bin-cue", false);
    // Postgap is represented by the directive, not written into the BIN.
    assert_eq!(bin_of(&out).len(), 25 * 2352);
    let text = fs::read_to_string(&out).unwrap();
    assert!(text.contains("PREGAP") || text.contains("INDEX 00"));
    assert!(text.contains("POSTGAP 00:00:03"));
}

#[test]
fn track_filter_selects_and_renumbers() {
    let dir = tempdir().unwrap();
    let cue = pregap_cue(dir.path());
    let out = dir.path().join("track2.cue");
    let progress = discforge_core::ProgressHandle::silent();
    convert(
        &ConvertRequest {
            src: cue,
            dst: out.clone(),
            target_format: Some("bin-cue".into()),
            allow_lossy: false,
            dry_run: false,
            overwrite: true,
            split_bin: false,
            drop_subchannel: false,
            cue_encoding: CueEncoding::Auto,
            track_filter: Some("2".into()),
        },
        &progress,
    )
    .unwrap();

    let meta = discforge_core::convert::inspect(&out).unwrap();
    assert_eq!(meta.total_sectors, 15);
    let tracks: Vec<_> = meta.tracks().collect();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].number, 1);
    assert_eq!(tracks[0].pregap, 5);
    assert_eq!(tracks[0].length, 10);
    let expected = &pattern(90, 0)[75 * 2352..90 * 2352];
    assert_eq!(bin_of(&out), expected);
}

#[test]
fn cue_mode2_2324_is_supported() {
    use discforge_core::util::ecc;
    let dir = tempdir().unwrap();
    // 4 sectors of Mode 2 Form 2 user data (2324 bytes each).
    let sectors = 4usize;
    let mut payload = vec![0u8; sectors * 2324];
    for (i, b) in payload.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    fs::write(dir.path().join("f2.bin"), &payload).unwrap();
    let cue = dir.path().join("f2.cue");
    fs::write(
        &cue,
        "FILE \"f2.bin\" BINARY\n  TRACK 01 MODE2/2324\n    INDEX 01 00:00:00\n",
    )
    .unwrap();
    let meta = discforge_core::convert::inspect(&cue).unwrap();
    assert_eq!(meta.total_sectors, sectors as u32);
    assert_eq!(meta.tracks().next().unwrap().file_sector_size, 2324);
    assert_eq!(
        meta.tracks().next().unwrap().mode,
        discforge_core::TrackMode::Mode2Form2
    );
    let mut src = source::open(&cue).unwrap();
    let mut buf = vec![discforge_core::Sector::default(); 1];
    src.read_sectors(1, &mut buf).unwrap();
    assert_eq!(&buf[0].bytes[24..2348], &payload[2324..2 * 2324]);
    assert!(ecc::verify_mode2_form2(&buf[0].bytes).edc_ok);
}

#[test]
fn mixed_sector_sizes_in_one_file() {
    let dir = tempdir().unwrap();
    let data: Vec<u8> = (0..10 * 2048).map(|i| (i % 251) as u8).collect();
    let audio: Vec<u8> = (0..7 * 2352).map(|i| ((i + 17) % 253) as u8).collect();
    let mut bin = Vec::new();
    bin.extend_from_slice(&data);
    bin.extend_from_slice(&audio);
    fs::write(dir.path().join("mixed.bin"), &bin).unwrap();
    let cue = dir.path().join("mixed.cue");
    fs::write(
        &cue,
        "FILE \"mixed.bin\" BINARY
  TRACK 01 MODE1/2048
    INDEX 01 00:00:00
  TRACK 02 AUDIO
    INDEX 00 00:00:10
    INDEX 01 00:00:12
",
    )
    .unwrap();

    let meta = discforge_core::convert::inspect(&cue).unwrap();
    assert_eq!(meta.total_sectors, 17);
    let tracks: Vec<_> = meta.tracks().collect();
    assert_eq!(tracks[0].file_sector_size, 2048);
    assert_eq!(tracks[0].length, 10);
    assert_eq!(tracks[1].pregap, 2);
    assert_eq!(tracks[1].length, 5);
    assert_eq!(tracks[1].file_sector_size, 2352);

    let out1 = dir.path().join("t1.bin");
    discforge_core::extract::extract(
        &discforge_core::ExtractRequest {
            src: cue.clone(),
            track: 1,
            output: out1.clone(),
            raw: false,
            cooked: true,
            cue_encoding: CueEncoding::Auto,
        },
        &discforge_core::ProgressHandle::silent(),
    )
    .unwrap();
    assert_eq!(fs::read(out1).unwrap(), data);

    let out2 = dir.path().join("t2.bin");
    discforge_core::extract::extract(
        &discforge_core::ExtractRequest {
            src: cue,
            track: 2,
            output: out2.clone(),
            raw: true,
            cooked: false,
            cue_encoding: CueEncoding::Auto,
        },
        &discforge_core::ProgressHandle::silent(),
    )
    .unwrap();
    assert_eq!(fs::read(out2).unwrap(), audio[2 * 2352..]);
}

#[test]
fn cue_shift_jis_is_detected_and_utf8_override_fails() {
    let dir = tempdir().unwrap();
    let bin = dir.path().join("sjis.bin");
    fs::write(&bin, pattern(10, 0)).unwrap();
    let cue = dir.path().join("sjis.cue");
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"TITLE \"");
    // Shift-JIS for "テスト".
    bytes.extend_from_slice(&[0x83, 0x65, 0x83, 0x58, 0x83, 0x67]);
    bytes.extend_from_slice(
        b"\"\nFILE \"sjis.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:02:00\n",
    );
    fs::write(&cue, bytes).unwrap();

    let meta = discforge_core::convert::inspect(&cue).unwrap();
    assert_eq!(meta.total_sectors, 10);
    assert!(
        meta.warnings.iter().any(|w| w.contains("encoding")),
        "expected an encoding warning, got {:?}",
        meta.warnings
    );
    let err = source::open_with(&cue, CueEncoding::Utf8).err().unwrap();
    assert!(matches!(err, Error::Parse(_)));
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}
