# Vendored libchdman-rs

Upstream: https://github.com/danifunker/libchdman-rs
Crate version: 0.289.7
Vendored commit: c74747d0801e11d0203da6bc9213d03cc80b105c

This copy exists to add CD subchannel access while keeping the CHD on-disk
format unchanged. The upstream prebuilt archive is deliberately bypassed;
`build.rs` always compiles the checked-in MAME CHD source (`mame-chd-src/`).

Keep the upstream BSD-3-Clause license (`LICENSE`) and MAME's notices
(`mame-chd-src/COPYING`) with this directory. Local changes are documented in
the root `THIRD_PARTY_NOTICES.md` and in this file's history.

## Verification

Regenerated with `scripts/vendor-mame.sh` against MAME 0.289 (`mame0289`,
commit `f34f02505e32c1993c6a782b6814232cbfc74e36`) on 2026-12-04.

- 329 files were produced.
- 327 files matched our vendored tree byte-for-byte.
- `src/lib/util/chd.cpp` intentionally differs: it contains the upstream
  libchdman-rs 0.289.4 one/two-hunk `compress_v5_map` fix documented in
  `PATCHES.md`.
- `3rdparty/flac/include/share/compat.h` additionally carries a MinGW
  `_fseeki64`/`_ftelli64` compatibility fix for 64-bit FLAC offsets,
  documented in `PATCHES.md`.
- Do not replace either file with stock MAME without reapplying the fixes.
