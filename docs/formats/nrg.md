# NRG (Nero)

Disc image format created by Nero AG for Nero Burning ROM. Supports data,
audio, and mixed-mode discs. Uses a variant of the **Interchange File Format
(IFF)**: metadata is a chain of chunks in a **footer** at the end of the file,
not a header at the start.

## File structure

```
+----------------------------------+
|  Disc data (starts at byte 0)    |
|  Raw sectors, or cooked          |
+----------------------------------+
|  Chunk chain (IFF)               |
|  [CUEX][DAOX][CDTX][SINF][MTYP]  |
+----------------------------------+
|  Footer                          |
|  "NER5" + u64 offset  (v2)       |
|  "NERO" + u32 offset  (v1)       |
+----------------------------------+
                                EOF
```

**Byte order:** all multi-byte integers are big-endian.

**Footer:** the last 12 bytes (`NER5`) or 8 bytes (`NERO`) hold an **absolute**
big-endian byte offset to the first chunk.

**Lead-in:** DAO images produced by Nero/cyanrip include a 150-sector lead-in
at file offset 0. DAOX offsets are absolute file offsets, so the first track's
`index0` is usually 0 (lead-in start) while `index1` is the first program
sector. Discforge strips the lead-in so internal LBA 0 is the first program
sector. CUEX identifies it with a negative `index 0` LBA (`-150`), either on a
track-0 entry or on track 1.

## Chunks

### CUEX (v2) / CUES (v1) — cue points

8-byte entries:

| Size | Field |
|---|---|
| 1 | control / ADR byte |
| 1 | track number (BCD; `0xAA` = lead-out) |
| 1 | index number (BCD) |
| 1 | padding |
| 4 | signed big-endian LBA |

CUEX stores track/index positions but no byte offsets. It is used for pregaps,
lead-in detection, and control flags. The DAOX header's 13-byte MCN field is
preserved as the session catalog.

### DAOX (v2) / DAOI (v1) — DAO track offsets

DAOX header (22 bytes):

| Offset | Size | Field |
|---|---|---|
| 0  | 4  | chunk size duplicate |
| 4  | 13 | UPC/EAN-13 |
| 17 | 1  | padding |
| 18 | 2  | TOC type: `0x0000` audio, `0x0001` data, `0x2001` Mode 2 |
| 20 | 1  | first track |
| 21 | 1  | last track |

DAOX entries are 42 bytes (DAOI: 30 bytes, 32-bit offsets):

| Offset | Size | Field |
|---|---|---|
| 0  | 12 | ISRC |
| 12 | 2  | sector size |
| 14 | 2  | mode (low byte code) |
| 16 | 2  | unknown (`0x0001`) |
| 18 | 8  | index 0 / pregap start (absolute bytes) |
| 26 | 8  | index 1 / data start (absolute bytes) |
| 34 | 8  | index 2 / end + 1 (absolute bytes) |

### ETN2 (v2) / ETNF (v1) — TAO track offsets

ETN2 entries are **32 bytes**; ETNF entries are 20 bytes.

| Offset | ETN2 | ETNF | Field |
|---|---|---|---|
| 0  | 8 | 4 | track offset in file |
| 8  | 8 | 4 | track length in bytes |
| 16 | 4 | 4 | mode |
| 20 | 4 | 4 | start LBA on disc (program area) |
| 24 | 4 | 4 | unknown |
| 28 | 4 | — | track length in sectors |

ETN offsets are file offsets; TAO images generally have no lead-in. A gap
between a track's declared start LBA and the previous end is represented as a
synthesized pregap.

### Mode codes

| Code | Meaning | Sector size |
|---|---|---|
| `0x00` | Mode 1, user data only | 2048 |
| `0x02` | Mode 2 Form 1, user data only | 2048 |
| `0x03` | Mode 2 Form 2, user data only | 2336 |
| `0x05` | Mode 1 raw | 2352 |
| `0x06` | Mode 2 mixed raw | 2352 |
| `0x07` | Audio | 2352 |
| `0x08` | Audio (alternate) | 2352 |
| `0x0F` | Mode 1 raw + subchannel | 2448 |
| `0x10` | Audio + subchannel | 2448 |
| `0x11` | Mode 2 raw + subchannel | 2448 |

### SINF / MTYP / END!

- `SINF`: u32 track count.
- `MTYP`: u32 medium type (`1` for CD-ROM).
- `END!`: u32 size 0, terminates the chunk chain.

## What discforge does

**Reader** (`source/nrg.rs`):
1. Reads the footer, builds a chunk index, and parses CUEX/CUES, DAOX/DAOI,
   and ETN2/ETNF.
2. Prefers DAO chunks when both DAO and TAO chunks are present; it never
   concatenates both into the same session.
3. Uses DAOX pregap/start/end offsets, strips the DAO lead-in, and synthesizes
   TAO gaps from the ETN start-LBA field.
4. Decodes all mode codes above, including 2048/2336/2448, and surfaces
   interleaved subchannel.
5. Treats the program area as LBA 0 (150-sector lead-in removed).

**Writer** (`sink/nrg.rs`):
1. Writes a 150-sector zero lead-in, then all 2352-byte program sectors.
2. Emits `CUEX` (lead-in + index 0/1 per track + lead-out), `DAOX`, `SINF`,
   `MTYP`, `END!`, and the `NER5` footer.
3. DAOX offsets are absolute and include the lead-in.
4. When the source has subchannel, writes 2448-byte interleaved sectors and
   uses the `0x0F`/`0x10`/`0x11` mode codes; `--drop-subchannel` writes plain
   2352-byte sectors and reports the loss.

## Verified fixtures

- `data/libcdio/p1.nrg`: DAO audio, 150-sector lead-in, program area 302
  sectors; converting to BIN/CUE reproduces `p1.bin` byte-for-byte.
- `data/libcdio/videocd.nrg`: TAO/ETNF, 5 tracks, 1126 sectors of 2336 bytes;
  conversion wraps each payload as a raw 2352-byte Mode 2 sector.
- `data/cyanrip/cdda.nrg`: DAO audio, 150-sector lead-in + 450 program
  sectors; conversion reproduces `cdda.bin[0..450]` byte-for-byte.

## Limitations

- Multi-session images are read by concatenating tracks (with a warning);
  writers reject multi-session.
- NRG 2448 interleaved subchannel is read and written; CUEX/DAOX are
  emitted for DAO only.
- CUEX emission is correct for DAO; CUES/DAOI are read but not written.
- CD-TEXT (CDTX) is not preserved.

## References

- NRG format notes (Wikipedia, old revision 758921761).
- libmirage `images/image-nrg/parser.c`.
- Aaru `Aaru.Images/Nero` (CUEX/DAOX/ETN2/ETNF, TAO pregaps, mode table).
- cyanrip `tests/gen_fixtures.py` (real DAO NRG layout).
- `data/libcdio/p1.nrg`, `videocd.nrg`, `data/cyanrip/cdda.nrg`.
