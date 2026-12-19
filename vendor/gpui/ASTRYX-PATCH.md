# GPUI 0.2.2 patches for Astryx

These changes affect the Windows backend. Astryx provides its own executable
manifest and icon. The runtime shader build embeds HLSL and calls D3DCompile
on launch, including in release mode. This keeps both native builds and
MinGW cross-builds independent of fxc.exe.

- Jump list descriptions use the bounded UTF-16 buffer directly. Calling
  u_strlen made the loader require icuuc.dll before the app could start.
- The renderer uses IDXGIFactory2, creates a device once per adapter and
  tries the WARP software renderer if all hardware devices fail. Windows
  with native title bars present to the HWND without DirectComposition.
- DirectWrite can resolve fonts by family when GetMatchingFonts is
  unavailable. Delayed jobs use smol timers so a missing WinRT timer
  implementation cannot cancel tasks awaited by the UI.
- Window creation propagates initialization errors and includes the
  underlying cause in the startup dialog.

When updating GPUI, check the release executable's imports and launch it with
an empty profile. Exercise a connection and a live server switch to cover
timers, the status bar and restoration of the system proxy on disconnect.
