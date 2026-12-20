![Build](banners/build.webp)

<p align="center">
  <a href="../README.md">Astryx</a> · <a href="connect.md">Connect</a> · <a href="routing.md">Routing</a> · <a href="server-management.md">Servers</a> · <strong>Build</strong>
</p>

# Build Astryx from source

Run the app locally, package a release or work on the [UI](../vendor/README.md).
The repository includes the patched GPUI crates and Astryx widgets. Cargo fetches
the remaining dependencies from crates.io and GitHub on the first build.

[Prerequisites](#prerequisites) · [Run locally](#run-locally) · [Packaging](#package-on-macos) · [Tests](#run-the-tests)

## Prerequisites

Install Git, CMake and stable Rust with Cargo. Keep the checked-in
[`Cargo.lock`](../Cargo.lock) and run Cargo from the repository root so it reads
[`.cargo/config.toml`](../.cargo/config.toml).

### macOS

Install the Xcode Command Line Tools. The app builds GPUI with runtime shaders.
The macOS packaging script targets Apple silicon and sets macOS 13 as the minimum version.

### Windows

Use the MSVC Rust toolchain, Visual Studio C++ Build Tools and the Windows SDK.
For a native build with TUN, set `ASTRYX_WINTUN_DLL` to the matching Wintun DLL
in the PowerShell session where you run Cargo. Replace the path below with yours.

```powershell
$env:ASTRYX_WINTUN_DLL = 'C:\path\to\wintun.dll'
```

Without the DLL, [the build script](../build.rs) embeds an empty placeholder.
System proxy mode still works. The [Windows packaging script](#windows-x64)
on macOS obtains Wintun automatically.

## Run locally

```sh
git clone https://github.com/astralyxdev/astryx-client.git
cd astryx-client
cargo run --locked
```

On first launch, [import a connection](connect.md). Astryx downloads Xray or
mihomo from GitHub when a profile first needs it. The network helper is a
separate installation under **Settings** for [TUN mode](routing.md#choose-a-mode).

Debug and test builds leave login items untouched. To check
[Open at login](connect.md#open-at-login), use the packaged app.

## Package on macOS

Both scripts read the version from [Cargo.toml](../Cargo.toml) and write to
`dist/`. Run them from the repository root.

### Apple silicon

```sh
./scripts/package-macos.sh
```

The [macOS script](../scripts/package-macos.sh) produces `Astryx.app` and
`Astryx-<version>-arm64.dmg`. It signs the bundle ad hoc. macOS may ask you to
approve the first launch.

### Windows x64

Install MinGW-w64 and the Rust target once on the build Mac.

```sh
brew install rustup mingw-w64
rustup toolchain install stable --target x86_64-pc-windows-gnu
```

Then run the cross-build.

```sh
./scripts/package-windows.sh
```

The [Windows script](../scripts/package-windows.sh) verifies the pinned Wintun
archive, embeds the x64 DLL and checks the executable’s imports before copying
`Astryx-<version>-x64.exe` to `dist/`. See the [Windows patch notes](../vendor/gpui/ASTRYX-PATCH.md)
for the renderer and startup checks.

## Run the tests

```sh
cargo check --locked
cargo test --locked -p astryx
```

The default Rust suite skips tests marked `#[ignore]`. Some of those tests use
saved connections and make live requests. On Unix, run the Python server tests
separately. They mock VPS operations.

```sh
python3 -B -m unittest discover -s src/admin -p 'test_*.py'
```

To measure the HTTP bridge, run the loopback benchmark separately. It transfers
128 MiB in each direction per round through a local mock proxy, discards a warm-up
round and prints nine samples. Compare the median for each direction on the same
machine. The numbers measure the relay on your computer, independent of your ISP.

```sh
cargo test --locked -p astryx proxy::http_bridge::tests::loopback_throughput -- --exact --ignored --nocapture
```

## Source map

| Area | Start here |
| --- | --- |
| App window, menus and tray | [Entry point](../src/main.rs) · [App views](../src/app/) · [Tray](../src/tray/) |
| Connections and routing | [Tunnel](../src/proxy/tunnel.rs) · [Rule compiler](../src/proxy/rules.rs) · [Profiles](../src/proxy/store.rs) |
| Server management | [SSH client](../src/admin/mod.rs) · [VPS operations](../src/admin/manage.py) · [Offline tests](server-management.md#offline-checks) |
| Interface and artwork | [UI dependencies](../vendor/README.md) · [Icon generator](../scripts/render-icons.swift) · [Logo source](../assets/logo/logo.svg) |

---

[← Servers](server-management.md) · [Explore the UI sources →](../vendor/README.md)
