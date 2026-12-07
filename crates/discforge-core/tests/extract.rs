use discforge_core::ExtractRequest;
use discforge_core::extract::extract;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::tempdir;

fn write_synthetic_bin_cue(dir: &Path, sectors: u32) -> (PathBuf, PathBuf) {
    let bin = dir.join("game.bin");
    let cue = dir.join("game.cue");

    let mut raw = Vec::with_capacity((sectors as usize) * 2352);
    for i in 0..sectors as usize {
        for j in 0..2352 {
            raw.push(((i * 2352 + j) % 256) as u8);
        }
    }
    fs::write(&bin, &raw).unwrap();
    fs::write(
        &cue,
        "FILE \"game.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:02:00\n",
    )
    .unwrap();
    (cue, bin)
}

fn write_synthetic_audio_bin_cue(dir: &Path, sectors: u32) -> (PathBuf, PathBuf) {
    let bin = dir.join("audio.bin");
    let cue = dir.join("audio.cue");

    let mut raw = Vec::with_capacity((sectors as usize) * 2352);
    for i in 0..sectors as usize {
        for j in 0..2352 {
            raw.push(((i * 2352 + j) % 256) as u8);
        }
    }
    fs::write(&bin, &raw).unwrap();
    fs::write(
        &cue,
        "FILE \"audio.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:02:00\n",
    )
    .unwrap();
    (cue, bin)
}

#[test]
fn extract_raw_matches_dd() {
    let dir = tempdir().unwrap();
    let (cue, bin) = write_synthetic_bin_cue(dir.path(), 50);
    let out = dir.path().join("track01.bin");

    extract(
        &ExtractRequest {
            src: cue,
            track: 1,
            output: out.clone(),
            raw: true,
            cooked: false,
            cue_encoding: discforge_core::CueEncoding::Auto,
        },
        &discforge_core::ProgressHandle::silent(),
    )
    .unwrap();

    let out_bytes = fs::read(&out).unwrap();
    let bin_bytes = fs::read(&bin).unwrap();
    assert_eq!(out_bytes.len(), 50 * 2352);
    assert_eq!(out_bytes, bin_bytes);
}

#[test]
fn extract_wav_has_valid_header() {
    let dir = tempdir().unwrap();
    let (cue, _) = write_synthetic_audio_bin_cue(dir.path(), 10);
    let out = dir.path().join("track01.wav");

    extract(
        &ExtractRequest {
            src: cue,
            track: 1,
            output: out.clone(),
            raw: false,
            cooked: false,
            cue_encoding: discforge_core::CueEncoding::Auto,
        },
        &discforge_core::ProgressHandle::silent(),
    )
    .unwrap();

    let bytes = fs::read(&out).unwrap();
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WAVE");
    assert_eq!(&bytes[36..40], b"data");
    assert_eq!(bytes.len(), 44 + 10 * 2352);
}

#[test]
fn wav_header_in_memory() {
    use discforge_core::util::wav::WavHeader;
    use std::io::Write;

    let mut buf: Vec<u8> = Vec::new();
    WavHeader::for_cdda(10 * 2352).write(&mut buf).unwrap();

    assert_eq!(&buf[0..4], b"RIFF");
    assert_eq!(&buf[8..12], b"WAVE");
    assert_eq!(&buf[36..40], b"data");
    assert_eq!(buf.len(), 44, "header must be exactly 44 bytes");

    // Sanity-check the fixed fields.
    let riff_size = u32::from_le_bytes(buf[4..8].try_into().unwrap());
    assert_eq!(riff_size, 36 + 10 * 2352);

    let channels = u16::from_le_bytes(buf[22..24].try_into().unwrap());
    assert_eq!(channels, 2);

    let sample_rate = u32::from_le_bytes(buf[24..28].try_into().unwrap());
    assert_eq!(sample_rate, 44100);

    let bits = u16::from_le_bytes(buf[34..36].try_into().unwrap());
    assert_eq!(bits, 16);

    // Data payload, as if we appended it.
    buf.write_all(&vec![0u8; 10 * 2352]).unwrap();
    assert_eq!(buf.len(), 44 + 10 * 2352);
}
