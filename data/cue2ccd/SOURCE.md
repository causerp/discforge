# cue2ccd test fixtures

Source: <https://github.com/mistydemeo/cue2ccd>, path
`testdata/onetrack/ccd/` (commit at the time of download: `main`).

Upstream license: **GPL-2.0**. These are vendored test data only; they are not
compiled into discforge and must be excluded from any distribution artifact.

| File | Purpose |
|---|---|
| `onetrack/basic_image.ccd` | Real `cue2ccd` CloneCD descriptor |
| `onetrack/basic_image.img` | 316-sector raw image |
| `onetrack/basic_image.sub` | Matching 96-byte-per-sector subchannel |

This fixture exercises the `PLBA` + `[TRACK] INDEX` layout that real
CloneCD/cue2ccd writers produce (`ALBA=-150` on every entry), including a
separate `.sub` companion.
