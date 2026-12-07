# Local/vendored patches

## MAME `src/lib/util/chd.cpp`

MAME 0.289, commit `f34f02505e32c1993c6a782b6814232cbfc74e36`, contains a
`compress_v5_map` buffer-size bug: with a one- or two-hunk image, the
RLE-exported Huffman tree overflows the map buffer. Upstream libchdman-rs
0.289.4 carries a one-line fix in the vendored MAME source:

```diff
- int nbits_needed = (8*16) + (12 + std::max<int>({lengthbits+16, selfbits, parentbits}))*m_hunkcount;
+ int nbits_needed = (8*16) + (16*2*5) + (12 + std::max<int>({lengthbits+16, selfbits, parentbits}))*m_hunkcount;
```

This is the only difference between our `mame-chd-src/` and a fresh
`scripts/vendor-mame.sh` run against MAME 0.289. Reapply this patch if the
MAME subset is regenerated. Regression test:
`crates/discforge-core/tests/chd_zip.rs::vendored_mame_tiny_hd_map_roundtrips`.

All other `mame-chd-src/` files matched a fresh MAME 0.289 regeneration
(329 files total).

## FLAC MinGW compatibility

`3rdparty/flac/include/share/compat.h` maps `fseeko`/`ftello` to
`fseeko64`/`ftello64` under MinGW. mingw-w64 declares those with `_off64_t`,
which conflicts with FLAC's `FLAC__off_t` typedef. The MinGW branch now maps
to `_fseeki64`/`_ftelli64`, preserving 64-bit offsets and allowing the
vendored FLAC source to build for `x86_64-pc-windows-gnu` and
`aarch64-pc-windows-gnullvm`.
