# CHD (Compressed Hunks of Data)

discforge reads and writes CHD through a vendored copy of `libchdman-rs`,
which wraps MAME's `chd_file`/`cdrom_file` core. The vendored wrapper adds
subchannel access; the CHD on-disk format and MAME core are unchanged.

## Supported media

- **CD/GD-ROM CHD**: track metadata comes from `libchdman_rs::cd::list_tracks`;
  sectors are read by extracting through the public chdman-equivalent paths.
- **DVD CHD**: a flat run of 2048-byte sectors (`libchdman_rs::dvd`).

CHD is a container, not a filesystem. File listing/extraction is provided by
opticaldiscs; CHD DVD game images fall back through a temporary ISO when the
nested filesystem is not directly recognized.

## Writing

- CD: a temporary CUE/BIN is produced with the source track's sector layout
  (2048/2324/2336/2352), then passed to `cd::create_from_cue`. A single
  2048-byte MODE1 image uses `cd::create_from_iso`.
- DVD-based console flat images: a temporary ISO is passed to
  `dvd::create_from_iso`.
- CHD output is chosen automatically: `media_dvd` sources use CHD DVD,
  everything else uses CHD CD.

## What is exact

- Raw 2352-byte BIN/CUE to CHD CD and back is byte-identical on tested
  CD-based console/multi-track/pregap/audio images.
- Flat 2048-byte ISO to CHD DVD and back is byte-identical.
- CHD CD rewrite (CHD -> CHD) preserves the raw BIN exactly when the source
  is raw.

## Limitations

- **Subchannel:** the vendored libchdman wrapper adds `CdSubcodeReader` over
  the existing C++ `read_subcode` shim and generates `RW` CUE tracks with
  2448-byte frames for creation. CHD ↔ CCD/MDS/NRG/BIN+SUB preserves the
  96-byte subchannel. BIN/CUE without `.sub` cannot store it and warns.
- **Cooked 2048 CD tracks:** CHD CD creation follows MAME's normalization to
  2352-byte frames. User data is preserved, but a 2048-byte BIN/CUE layout
  cannot be reproduced byte-for-byte. CHD DVD preserves 2048 exactly.
- CUE text metadata (CATALOG/ISRC) is not guaranteed through CHD; warnings are
  emitted where it is dropped.
- Blu-ray CHD is not supported by libchdman's CD/DVD modules.
