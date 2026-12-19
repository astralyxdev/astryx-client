//! Windows builds embed `wintun.dll` (the TUN driver) when
//! ASTRYX_WINTUN_DLL points at it (scripts/package-windows.sh does);
//! otherwise an empty placeholder, and TUN stays unavailable. They also get
//! the app icon (assets/AppIcon.ico) and the Windows manifest as resources.

fn main() {
    let out = std::env::var("OUT_DIR").expect("OUT_DIR");
    let dest = std::path::Path::new(&out).join("wintun.dll");
    println!("cargo:rerun-if-env-changed=ASTRYX_WINTUN_DLL");
    match std::env::var("ASTRYX_WINTUN_DLL") {
        Ok(path) if !path.is_empty() => {
            println!("cargo:rerun-if-changed={path}");
            std::fs::copy(&path, &dest).expect("can't copy wintun.dll");
        }
        _ => std::fs::write(&dest, []).expect("can't write the wintun.dll placeholder"),
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resources(&out);
    }
}

/// The .exe's resources: its icon (Explorer, the taskbar, Alt-Tab) and
/// its manifest (Common Controls 6, DPI awareness, Windows 10/11). Without
/// the manifest Windows loads old comctl32 and the app can't start.
fn embed_resources(out: &str) {
    let root = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let ico = std::path::Path::new(&root).join("assets/AppIcon.ico");
    let manifest = std::path::Path::new(&root).join("assets/windows/astryx.manifest.xml");
    println!("cargo:rerun-if-changed={}", ico.display());
    println!("cargo:rerun-if-changed={}", manifest.display());
    let rc = std::path::Path::new(out).join("icon.rc");
    let path = |p: &std::path::Path| p.display().to_string().replace('\\', "/");
    std::fs::write(&rc, format!("1 ICON \"{}\"\n1 24 \"{}\"\n", path(&ico), path(&manifest)))
        .expect("can't write icon.rc");
    // On a Windows host this also locates the SDK's rc.exe for MSVC.
    #[cfg(windows)]
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_required()
        .expect("can't embed the Windows icon and manifest");

    #[cfg(not(windows))]
    cross_compile_resources(&rc, out);
}

#[cfg(not(windows))]
fn cross_compile_resources(rc: &std::path::Path, out: &str) {
    let object = std::path::Path::new(out).join("icon.o");
    println!("cargo:rerun-if-env-changed=WINDRES");
    let windres = std::env::var("WINDRES").unwrap_or_else(|_| "x86_64-w64-mingw32-windres".into());
    match std::process::Command::new(&windres)
        .args(["-O", "coff", "-i"])
        .arg(rc)
        .arg("-o")
        .arg(&object)
        .status()
    {
        Ok(status) if status.success() => println!("cargo:rustc-link-arg-bins={}", object.display()),
        _ => panic!("{windres} failed: the .exe needs its manifest to start"),
    }
}
