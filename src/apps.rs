//! Installed applications, for app rules.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct InstalledApp {
    pub name: String,
    pub path: String,
}

/// The `.app` bundles in the usual places, sorted by name. Blocking.
pub fn installed() -> Vec<InstalledApp> {
    let mut folders = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/Applications/Utilities"),
        PathBuf::from("/System/Applications"),
        PathBuf::from("/System/Applications/Utilities"),
    ];
    if let Some(home) = dirs::home_dir() {
        folders.push(home.join("Applications"));
    }
    let mut apps: Vec<InstalledApp> = folders.iter().flat_map(|f| bundles_in(f)).collect();
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps.dedup_by(|a, b| a.path == b.path);
    apps
}

fn bundles_in(folder: &Path) -> Vec<InstalledApp> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "app"))
        .filter_map(|p| {
            let name = p.file_stem()?.to_string_lossy().into_owned();
            Some(InstalledApp {
                name,
                path: p.to_string_lossy().into_owned(),
            })
        })
        .collect()
}

/// "Telegram" for `/Applications/Telegram.app`.
pub fn display_name(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

/// An app's Finder icon as a PNG, `size` points square (drawn at the
/// screen's scale). Main thread only (AppKit drawing).
#[cfg(target_os = "macos")]
pub fn icon_png(path: &str, size: f64) -> Option<Vec<u8>> {
    use objc2::AnyThread;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSCompositingOperation, NSImage, NSWorkspace};
    use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

    let icon = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(path));
    let canvas = NSImage::initWithSize(NSImage::alloc(), NSSize::new(size, size));
    // Deprecated but still the simplest way to draw one image into another
    // at the screen's scale; fine for small icons.
    #[allow(deprecated)]
    canvas.lockFocus();
    icon.drawInRect_fromRect_operation_fraction(
        NSRect::new(NSPoint::new(0., 0.), NSSize::new(size, size)),
        NSRect::ZERO,
        NSCompositingOperation::SourceOver,
        1.0,
    );
    #[allow(deprecated)]
    canvas.unlockFocus();
    let tiff = canvas.TIFFRepresentation()?;
    let bitmap = NSBitmapImageRep::imageRepWithData(&tiff)?;
    // SAFETY: an empty properties dictionary is valid for PNG.
    let png = unsafe { bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?;
    Some(png.to_vec())
}
