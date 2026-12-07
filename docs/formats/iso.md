# ISO 9660 (`.iso`)

Single-file image containing the user-data portion of an ISO 9660 filesystem.
Usually one Mode 1 data track with 2048-byte cooked sectors, but raw 2352-byte
and 2336-byte Mode 2 dumps also use the `.iso` extension.

## File structure

- **Cooked:** concatenated 2048-byte user-data sectors.
- **Raw:** concatenated 2352-byte sectors (sync + header + data + EDC/ECC).
- **Mode 2 payload:** concatenated 2336-byte sectors (8-byte subheader + data
  + EDC).

The filesystem structure lives in the data itself (primary volume descriptor
at LBA 16; see ECMA-119).

## What discforge does

**Reader** (`source/iso.rs`):
- Sniffs the first 12 bytes for the CD sync pattern; a raw image is detected
  regardless of size.
- Otherwise looks for an ISO 9660 primary volume descriptor at sector 16 for
  2048/2352/2336 layouts, then falls back to size divisibility.
- Reports one track with the correct mode and on-disk sector size.
- Normalizes raw/2336 sectors to 2352-byte raw sectors with regenerated
  headers/EDC/ECC where needed.

**Writer** (`sink/iso.rs`):
- Requires a single Mode 1 or Mode 2 Form 1 track.
- Writes only the 2048-byte user data (`[16..2064)` for Mode 1, `[24..2072)`
  for Mode 2 Form 1).
- `convert` starts at `INDEX 01`, so pregap/postgap sectors are not written;
  `plan_build` reports them as dropped (lossy when the pregap contains data).

## Limitations

- Audio-only and multi-track sources are rejected by the ISO *writer*.
- Mode 2 (including mixed Form 1/Form 2) is accepted; the writer takes the
  first 2048 bytes of each sector, so Form 2 bytes beyond that are dropped
  with a warning.
- Pregap/postgap are not representable.
- The ISO sector reader does not browse files; use `list`/`extract-files`
  (opticaldiscs) for filesystem extraction.
- A cooked 2048-byte image is assumed to be Mode 1; a Mode 2/2048 ISO still
  converts correctly because the user data is at the same offset.

## References

- ECMA-119 (ISO 9660).
- `data/libcdio/copying.iso`, `joliet.iso`, `test-udf1.iso`.
