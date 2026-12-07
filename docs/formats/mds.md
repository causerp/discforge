# MDS (Alcohol 120%)

Two-file set: a **binary** descriptor (`.mds`) and a raw sector dump
(`.mdf`). MDS is not a text format. The layout below follows libmirage's
`image-mds` parser and Aaru's `Alcohol120` plugin, and is validated against
real Alcohol/PyMDS-style descriptors.

## Descriptor layout (v1, little-endian)

```
Header            88 bytes
Session blocks    24 bytes each  (header.session_offset, usually 0x58 or 0x60)
Track blocks      80 bytes each  (session.track_offset)
Extra blocks       8 bytes each  (track.extra_offset)
Footer            16 bytes       (track.footer_offset)
Filename          NUL-terminated ASCII or UTF-16LE
```

### Header (88 bytes)

| Offset | Size | Field |
|---|---|---|
| 0  | 16 | `"MEDIA DESCRIPTOR"` |
| 16 | 2  | version (`1.5` in the wild; only major `1` is supported) |
| 18 | 2  | medium type: `0` CD-ROM, `1` CD-R, `2` CD-RW, `0x10` DVD, `0x12` DVD-R |
| 20 | 2  | session count |
| 26 | 2  | BCA length (DVD) |
| 64 | 4  | DVD structures offset |
| 80 | 4  | session-block offset |
| 84 | 4  | DPM-block offset |

### Session block (24 bytes)

| Offset | Size | Field |
|---|---|---|
| 0  | 4 | session start (signed LBA; often `-150`) |
| 4  | 4 | session end (signed LBA) |
| 8  | 2 | session number |
| 10 | 1 | all blocks (lead-in + tracks) |
| 11 | 1 | non-track / lead-in blocks |
| 12 | 2 | first track |
| 14 | 2 | last track |
| 16 | 4 | unknown |
| 20 | 4 | track-block offset |

### Track block (80 bytes)

| Offset | Size | Field |
|---|---|---|
| 0  | 1  | mode byte (see below) |
| 1  | 1  | subchannel: `0` none, `8` interleaved 96-byte PW |
| 2  | 1  | ADR/control (low nibble is the Q control) |
| 3  | 1  | TNO |
| 4  | 1  | point / track number (`0xA0`..`0xA2` for lead-in blocks) |
| 5  | 1  | minute (0-based track start) |
| 6  | 1  | second |
| 7  | 1  | frame |
| 8  | 1  | zero |
| 9  | 1  | PMin (absolute MSF) |
| 10 | 1  | PSec |
| 11 | 1  | PFrame |
| 12 | 4  | extra-block offset |
| 16 | 2  | sector size in the `.mdf` |
| 36 | 4  | track start LBA (PLBA) |
| 40 | 8  | track start byte offset in the `.mdf` |
| 48 | 4  | number of data files |
| 52 | 4  | footer offset |
| 56 | 24 | zero |

### Extra block (8 bytes)

`pregap` (u32), `length` (u32), both in sectors. `start_offset` points at the
first data sector. A writer may store some or all of the pregap immediately
before `start_offset`; the reader detects stored pregap bytes from the gap
after the previous track and synthesizes only any missing prefix. Alcohol
typically does not store the first track's pregap; Aaru can store it.

### Footer (16 bytes)

`filename_offset` (u32), `widechar` (u32), two reserved u32s. When `widechar`
is non-zero the filename is UTF-16LE.

### Mode byte

Only the low nibble matters (`mode & 0x0F`); the high bit (`0x80`) is a
variant flag:

| Low nibble | Mode | Typical sector size |
|---|---|---|
| `0x1` | Audio | 2352 |
| `0x2` | Mode 1 | 2048 / 2352 |
| `0x0`, `0x3`, `0x7` | Mode 2 | 2336 / 2352 |
| `0x4` | Mode 2 Form 1 | 2048 / 2352 |
| `0x5` | Mode 2 Form 2 | 2324 / 2352 |

## What discforge does

**Reader** (`source/mds.rs`):
- Validates the `"MEDIA DESCRIPTOR"` signature and version; v2/MDX and DVD
  media are rejected with a clear `Unsupported` error.
- Parses sessions, 80-byte track blocks, 8-byte extras, footers, and
  ASCII/UTF-16LE filenames.
- Supports 2048, 2324, 2336, 2352, and 2448-byte sectors; 2448 interleaved
  subchannel is surfaced through `ImageReader::read_subchannel`.
- Synthesizes zero pregap sectors from the extra block, so `Track.pregap`
  and the internal LBA stream are uniform across formats.
- Supports one `.mdf` file. Descriptors split across multiple files are
  rejected explicitly; multi-session tracks are concatenated with a warning.

**Writer** (`sink/mds.rs`):
- Emits a v1 binary descriptor: 88-byte header, one session block, three
  lead-in blocks (`0xA0`/`0xA1`/`0xA2`), one 80-byte block per track,
  extras, footer, and the `.mdf` filename.
- The `.mdf` contains 2352-byte raw sectors, or 2448-byte sectors with the
  interleaved subchannel when present. Embedded pregap bytes are stored when
  the source has them; generated pregap is recorded as a count and regenerated
  by readers.
- Postgap is not representable and is reported as dropped.

## Limitations

- MDS v2 (encrypted/compressed) and `.mdx` are not supported.
- DVD/HD-DVD/BD media types are not supported.
- Multiple `.mdf` data files are rejected.
- DPM/BCA/CD-TEXT data is not preserved.
- Multi-session images are read approximately (tracks concatenated) and
  writers reject them.
- MDS does not preserve ISRC or CATALOG/MCN (the writer emits warnings).
- MDS interleaved subchannel is now read and written; use `--drop-subchannel`
  to discard it deliberately.

## References

- libmirage `images/image-mds/parser.c`, `image-mds.h`.
- Aaru `Aaru.Images/Alcohol120/{Structs,Read,Write}.cs`.
- `delta62/mds` Rust reader (`src/mds/*`).
- Aaru `Aaru.Images/Alcohol120` (stored/unstored pregaps, Alt mode bytes).
- Real Alcohol descriptor used for validation: 500-byte ASUS DVD v1.3.5
  `.mds` (structural check only; the MDF is not vendored).
- `crates/discforge-core/src/source/mds.rs`, `sink/mds.rs`.
