# Astryx UI sources

Build from the repository root. No sibling checkout or symlink is needed.

- `gpui-kit/` contains Astryx's widgets, menus, theme and text input. To add an
  icon, put the SVG in `gpui-kit/assets/icons/` and register it in
  `gpui-kit/src/icons.rs`. The assets are embedded at compile time.
- `gpui/` is GPUI 0.2.2 with the [Windows shader patch](gpui/ASTRYX-PATCH.md).
  The app and kit both use this directory.
- `gpui-macros` and the `gpui_*` crates belong to the same GPUI release.
  The other local crates cover layout (Taffy), fonts, Unicode text boundaries,
  window handles, and the Windows tray and menus.

The root `Cargo.toml` uses path dependencies and `[patch.crates-io]` so
transitive users share these copies. Keep `Cargo.lock` with the sources:
a dependency update can otherwise select a newer registry version over a
patch. This is not a full offline Cargo mirror. Platform bindings and
general-purpose libraries still use Cargo's usual sources.

Astryx omits the upstream examples from GPUI, Taffy and zed-font-kit, and the
benchmarks from unicode-segmentation. When refreshing these crates, omit the
corresponding targets from their `Cargo.toml` files too.

## Updating

Keep upstream licenses and update the GPUI crates together. Reapply the
Windows shader patch when replacing GPUI. Check that the packages above
still resolve under `vendor/` and that no patch is reported as unused:

```sh
cargo tree --locked --target aarch64-apple-darwin --target x86_64-pc-windows-gnu --prefix none
cargo check --locked
# Use rustup's target libraries, not Homebrew's native-only rustc.
PATH="/opt/homebrew/opt/rustup/bin:$PATH" cargo +stable check --locked --target x86_64-pc-windows-gnu
```

The Windows check requires the MinGW toolchain described in
[`package-windows.sh`](../scripts/package-windows.sh).

Additional license notices: [Lucide / Feather](gpui-kit/assets/LICENSE-Lucide)
([source](https://raw.githubusercontent.com/lucide-icons/lucide/1.66.0/LICENSE))
and [Taffy](taffy/LICENSE.md)
([source](https://raw.githubusercontent.com/DioxusLabs/taffy/599b1b7d7410d97e13bafc4c01fbe6d7a9cf060a/LICENSE.md)).
