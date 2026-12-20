![Build](../docs/banners/build.webp)

<p align="center">
  <a href="../README.md">Astryx</a> · <a href="../docs/build.md">Build</a> · <strong>UI sources</strong> · <a href="gpui/ASTRYX-PATCH.md">Windows</a>
</p>

# Astryx UI sources

The app and its widgets share one copy of GPUI. [Build from the repository root](../docs/build.md#run-locally).
All local crates live here, so you can work on them without a sibling checkout or symlink.

## Find a component

| Area | Source |
| --- | --- |
| Astryx widgets | [Controls](gpui-kit/src/controls.rs) · [Menus](gpui-kit/src/menu.rs) · [Theme](gpui-kit/src/theme.rs) · [Text input](gpui-kit/src/text_input.rs) |
| Icons | [SVG library](gpui-kit/assets/icons/) · [Registry](gpui-kit/src/icons.rs) |
| Windowing and rendering | [GPUI 0.2.2](gpui/) · [Windows patches](gpui/ASTRYX-PATCH.md) |
| Layout and text | [Taffy](taffy/) · [Font selection](zed-font-kit/) · [Unicode boundaries](unicode-segmentation/) |
| Native integration | [Window handles](raw-window-handle/) · [Tray](tray-icon/) · [Menus](muda/) |

## Add an icon

1. Place the SVG in [`gpui-kit/assets/icons/`](gpui-kit/assets/icons/).
2. In [`icons.rs`](gpui-kit/src/icons.rs), add a variant and the filename stem
   to `icons!`. For example, `ShieldBolt => "shield-bolt"` loads `shield-bolt.svg`.
3. Use the variant through [`crate::ui::Icon`](../src/ui/mod.rs) and rebuild.
   GPUI embeds these files at compile time.

## Updating

The root [Cargo.toml](../Cargo.toml) uses path dependencies and
`[patch.crates-io]` to share local crates across dependencies. Platform bindings and
other libraries still come from Cargo’s usual sources. Keep [Cargo.lock](../Cargo.lock)
with the sources so a registry update cannot silently displace a patch.

- Update GPUI, `gpui-macros` and the `gpui_*` crates together. Reapply the
  [Windows backend changes](gpui/ASTRYX-PATCH.md) and retain upstream license files.
- Omit examples from GPUI, Taffy and zed-font-kit, and benchmarks from
  unicode-segmentation. Remove their corresponding targets from the local manifests.
- Check both platforms. Each patched package should resolve under `vendor/`.
  Investigate any unused patch warning before committing.

```sh
cargo tree --locked --target aarch64-apple-darwin --target x86_64-pc-windows-gnu --prefix none
cargo check --locked
```

On an Apple silicon Mac with [MinGW and the Windows Rust target](../docs/build.md#windows-x64),
use rustup’s target libraries for the Windows check.

```sh
PATH="/opt/homebrew/opt/rustup/bin:$PATH" \
  cargo +stable check --locked --target x86_64-pc-windows-gnu
```

## Additional notices

| Component | License | Upstream |
| --- | --- | --- |
| Lucide and Feather icons | [Local notice](gpui-kit/assets/LICENSE-Lucide) | [Lucide 1.66.0](https://raw.githubusercontent.com/lucide-icons/lucide/1.66.0/LICENSE) |
| Taffy | [Local notice](taffy/LICENSE.md) | [Pinned source](https://raw.githubusercontent.com/DioxusLabs/taffy/599b1b7d7410d97e13bafc4c01fbe6d7a9cf060a/LICENSE.md) |

---

[← Build guide](../docs/build.md) · [Windows patch notes →](gpui/ASTRYX-PATCH.md)
