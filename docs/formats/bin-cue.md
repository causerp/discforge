# BIN/CUE

Pair of files: a binary sector dump (`.bin`) plus a text cue sheet (`.cue`)
describing track boundaries, modes, and pregaps. This is the most common
format for Redump-style verified rips and CD-based game emulation.

## CUE semantics

```
CATALOG 0000010271955
FILE "game.bin" BINARY
  TRACK 01 MODE2/2352
    INDEX 01 00:00:00
  TRACK 02 AUDIO
    PREGAP 00:02:00
    INDEX 01 00:04:00
    POSTGAP 00:01:00
```

- `FILE "name" BINARY` — declares the companion file. Multiple `FILE` blocks
  are permitted; each `TRACK` belongs to the most recent `FILE`.
- `TRACK NN MODE` — supported modes: `AUDIO`, `CDG`, `MODE1/2048`,
  `MODE1/2352`, `MODE2/2048`, `MODE2/2324`, `MODE2/2336`, `MODE2/2352`,
  `CDI/2352`, `CDI/2336`.
- `INDEX NN MM:SS:FF` — `00` is the pregap start, `01` the track data start.
- `PREGAP` / `POSTGAP` — generated gap lengths (not present in the BIN).
- `CATALOG`, `ISRC`, `FLAGS` — preserved where the target supports them.

### MSF convention detection

In a single-FILE CUE, values are usually absolute disc positions
(`00:02:00` = LBA 0). Some tools (and the libcdio `p1.cue` fixture) emit
file-local values instead. Discforge detects the convention from the first
track's `INDEX 01`:

- `>= 00:02:00` → absolute (subtract 150 to get the file-local offset).
- `< 00:02:00` → file-local (use the values directly).

Multi-FILE CUEs are always file-local. This avoids the old
`saturating_sub(150)` bug that collapsed `00:00:00` and `00:02:00` to the same
position.

The writer emits **zero-based/file-local** indices for single-BIN CUEs
(track 1 `INDEX 01 00:00:00`), matching cue2ccd/Redump and the actual BIN
layout. It accepts both conventions on input.

## What discforge does

**Reader** (`source/bin_cue.rs`):
- Detects and strips UTF-8/UTF-16 BOMs; auto-detects Shift-JIS, Windows-1252,
  Windows-1251, and CP949, with `--cue-encoding` override.
- Parses `FILE`, `TRACK`, `INDEX`, `PREGAP`, `POSTGAP`, `CATALOG`, `ISRC`,
  `FLAGS`; warns once per unknown directive.
- Supports multiple `FILE` blocks and multiple tracks per `FILE`.
- Supports 2048/2336/2352/2448 source sectors and normalizes to raw 2352.
- Distinguishes embedded pregap (`INDEX 00`, bytes in the BIN) from generated
  pregap (`PREGAP`, synthesized zeros).
- Detects a companion `.sub` for single-BIN images, or interleaved subchannel
  for `CDG`/2448 tracks.
- Accepts a bare `.bin` with no CUE if it looks like a raw CD image or a
  cooked 2048/2336 image, and treats it as a single track.

**Writer** (`sink/bin_cue.rs`):
- Streams raw 2352-byte sectors to `.bin` (single or `--split-bin`).
- Emits `CATALOG`, `TRACK`, `ISRC`, `FLAGS`, `INDEX 00/01`, and `POSTGAP`.
- Generated pregap/postgap sectors are not written to the BIN; they are
  described by `INDEX 00` / `POSTGAP`.
- Copies subchannel to `.sub` for single-BIN output; split-BIN + subchannel is
  rejected (use `--drop-subchannel`).

## Verified fixtures

- `data/libcdio/p1.cue` + `p1.bin`: file-local MSF, two audio tracks,
  75-sector pregaps and 75/77-sector data.
- `data/cyanrip/*.cue`: mixed-mode, pregap, and trailing-data CUE layouts.
- `data/cue2ccd/` `.ccd`/`.img`/`.sub` round-trips to BIN/CUE.

## Limitations

- WAVE/MP3 `FILE` types are rejected (decode to raw BIN first).
- Multi-session CUE sheets (`REM SESSION N`) are rejected.
- CD-TEXT (`CDTEXTFILE`, `TITLE`, `PERFORMER`) is parsed only enough to ignore
  it; it is not preserved.
- `CDG` tracks are read as 2448-byte interleaved audio; the writer emits
  `AUDIO` + `.sub` rather than `CDG`.
- Split-BIN + subchannel is not supported (lossy plan/reject).

## References

- libmirage `images/image-cue/parser.c`.
- Aaru `Aaru.Images/CDRWin` (CUE parser, mode table, first-track offsets).
- `cue-2-ccd`/`cue2ccd` CUE mode tables.
- Redump CUE conventions.
- `data/libcdio/*.cue`, `data/cyanrip/*.cue`.
