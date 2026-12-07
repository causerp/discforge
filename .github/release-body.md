# discforge

Convert and extract CD/DVD disc images. The CLI is scriptable; the GUI shares
the same conversion core and adds a single-window workflow with progress,
themes, and translations.

- **CLI** — `discforge` for scripts, CI, and headless use.
- **GUI** — `discforge-gui`, a desktop app. The GUI includes the conversion
  logic, so the CLI package is not required for desktop use. Linux GUI builds
  use glibc because the window backend loads X11 at runtime.

## Download

| Platform | CLI | GUI | AppImage |
| --- | --- | --- | --- |
| Linux x86_64 | `discforge-cli-<tag>-x86_64-unknown-linux-musl.tar.gz` | `discforge-gui-<tag>-x86_64-unknown-linux-gnu.tar.gz` | `discforge-gui-<tag>-x86_64-unknown-linux-gnu.AppImage.zip` |
| Linux ARM64 | `discforge-cli-<tag>-aarch64-unknown-linux-musl.tar.gz` | `discforge-gui-<tag>-aarch64-unknown-linux-gnu.tar.gz` | `discforge-gui-<tag>-aarch64-unknown-linux-gnu.AppImage.zip` |
| Windows x86_64 | `discforge-cli-<tag>-x86_64-pc-windows-gnu.zip` | `discforge-gui-<tag>-x86_64-pc-windows-gnu.zip` | — |
| Windows ARM64 | `discforge-cli-<tag>-aarch64-pc-windows-gnullvm.zip` | `discforge-gui-<tag>-aarch64-pc-windows-gnullvm.zip` | — |
| macOS ARM64 | `discforge-cli-<tag>-aarch64-apple-darwin.tar.gz` | `discforge-gui-<tag>-aarch64-apple-darwin.zip` | — |

## Notes

- The AppImage is Type 2 and needs FUSE 2, or run it with
  `--appimage-extract-and-run`. It is shipped as a zip with the README and
  license; extract before running.
- The macOS GUI is an unsigned `.app` bundle; the CLI is a separate archive.
