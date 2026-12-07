# Test fixtures

Sample disc images used by the integration tests. These files are **not part
of the discforge binary**; they are only checked out locally for testing.

Each subdirectory corresponds to a source, documented by a `SOURCE.md` file
inside it. Tests skip gracefully when fixtures are absent, so CI and fresh
clones that have not fetched fixtures still pass.

## Layout

- `libcdio/` — test data from the [libcdio](https://www.gnu.org/software/libcdio/)
  project (`libcdio-2.0.0/test`). Covers CUE/BIN, TOC, ISO, and NRG.
  See `libcdio/SOURCE.md` for provenance and per-file license notes.
- `cue2ccd/` — real CloneCD `.ccd`/`.img`/`.sub` output from
  [cue2ccd](https://github.com/mistydemeo/cue2ccd). GPL-2.0 test data.
  See `cue2ccd/SOURCE.md`.
- `cyanrip/` — real DAO NRG and CUE fixtures from
  [cyanrip](https://github.com/cyanreg/cyanrip). GPL-2.0 test data.
  See `cyanrip/SOURCE.md`.

## Adding fixtures

1. Create `data/<source>/` with a `SOURCE.md` explaining where the files came
   from, their license, and how they were generated.
2. Add any new binary extensions to `.gitattributes`.
3. Reference fixtures in tests via the helper in `crates/discforge-core/tests/`
   that resolves paths relative to `CARGO_MANIFEST_DIR` and skips when the
   file is missing.
