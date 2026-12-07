# discforge

Convert between CD/DVD disc image formats.

Version 1.0.0.

![discforge-gui main window](docs/screenshots/main-window.png)

*The desktop app: source and output format, track details, file browser,
validation, and live progress in one window.*

## Status

Native readers and writers: ISO, BIN/CUE, CloneCD (CCD), Alcohol 120% (MDS),
Nero (NRG), and CHD (CD and DVD). All are compiled in by default; there are no
feature flags.

Read-only input formats: RVZ/WIA/WBFS/CISO/GCZ/TGC/NFS/NKit, CDI, MDX,
CSO, gzip, GDI, and XDVDFS images. They can be listed, extracted, and
zipped. Console-container/CSO/gzip/CHD-DVD inputs can also be copied to ISO or CHD;
CDI/MDX/GDI are file-oriented inputs only (use `list`/`extract-files`/ZIP).

A single-window GUI is available in `discforge-gui`. It supports opening
an image (or dropping one anywhere in the window), inspecting tracks/files,
converting, extracting files (folder or ZIP), and extracting CD audio. It uses
the same core and option structs as the CLI. The CLI and GUI both show live
progress, including CHD compression and extraction, filesystem extraction, ZIP
creation, and track extraction.

The GUI includes the egui-kit theme registry (all light/dark themes, with a
System default), seven embedded languages (English, German, Spanish, French,
Portuguese, Russian, and simplified Chinese), app-owned Inter fonts, a native
app icon, and a portable `discforge.json` preference file. Window position,
theme, language, last picker directory, and conversion options are restored
next launch. The picker directory only seeds Open/Save dialogs; it never
auto-fills or auto-opens a disc image.

Filesystem listing/extraction and ZIP export are implemented for every
filesystem opticaldiscs supports: ISO 9660, Rock Ridge, Joliet, UDF, HFS/HFS+,
EFS, UFS, ODS-2, and legacy console filesystems including XDVDFS.

CHD is handled through the public `libchdman-rs` API. CD CHD with raw 2352-byte
tracks and BIN/CUE is byte-exact; CHD DVD is byte-exact for flat 2048-byte
images. Known limits:

- CHD subchannel is preserved. The vendored libchdman wrapper reads the
  96-byte subcode and creates `RW` CHD tracks from CUE/BIN+SUB or CCD/MDS/NRG
  sources. BIN/CUE output gets a `.sub` sidecar; a target without subchannel
  support warns and drops it.
- A CHD CD created from cooked 2048-byte tracks normalizes them to 2352-byte
  sectors. Sector data is preserved, but the BIN/CUE layout is not
  byte-identical. CHD DVD preserves 2048-byte flat images exactly.
- Multi-session sources are read approximately and rejected by all writers.
- Written CD-TEXT is not preserved. ISRC/CATALOG/postgap are preserved by
  BIN/CUE and CHD where representable; other writers warn when they drop them.
- Read-only containers cannot be written back (RVZ/WBFS/CDI/MDX/etc.).
- Multichannel DVD/Blu-ray audio is preserved as the original streams inside
  the filesystem tree; it is not decoded to 5.1/7.1 PCM or WAV. CD-DA WAV is
  stereo 16-bit/44.1 kHz.
- Blu-ray images are read/list/extracted/zipped as UDF 2048-byte images. There
  is no Blu-ray CHD; libchdman has CD and DVD modules only.

## Install

```sh
cargo build --release
# binaries:
#   target/release/discforge
#   target/release/discforge-gui
```

The GUI uses `eframe`/`egui`, the pinned `egui-kit` design system, and
`rfd` native file dialogs. Linux GUI builds need the normal X11/Wayland
development packages for eframe and the desktop portal for file dialogs.
`discforge.json` is stored next to an AppImage or macOS `.app`, or in the
current directory for other builds.

CHD support uses the vendored `third_party/libchdman-rs` copy. It always
compiles the checked-in MAME CHD source, so a C++ toolchain is required and
the first build takes a few minutes. No prebuilt download is used. The wrapper
adds subchannel read/write without changing the CHD on-disk format. The
vendored MAME 0.289 source includes libchdman's documented one/two-hunk map
fix; see `third_party/libchdman-rs/PATCHES.md`.

## Usage

```sh
discforge info game.iso
discforge info game.cue --json

# Every supported container, including RVZ/CHD/CDI:
discforge list game.rvz
discforge extract-files game.chd --to ./files
discforge extract-files game.cue --to ./files --overwrite

discforge convert game.cue game.iso
discforge convert game.iso --to cue              # derives game.cue
discforge convert game.cue --to chd              # derives game.chd
discforge convert game.rvz -o game.iso
discforge convert game.chd -o game.cue
discforge convert game.iso -o files.zip
discforge convert game.cue game.iso --dry-run    # preview warnings
discforge convert game.cue game.iso --allow-lossy
discforge convert game.cue tracks.cue --track 2,4-5
discforge info game.cue --cue-encoding sjis

discforge check game.cue --verify
```

`convert` takes the destination either as the second positional path or with
`-o/--output`:

```sh
discforge convert game.cue game.iso
discforge convert game.cue -o game.iso
discforge convert -o game.iso game.cue
```

Options may appear before, between, or after the paths:

```sh
discforge convert --overwrite game.cue game.iso
discforge convert game.cue --overwrite game.iso
discforge convert game.cue game.iso --overwrite
discforge convert game.cue --to iso --progress never
discforge convert --progress never game.cue --to iso
```

If the destination is omitted, `--to FORMAT` derives it from the source name:

```sh
discforge convert game.cue --to iso      # game.iso
discforge convert game.cue --to chd      # game.chd
```

An output path is otherwise required. Global options such as `--progress`,
`--json`, `--verbose`, and `--cue-encoding` work both before and after the
subcommand. Use `--` for paths beginning with `-`:

```sh
discforge convert -- -weird.cue -weird.iso
```

Passing both the positional destination and `-o` is a parse error (exit code
2). Conversion failures use exit code 1.

`discforge-gui` is the hybrid entry point:

```sh
discforge-gui                          # opens the GUI, empty
discforge-gui --gui                    # same
discforge-gui --gui convert game.cue game.chd
                                       # opens the GUI prefilled; click Convert
discforge-gui --gui game.cue --to chd
                                       # derives game.chd, then waits
discforge-gui --gui game.cue game.chd --allow-lossy
                                       # friendly positional prefill
discforge-gui --gui game.iso files --action extract-files --zip
                                       # extract files to a ZIP
discforge-gui convert game.cue -o game.chd
                                       # CLI only; no window
```

With `--gui`, both positional prefill and the normal CLI subcommands are
accepted; options are pre-filled but the operation is not started
automatically. Arguments without `--gui` behave exactly like
`discforge`. The pure CLI binary remains `discforge`. GUI preferences are
best-effort and local to the portable directory; no system user profile is
written.

### Progress

The CLI prints a live bar to stderr on a terminal:

```sh
discforge convert game.cue -o game.chd --progress always
# Converting [##########----------] 52% (12345/24000) 3.4k/s ETA 4s
```

`--progress auto` (the default) shows it only when stderr is a terminal;
`--progress never` is suitable for scripts and CI. `--json` output remains on
stdout while progress stays on stderr. The GUI shows the same stages in its
bottom status bar. The single action button becomes Cancel while a job is
running.

Lossy conversions are **refused by default**; pass `--allow-lossy` to proceed
after reviewing `--dry-run` output. ZIP output is filesystem-only and does not
need `--allow-lossy`; it warns that disc structure, audio, and subchannel are
not stored.

## Releases

CI builds separate CLI and GUI packages:

- Linux x86_64/ARM64 CLI, static musl
- Linux x86_64/ARM64 GUI, glibc, plus AppImage
- Windows x86_64 GNU and ARM64 gnullvm
- macOS ARM64 CLI and a `.app` GUI bundle

Release archives contain `README.md` and `License.txt`. See
`.github/workflows/` for the current matrix.

## License

MIT No Attribution (MIT-0). See [License.txt](License.txt).
CHD support links MAME's BSD-licensed CHD core through libchdman-rs; see
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

For architecture, invariants, decision log, and coding conventions, see
[AGENTS.md](AGENTS.md).
