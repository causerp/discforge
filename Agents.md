# discforge — Agent Guide

Architecture, invariants, decisions, and roadmap for agents and contributors.
User-facing docs live in README.md; do not duplicate them here.

## Mission

Convert disc images between CD/DVD formats. Preserve user data exactly where
possible; warn on lossy conversions. Target legacy disc-based consoles and PC
end-to-end.

## Workspace layout

    crates/
      discforge-core/      the only crate that knows disc formats
        src/
          image.rs         Sector, Track, Session, ImageMetadata, SubchannelSector
          detect.rs        format detection
          convert.rs       request/plan/pipeline
          extract.rs       track-level extraction
          progress.rs      ProgressHandle, stages, units, cancellation
          error.rs
          util/            helpers shared by readers and writers
            msf.rs         MSF parsing/formatting (disc + file-local)
            sector.rs      sync/header, BCD
            ecc.rs         EDC + P/Q Reed-Solomon
            wav.rs         RIFF/PCM writer
          source/          readers
            mod.rs         ImageReader trait + open() + TrackRange helpers
            iso.rs         cooked/raw 2048/2352/2336
            bin_cue.rs     CUE parser/encoding + BIN reader
            ccd.rs         CloneCD reader
            mds.rs         Alcohol MDS v1 binary reader
            nrg.rs         Nero DAO/TAO reader
            chd.rs         CHD CD/DVD bridge through libchdman
          sink/            writers
            mod.rs         ImageWriter trait + create()
            iso.rs
            bin_cue.rs     BIN/CUE writer
            ccd.rs         CloneCD writer
            mds.rs         Alcohol MDS v1 binary writer (incl. 2448 subchannel)
            nrg.rs         Nero NER5/DAOX/CUEX writer
            chd.rs         CHD CD/DVD bridge through libchdman
          optical.rs       opticaldiscs/nod read-only bridge
          tree.rs          filesystem listing/extraction/ZIP
        tests/
          ecc.rs         EDC/ECC unit
          extract.rs     extract subcommand
          roundtrip.rs   synthetic round-trips
          subchannel.rs  .sub round-trip
          formats.rs     format-level byte/reference/negative tests
          libcdio.rs     real fixtures from data/libcdio/ (skips if absent)
          reference.rs   real cue2ccd + cyanrip fixtures (skips if absent)
      discforge-options/   clap Args structs shared by CLI and GUI
      discforge-cli/       lib + bin (`discforge`)
      discforge-gui/       eframe/egui single window; app-owned fonts,
                           themes, i18n, portable config, and icon
    third_party/
      libchdman-rs/        vendored BSD-3 CHD wrapper + MAME CHD source
    assets/                icon.svg, generated icon.ico/png/icns, desktop/macOS metadata
    .github/workflows/     CI, release, and macOS release workflows
    data/                  test fixtures, not shipped
      libcdio/             libcdio test data (GPL-2.0-or-later)
      cue2ccd/             real cue2ccd CCD/IMG/SUB (GPL-2.0)
      cyanrip/             real cyanrip NRG/CUE fixtures (GPL-2.0)

## Invariants (do not break)

1. **Sectors are always 2352 bytes** internally. Readers normalize; writers
   adapt. No 2048-byte sectors escape the reader.
2. **Native any-to-any runs through `ImageReader + ImageWriter + pipeline`.**
   CHD and read-only external containers are deliberate bridge exceptions:
   CHD uses libchdman's exposed API; external containers use opticaldiscs/nod
   and are input-only.
3. **Lossiness is decided by `plan_build() -> ConversionReport`.** Never in
   adapters. CLI and GUI render the same struct.
4. **CLI and GUI are thin.** Only `discforge-core` knows formats and progress.
5. **Both binaries share option structs** from `discforge-options`.
6. **Progress is a core concern.** `ProgressHandle` carries stage, done, total,
   unit, warnings and cancellation into readers, writers, tree/ZIP export, CHD,
   and optical bridges. CLI and GUI only render it; they never invent progress.
7. **No temp files on disk, except CHD.** CHD uses libchdman's public
   CUE/BIN/ISO extraction/creation API, which requires temporary files; the
   temp directory is scoped and deleted. All native five-format paths stream.
8. **Non-destructive default.** Lossy conversions are refused unless the user
   opts in with `--allow-lossy`.
9. **`info --json` schema is stable.** Adding fields is OK; renaming or
   removing requires a version bump.
10. **One format per file** under `source/` and `sink/`. Shared helpers go in
   `util/`.
11. **`util::ecc` is pure** — no I/O, no format coupling. Only readers and
    `check --verify` call it. Never call it from sinks.

## MSF convention

- `util::msf::parse_msf_disc` / `fmt_msf_absolute`: standard CD convention,
  MSF `00:02:00` = LBA 0. Used for MDS/CCD/NRG absolute MSF fields.
- `util::msf::parse_msf_local` / `fmt_msf_local`: file-local convention,
  MSF `00:00:00` = file start. Used by the single-BIN CUE writer and by
  multi-FILE CUEs.
- The CUE parser detects absolute vs file-local from the first `INDEX 01`.
  The CUE writer emits file-local/zero-based indices for single-BIN output
  (track 1 `INDEX 01 00:00:00`), matching cue2ccd/Redump and the actual BIN.
- Do not mix conventions. A formatter must match the parser that will read
  its output.

## Decision log

| Topic | Decision |
|---|---|
| Name | `discforge` |
| License | MIT-0 |
| Rust | latest stable; edition 2024; no MSRV pin |
| Sector size internally | 2352 |
| Default BIN layout | single BIN; `--split-bin` opt-in |
| Lossy default | deny unless `--allow-lossy` |
| Format detection | extension first, magic sniff second; `--strict-detect` later |
| GUI dispatch | no args → GUI; `--gui` + positional/subcommand args → prefilled GUI; args without `--gui` → CLI |
| GUI preferences | portable `discforge.json` for theme/language/picker/options; window position uses `_NET_FRAME_EXTENTS` compensation on X11 |
| Progress | `ProgressHandle` stage/done/total/unit + cancellation; CLI `--progress auto/always/never` |
| Atomic writes | not used |
| Hash database | none embedded; simple hashes in `info --json` for online lookup |
| CHD | vendored libchdman; wrapper-only subchannel additions; CHD format unchanged; vendored MAME source has the documented one/two-hunk fix |
| External containers | read/list/extract/ZIP/ISO/CHD only; never written back |
| ZIP | filesystem tree, same walker as folder extraction; disc structure/audio/subchannel warned |
| Feature flags | none: CHD, opticaldiscs, and ZIP are always compiled |

## Phase roadmap (summary)

1. **Phase 1 (done):** workspace, core types, traits, ISO reader/writer,
   BIN/CUE reader/writer, detect, plan, pipeline, CLI (info/convert/check),
   GUI dispatch stub.
2. **Phase 1.5 (done):** per-format source/sink files, multi-FILE CUE read,
   `--split-bin`, `info` reports `file_sector_size`, tests, fixed MSF.
3. **Phase 2 (done):** `extract --track`, standard EDC + P + Q ECC,
   subchannel `.sub` on BIN/CUE, `--drop-subchannel`, `check --verify`.
4. **Phase 2.5 (done):** CUE robustness — encoding autodetect, unknown
   directives with warnings, `PREGAP`/`POSTGAP`, multi-track-per-FILE,
   `CATALOG`/`ISRC`/`FLAGS`, and `--track` selection on `convert`.
5. **Phase 3 (done):** CCD/MDS/NRG readers and writers, binary MDS, DAO NRG
   lead-in/pregap handling, CCD `PLBA`/`[TRACK] INDEX`, real fixture tests.
6. **Phase 3.5 (open):** MDS v2 decryption/decompression and multi-session
   writers. CCD `.sub` synthesis, NRG subchannel read/write, 2448-sector
   readers, CUE encoding detection, bare-.bin input, and raw-CD sniffing are
   done.
7. **Phase 4 (done):** CHD read/write through libchdman; filesystem
   listing/extraction and ZIP through opticaldiscs; RVZ/WIA/WBFS/CISO/GCZ/
   TGC/NFS/NKit and DVD input paths; CHD DVD.
8. **Phase 5 (done):** single-window egui GUI with `egui-kit`, app-owned
   fonts and icon controls, theme registry with System/Dark/Light, seven
   embedded languages, portable `discforge.json` preferences, compensated
   X11 window position, last picker directory, prefill from `--gui`, shared progress/cancellation,
   convert/extract/ZIP, and CD-audio extraction.
9. **Phase 6 (next):** advanced GUI format options (BIN sector size, ZIP
   compression/level, CHD CD/DVD choice, track filtering).

## Phase 2.5 — completed

Implemented in `source/bin_cue.rs` / `sink/bin_cue.rs`:

- **Encoding:** UTF-8/UTF-16 BOM handling; auto-detection of Shift-JIS,
  Windows-1252, Windows-1251, and CP949 via `encoding_rs`; `--cue-encoding`
  override. Guessed encodings produce a warning.
- **Unknown directives:** warned once per directive name, then ignored.
- **`PREGAP`/`POSTGAP`:** parsed. `PREGAP` synthesizes zero pregap sectors;
  `POSTGAP` is represented in the CUE writer and excluded from the BIN.
- **Multi-track-per-FILE:** supported; each FILE block has file-local offsets.
- **Metadata:** `CATALOG`, `ISRC`, and `FLAGS` are parsed and preserved by the
  CUE, CCD, and NRG writers where the target supports them.
- **`--track`:** `convert --track 1,3-5` rebuilds a metadata view with only
  the selected tracks, renumbers them 1..N, and remaps source LBAs.
- **Multi-session CUEs** are rejected explicitly.

### Testing
- `data/libcdio/bad-cat*.cue`: parse (catalog is metadata; invalid values warn).
- `data/libcdio/bad-msf-*.cue`: reject with `Error::Parse`.
- `data/libcdio/bad-mode1.cue`: rejects the unsupported mode.
- `data/cyanrip/*.cue`: real mixed-mode/pregap/trailing CUE layouts.

## Phase 3 — completed

CCD, MDS, and NRG support landed. All five formats now share the same
`ImageReader`/`ImageWriter` traits and pipeline.

### What landed
- `source/ccd.rs` — CloneCD reader (`.ccd` + `.img` + optional `.sub`)
- `source/mds.rs` — Alcohol 120% reader (`.mds` + `.mdf` + optional `.sub`)
- `source/nrg.rs` — Nero DAO/TAO reader (NER5/NERO, CUEX/CUES,
  DAOX/DAOI, ETN2/ETNF)
- `sink/ccd.rs` — CloneCD writer
- `sink/mds.rs` — Alcohol 120% v1 binary writer
- `sink/nrg.rs` — Nero writer (lead-in + CUEX + DAOX + SINF + MTYP + NER5)
- `detect.rs` — recognizes `.ccd`/`.img`, `.mds`/`.mdf`, `.nrg`, bare
  `.bin`, raw `.iso`, plus magic sniffing
- `source/mod.rs` — shared `TrackRange` + sector normalization helpers
- `plan_build` — per-target capability/lossy rules
- `tests/libcdio.rs`, `tests/reference.rs` — real NRG/CCD/CUE fixtures
- `tests/formats.rs` — byte-level, reference-shaped, encoding, and negative
  tests

### Phase 3 implementation notes

- **CCD** (`source/ccd.rs`, `sink/ccd.rs`): reads `[Entry]`/`[Session]`/
  `[TRACK]`, uses `PLBA` + `INDEX 0/1`, falls back to `[TRACK] MODE` for
  cooked images, and surfaces separate or interleaved subchannel. Writer
  emits `TocEntries = tracks + 3`, `0xA0`/`0xA1`/`0xA2`, `[TRACK N]` sections,
  `ALBA=-150`, and real `PLBA`.
- **MDS** (`source/mds.rs`, `sink/mds.rs`): v1 binary descriptor only.
  88-byte header, 24-byte sessions, 80-byte tracks, 8-byte extras, 16-byte
  footers, ASCII/UTF-16LE filenames. Pregap is a count. The `.mdf` stores
  2352-byte data sectors, or 2448-byte sectors when interleaved subchannel is
  present. v2/MDX and DVD media are rejected clearly.
- **NRG** (`source/nrg.rs`, `sink/nrg.rs`): footer is an absolute big-endian
  offset for both NER5 and NERO. DAO lead-in/pregap offsets, ETN2 32-byte
  entries, mode codes 0x00/0x02/0x03/0x05/0x06/0x07/0x0F/0x10/0x11, and
  2336/2448 sectors are handled. Writer emits lead-in + CUEX + DAOX + SINF +
  MTYP + END! + NER5.
- **Fixtures:** `data/libcdio/p1.nrg` (302 program sectors, byte-identical to
  `p1.bin`), `data/libcdio/videocd.nrg` (1126 sectors × 2336),
  `data/cue2ccd/onetrack/` (real CCD/IMG/SUB), and `data/cyanrip/cdda.nrg`
  (real DAO lead-in + 450 program sectors) are verified.

### Remaining phase-3 limitations

- **CCD `.sub`** is copied or synthesized from the TOC; **MDS** and **NRG**
  interleaved 2448 subchannel is read and written.
- **MDS multiple data files**, DPM/BCA, CD-TEXT, ISRC, and CATALOG/MCN are
  not preserved. Embedded pregap bytes are stored when present.
- **Multi-session:** readers concatenate tracks with a warning; all writers
  reject multi-session sources.
- **Cooked Mode 2 Form 1 input** reconstructs a zero subheader (unchanged).
- **`DataTracksScrambled=1` CCD** is detected but not descrambled.
- **CHD subchannel** is preserved by the vendored libchdman wrapper via
  `CdSubcodeReader` and `RW` CUE tracks. BIN/CUE uses `.sub`; CCD/MDS/NRG
  write real 96-byte subchannel. CHD CD created from cooked 2048 tracks
  normalizes to raw 2352; CHD DVD is exact. CHD Blu-ray is unsupported.
- **Read-only containers** (CDI, MDX, CSO, GZ, GDI, RVZ/WIA/WBFS/CISO/GCZ/TGC/
  NFS/NKit, XDVDFS) can be listed/extracted/zipped and converted to ISO or
  CHD where the media type permits; they are never written back.
- **ZIP** is filesystem-only; audio, subchannel, ECC, and disc structure are
  not stored.
- **Multichannel DVD/Blu-ray audio** is preserved as the original AC-3/DTS/
  TrueHD/M2TS streams inside the file tree; it is not decoded to PCM/WAV.
- **Blu-ray** is read/list/extracted/zipped as flat 2048/UDF media; there is
  no Blu-ray CHD.

### Release CI

`.github/workflows/ci.yml` runs fmt, clippy, tests, doc tests, and rustdoc with
`-D warnings`. `.github/workflows/release.yml` builds the Linux CLI inside
Alpine (musl + C++ for CHD), Linux GUI/AppImage, Windows GNU/gnullvm, and
dispatches `release-macos.yml` for the ARM64 `.app`. `.cargo/release.toml`
adds `build-std` and `panic-immediate-abort`.

## Progress and GUI

`discforge-core::progress` defines `ProgressHandle`, `CancelToken`,
`ProgressStage`, `ProgressUnit`, and `ProgressUpdate`. Readers, writers,
tree/ZIP export, CHD, and optical bridges report into it. CLI renders an
`indicatif` bar; GUI renders an `egui::ProgressBar` plus stage/speed and calls
`cancel()` on the shared token.

The GUI lives in `discforge-gui/src/` (`main.rs`, `config.rs`, `fonts.rs`,
`i18n.rs`, `icons.rs`, `theme.rs`): one window, a left form and a right
tracks/files pane, a bottom progress/action bar. It uses `egui-kit` widgets
and pinned commit `800f1b5d4dead8fa4fdbea96f8827854bb52115f`. Preferences are
portable (`discforge.json` beside an AppImage/macOS app or in the current
directory). No core format logic belongs in the GUI.


## Phase 5+ — implemented filesystem/compressed bridge

- **Filesystem browsing/extraction** is provided by the MIT `opticaldiscs`
  crate: ISO 9660/Rock Ridge/Joliet/UDF, HFS/HFS+, EFS, UFS, ODS-2,
  legacy console filesystems, and XDVDFS.
- **Read-only containers** are input-only: CDI, MDX, CSO, gzip, GDI,
  RVZ/WIA/WBFS/CISO/GCZ/TGC/NFS/NKit, and XDVDFS. CHD is read/write.
- **CHD** uses the vendored `libchdman-rs` wrapper: CD CHD for CD sources,
  DVD CHD for flat 2048-byte sources. Wrapper-only subchannel additions
  (`CdSubcodeReader`, `RW` CUE tracks) preserve the 96-byte subcode; the CHD
  on-disk format is unchanged. The vendored MAME source carries libchdman's
  documented one/two-hunk map fix (`PATCHES.md`). Cooked 2048 CD tracks still
  normalize to raw 2352.
- **ISO** output is available for native data tracks and for external
  console-container/CSO/GZ/CHD DVD sources. **ZIP** uses the same walker as folder
  extraction.
- Read-only containers are never written back.

## Testing strategy

- **Synthetic tests** in `tests/` — always run. Deterministic, no fixtures.
- **Fixture tests** in `tests/libcdio.rs` — skip gracefully when files are
  absent (`let Some(p) = fixture_path(...) else { return; }` for expected-
  present fixtures, or the `require_fixture!` macro).
- **Fixture helper** resolves paths relative to `env!("CARGO_MANIFEST_DIR")`
  up two levels to the repo root, then into `data/`.
- **Do not add real-world fixtures** unless provenance and license are
  documented in `data/<source>/SOURCE.md`.
- **Never commit fixtures to release artifacts.** `data/` is test-only.
- **`data/libcdio/` is GPL-2.0-or-later; `data/cue2ccd/` and
  `data/cyanrip/` are GPL-2.0.** Exclude `data/` from any distribution
  tarball or package. The main project is MIT-0; the fixtures are independent
  and not linked.
- **Real fixtures:** `tests/libcdio.rs` covers libcdio; `tests/reference.rs`
  covers `cue2ccd` and cyanrip. New fixtures should live in
  `data/<source>/` with a `SOURCE.md`.
- **Fixture tests should skip, not fail, on unverified fixtures.** Any
  fixture whose provenance or format is uncertain should be guarded by a
  cheap magic/metadata check first. `is_real_nrg()` in `tests/libcdio.rs`
  is the reference pattern.
- **Local real-image validation is private.** Use a local, gitignored
  directory for ad-hoc validation against real images. Never record its path,
  game titles, commercial image names, hashes, or validation results in the
  repository. Keep such notes outside the project tree.

### Temp files in tests

- **Every test that needs disk I/O uses `tempfile::tempdir()`.** It creates a
  uniquely-named dir under the OS temp dir and deletes the whole tree on
  `Drop`. `Drop` runs on panic (unwind path), so a failing test cleans up
  after itself. This is the only approved pattern.
- **Never write to fixed paths** (`/tmp/foo`, `std::env::temp_dir().join(...)`
  without `tempdir`, or relative paths). Parallel test execution would race,
  and a panic would orphan files.
- **Prefer in-memory when possible.** Pure helpers (`ecc`, `wav`, `sector`,
  `msf`) take `&[u8]` or `&mut W: Write` and can be tested without any I/O.
  For example, `util::wav::WavHeader::write` is generic over `W: Write`;
  test it with `Vec<u8>`.
- **Traits are file-based by design.** `ImageReader` / `ImageWriter` operate
  on `Path` (streaming, O(1) memory, no temp-file indirection). Tests for
  readers, writers, and the conversion pipeline *must* use real files via
  `tempdir()`. Do not refactor the traits to be generic over `Read + Seek`
  just for test purity — the abstraction serves production, not tests.
- **`data/libcdio/` is not a temp dir.** Those are checked-in fixtures. Tests
  skip when a fixture is missing; they never write into `data/`.
- **If a test process is killed by an external signal** (SIGKILL, OOM), the
  OS temp dir may retain the last `tempdir()`. That is unavoidable and out of
  scope. `tempfile::tempdir()` is not a transaction log.
- **`tests/formats.rs`** uses synthetic BIN/CUE sources for CCD/MDS/NRG
  round-trips, reference-shaped descriptors, raw-ISO/bare-BIN sniffing, CUE
  encoding, and postgap behavior. `tests/reference.rs` covers the real
  `cue2ccd` and cyanrip fixtures. A real third-party MDS v1 pair is still
  welcome (see `data/README.md`).

## Known limitations (current)

- **Multi-session** images are read by concatenating tracks (with a warning);
  writers reject them.
- **MDS v2/MDX** (encrypted/compressed) and **DVD/HD-DVD/BD MDS** are
  rejected. MDS multiple data files and DPM/BCA/CD-TEXT are not supported.
- **CD-TEXT** (`CDTEXTFILE`, `TITLE`, `PERFORMER`) is not preserved.
- **WAVE/MP3 CUE FILE types** are rejected; decode to raw BIN first.
- **`CDG`** is read as 2448 interleaved audio; the writer emits `AUDIO` +
  `.sub` rather than `CDG`.
- **Split-BIN + subchannel** is rejected (use `--drop-subchannel`).
- **Cooked Mode 2 Form 1** input reconstructs a zero subheader; user data is
  preserved but submode-aware games may misbehave.
- **Filesystem extraction** is `extract-files`/`tree` via opticaldiscs, not
  `extract --fs`.
- **CUE companion files** resolve case-insensitively; ambiguous matches are
  rejected rather than guessed.
- **CUE MSF values** are validated (seconds 0..=59, frames 0..=74).
- **`data/libcdio/p1.cue`** references `BOING.BIN`; a test copies `p1.bin` to
  that name in a temp dir to exercise the real 2-track layout.

## Coding conventions

- Edition 2024, latest stable Rust.
- `thiserror` inside `discforge-core`; `anyhow` only at CLI edge.
- No `unsafe`. No `unwrap()`/`expect()` in library code paths.
- Public API re-exported from `discforge_core::*`.
- **Clippy is the review bar.** `cargo clippy --all-targets --all-features
  --locked -- -D warnings` must pass. Prefer iterator forms over indexed
  loops; avoid nested `if` when `&&` reads cleanly; prefer fn items over
  closures.
- **Rust 2024 let-chains** are the preferred way to collapse nested
  `if`/`if let`.
- **`cargo test` is a gate** alongside clippy.
- Constants used in `match` patterns need primitive companion constants
  (e.g. `SECTOR_RAW_SIZE_U32`); casts are not valid patterns.
- `util::ecc` is pure and format-agnostic. P and Q use the standard ECMA-130
  interleavers; Q matches real `isofs-m1.bin` sectors in
  `tests/libcdio.rs`. Keep `edc_compute`/`rs_encode`/`compute_p` behavior
  stable unless a real-sector test proves a regression.
- `encoding_rs` is used only for CUE text decoding; format parsing remains
  hand-written.

## Do not break

- `--dry-run` output shape and `ConversionReport` warning strings.
- Exit codes: `0` ok, `1` error, `2` usage, `3` lossy denied.
- `info --json` schema field names.
- The MSF convention rules above.
- The `ImageReader` / `ImageWriter` trait signatures.
- Per-format source/sink module boundaries (`source/*.rs`, `sink/*.rs`).
  Adding a format means a new file in each, not editing an existing one.
