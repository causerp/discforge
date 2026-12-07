# discforge format documentation

Reference notes for the disc image formats discforge reads and writes. These
are **implementation notes**, not authoritative specs — see each file's
"References" section for the original spec.

The purpose of these docs:

1. Record our understanding of each format's byte layout.
2. Note where discforge's implementation matches the reference and where it
   diverges (usually a documented limitation).
3. Give future maintainers the "why" behind parser choices.

## Formats

- [ISO](formats/iso.md) — cooked 2048-byte user data only
- [BIN/CUE](formats/bin-cue.md) — raw sectors + text TOC
- [CCD](formats/ccd.md) — CloneCD (`.ccd` + `.img` + `.sub`)
- [MDS](formats/mds.md) — Alcohol 120% (`.mds` + `.mdf`)
- [NRG](formats/nrg.md) — Nero (footer-terminated IFF-like container)
- [CHD](formats/chd.md) — MAME Compressed Hunks of Data (CD and DVD)

## Conventions used in these docs

- **LBA** = logical block address. LBA 0 is the first sector of track 1.
- **MSF** = minutes:seconds:frames. 75 frames per second.
  - "Disc convention": MSF `00:02:00` = LBA 0 (2-second lead-in is implicit).
  - "File-local convention": MSF `00:00:00` = start of file.
- **Raw sector** = 2352 bytes. Contains sync (12) + header (4) + user data
  (2048) + EDC (4) + ECC (276) for Mode 1, or sync + header + subheader (8)
  + user (2048 or 2324) + EDC/ECC for Mode 2.
- **Cooked sector** = 2048 bytes. Only the user data portion of a raw sector.
- **Sector size** in these docs means: bytes per sector *in the image file on
  disk*. A raw 2352 source and a cooked 2048 source can represent the same
  disc.

## Authoritative sources

- ISO 9660: ECMA-119.
- CD-ROM sector format: ECMA-130 (Yellow Book).
- CD audio: IEC 60908 (Red Book).
- Yellow Book / XA subheader details: Philips CD-ROM XA specification.
- Each format's community reverse-engineering notes (linked per file).
