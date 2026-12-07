# Third-party notices

discforge itself is MIT-0. Binary distributions include the following
permissive dependencies; their notices must be reproduced when required.

- **libchdman-rs** (BSD-3-Clause) statically links MAME's CHD core
  (BSD-3-Clause, © Aaron Giles). The copy under `third_party/libchdman-rs`
  is vendored and carries local subchannel additions; see its
  `VENDORED.md`. It carries one patched MAME file; see `PATCHES.md`. Used
  for CHD CD/DVD creation and extraction.
- **opticaldiscs** (MIT) — container detection and filesystem browsers.
- **nod** (MIT) — GameCube/Wii container readers.
- **zip** (MIT) — ZIP writing.
- **flate2** (MIT OR Apache-2.0) — gzip decompression.
- **egui-kit** (MIT-0) — pinned GUI design system and widgets.
- **eframe/egui** (MIT OR Apache-2.0) — GUI window and rendering.
- **indicatif** (MIT) — CLI progress bar.
- **rfd** (MIT) — native Open/Save file dialogs.
- **lucide-static-svg** (MIT/ISC) — embedded Lucide SVG icon data.
- **Inter** (SIL Open Font License 1.1) — bundled GUI body and bold fonts.
  The license text is in `crates/discforge-gui/assets/Inter-LICENSE.txt`.

See the dependency source/Cargo metadata for the complete license texts.
