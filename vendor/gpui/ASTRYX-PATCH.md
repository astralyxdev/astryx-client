![Build](../../docs/banners/build.webp)

<p align="center">
  <a href="../../README.md">Astryx</a> · <a href="../../docs/build.md">Build</a> · <a href="../README.md">UI sources</a> · <strong>Windows</strong>
</p>

# GPUI 0.2.2 on Windows

Astryx supplies its own [executable manifest](../../assets/windows/astryx.manifest.xml)
and [app icon](../../assets/AppIcon.ico). The changes below keep the same Windows
backend usable for native builds and MinGW cross-builds.

## Rendering and startup

| Component | What the patch does |
| --- | --- |
| [Shader build](build.rs) | With `runtime_shaders`, GPUI embeds HLSL and calls `D3DCompile` on launch, including in release mode. Neither build path needs `fxc.exe`. |
| [DirectX devices](src/platform/windows/directx_devices.rs) | Uses `IDXGIFactory2`, creates a device once per adapter and falls back to WARP software rendering if all hardware devices fail. |
| [Presentation](src/platform/windows/directx_renderer.rs) | Windows with native title bars present directly to the HWND without DirectComposition. |
| [DirectWrite](src/platform/windows/direct_write.rs) | Resolves fonts by family when `GetMatchingFonts` is unavailable. |
| [Jump lists](src/platform/windows/destination_list.rs) | Reads descriptions from a bounded UTF-16 buffer. The previous `u_strlen` call made the loader require `icuuc.dll` at startup. |
| [Delayed jobs](src/platform/windows/dispatcher.rs) | Uses smol timers so a missing WinRT timer implementation cannot cancel tasks the UI is waiting for. |
| [Window creation](src/platform/windows/window.rs) | Propagates initialization errors to the [startup dialog](../../src/main.rs), where users can see the underlying cause. |

## Verify a GPUI update

1. [Check both targets](../README.md#updating) and [package the Windows executable](../../docs/build.md#windows-x64).
2. Review the imports in `target/windows-deps/imports.txt`. The packaging script
   rejects hard dependencies on ICU, MinGW runtimes or Wintun.
3. Launch the release executable on Windows with an empty profile. Check the
   window, text, tray and title bar.
4. In **System proxy** mode, connect to a test server and switch to a second one
   while connected. Confirm the status bar updates and the elapsed timer advances.
5. Disconnect and confirm Windows restores the previous system proxy settings.

---

[← UI sources](../README.md) · [Back to Astryx](../../README.md)
