# libcdio test fixtures

Source: the `test/` directory of libcdio 2.0.0, available from
<https://www.gnu.org/software/libcdio/>.

Upstream license: **GPL-2.0-or-later**. The libcdio project ships these files
alongside its test suite.

## Important

These files are **vendored test data**, not part of discforge proper. They are
not compiled into any binary and are not distributed as part of any release
artifact. They exist only to exercise the parsers during local `cargo test`.

If discforge is ever packaged for distribution (Debian, Homebrew, cargo
publish with test data, etc.), the packaging step must exclude `data/libcdio/`
from the shipped tarball to avoid a GPL/MIT-0 license conflict.

Some files are small enough to be arguably non-copyrightable (a few kilobytes
of synthetic data). Others may not be. Provenance is not fully documented
upstream per file; treat the whole directory as GPL-2.0-or-later for
redistribution purposes.

## What each file tests

| Fixture(s) | Purpose |
|---|---|
| `cdda.cue`, `cdda.bin` | Audio CD, multiple tracks, no data |
| `isofs-m1.cue`, `isofs-m1.bin` | Single-track Mode 1 ISO9660 raw 2352 |
| `isofs-m1.toc` | Same disc in cdrdao TOC form (phase 3 target) |
| `p1.cue`, `p1.bin` | Mixed-mode disc, file-local MSF. **NOTE:** the CUE references `BOING.BIN`, which does not ship under that name. `libcdio_p1_cue_layout_with_companion` copies `p1.bin` to `BOING.BIN` in a temp dir to exercise the real 2-track layout. |
| `p1.nrg`, `videocd.nrg` | Real NRG containers. `p1.nrg` has a 150-sector lead-in and a 302-sector program area that is byte-identical to `p1.bin`; `videocd.nrg` is a TAO/ETNF image with 5 tracks and 1126 sectors of 2336 bytes. Exercised in `tests/libcdio.rs`. |
| `copying.iso`, `copying-rr.iso` | ISO9660 with Rock Ridge (cooked 2048) |
| `joliet.iso` | ISO9660 with Joliet (cooked 2048) |
| `test-udf1.iso`, `udf102.iso` | UDF filesystem images (cooked 2048) |
| `t1.toc` … `t10.toc`, `data*.toc`, `vcd2.toc` | cdrdao TOC variety (phase 3/5) |
| `cdtext.cdt`, `cdtext-libburnia.cdt` | CD-TEXT binary (out of scope) |
| `bad-*.cue`, `bad-*.toc` | Deliberately malformed; used for negative tests |
| `malformed.iso`, `malformed2.iso`, `bad-dir.iso` | Malformed ISOs; negative tests |

## Case-sensitivity notes

Several CUEs reference their companion BIN file in uppercase (`CDDA.BIN`,
`ISOFS-M1.BIN`), but the shipped fixture files are lowercase. On Linux the
reader's case-insensitive fallback resolves these; on case-insensitive
filesystems (Windows, macOS) they resolve exactly. The fallback is a
real-world feature, not just a fixture accommodation — many downloaded CUEs
reference files in a different case than what's on disk.
