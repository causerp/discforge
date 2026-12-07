# CCD (CloneCD)

Three-file set: a text descriptor (`.ccd`), a raw sector dump (`.img`), and
optional subchannel (`.sub`). Common for CD-based console rips from CloneCD and
for ODE images produced by `cue2ccd`/`cue-2-ccd`.

## Descriptor

The `.ccd` file is INI-style text. Track positions come from **`PLBA`** and
the `[TRACK N]` `INDEX 0`/`INDEX 1` values; `ALBA` is not used for file
offsets. Real writers such as `cue2ccd` write `ALBA=-150` on every entry.

```
[CloneCD]
Version=3

[Disc]
TocEntries=4
Sessions=1
DataTracksScrambled=0
CDTextLength=0

[Session 1]
PreGapMode=1
PreGapSubC=1

[Entry 0]
Point=0xa0
Control=0x04
ALBA=-150
PMin=1
PSec=0
PLBA=-150

[Entry 1]
Point=0xa1
...
[Entry 2]
Point=0xa2
...
[Entry 3]
Point=1
Control=0x04
ALBA=-150
PMin=0
PSec=2
PFrame=0
PLBA=0

[TRACK 1]
MODE=1
INDEX 1=0
```

- `TocEntries = track count + 3` (0xA0 first track, 0xA1 last track, 0xA2
  lead-out, then tracks).
- `Control`: `0x00` audio, `0x04` data. Low-nibble flags (PRE/DCP/4CH) are
  preserved.
- `CATALOG=` in `[Disc]` is preserved as the session MCN.
- `[TRACK N] MODE`: `0` audio, `1` Mode 1, `2` Mode 2 (which may mix Form 1
  and Form 2). Used as a fallback for cooked images; raw images are classified
  from the sector header, but `MODE=2` stays mixed so per-sector verification
  and extraction can inspect the subheader.
- `INDEX 0` is the pregap start, `INDEX 1` the track data start, both 0-based
  LBAs. The `.img` contains the pregap bytes.
- `.sub` is 96 bytes per sector (P/Q/R/S/T/U/V/W). A 2448-byte `.img` carries
  the same data interleaved after each 2352-byte sector.

## What discforge does

**Reader** (`source/ccd.rs`):
- Parses `[Disc]`, `[Session N]`, `[Entry N]`, and `[TRACK N]` sections.
- Groups entries by session, sorts them, and uses `PLBA` + `[TRACK] INDEX` for
  track starts, pregaps, and lengths. `ALBA` is a fallback only.
- Detects 2352/2448/2048/2336 sector sizes; sniffing the first sector's mode
  for raw images; uses `[TRACK] MODE` for cooked images.
- Surfaces a separate `.sub` or a 2448 interleaved subchannel.
- Warns on `DataTracksScrambled=1` (data is not descrambled) and on
  multi-session layouts (tracks are concatenated).

**Writer** (`sink/ccd.rs`):
- Emits `.img` with 2352-byte raw sectors.
- Emits a `cue-2-ccd`-shaped descriptor: `TocEntries = tracks + 3`, entries
  0xA0/0xA1/0xA2, `Control`, `ALBA=-150`, real `PLBA`, and one `[TRACK N]`
  section per track with `MODE`, `INDEX 0` (if pregap), and `INDEX 1`.
- Emits `.sub` when the source has subchannel; when the source has none and
  `--drop-subchannel` is not set, it synthesizes a `.sub` with P and Q
  subchannel data (Q CRC-16/CCITT, relative/absolute MSF, INDEX 0/1).

## Verified fixtures

- `data/cue2ccd/onetrack/basic_image.{ccd,img,sub}`: real `cue2ccd` output;
  parses as 316 Mode 1 sectors with subchannel, and round-trips the `.img` and
  `.sub` byte-for-byte.

## Limitations

- `DataTracksScrambled=1` is detected but not descrambled.
- Multi-session descriptors are read approximately; writers reject
  multi-session.
- CD-TEXT is not preserved.

## References

- `cue-2-ccd` (DerekPascarella) `Program.cs`; `cue2ccd` (mistydemeo).
- libmirage `images/image-ccd/parser.c`.
- Aaru `Aaru.Images/CloneCD` (PLBA/index handling, mixed Mode 2, hidden tracks).
- `data/cue2ccd/onetrack/`.
