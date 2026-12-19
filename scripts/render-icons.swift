// Renders assets/logo/logo.svg to the app icons: assets/AppIcon.icns
// (macOS) and assets/AppIcon.ico (Windows), on a transparent canvas.
// Run: swift scripts/render-icons.swift
import AppKit

let root = URL(fileURLWithPath: CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : ".")
let svg = root.appendingPathComponent("assets/logo/logo.svg")
let template = try String(contentsOf: svg, encoding: .utf8)
func shield(_ color: String) -> NSImage {
    let source = template.replacingOccurrences(of: "fill=\"#fff\"", with: "fill=\"\(color)\"")
    guard let image = NSImage(data: Data(source.utf8)) else { fatalError("can't read \(svg.path)") }
    return image
}
let image = shield("#65ff00")

func png(_ size: Int, source: NSImage = image) -> Data {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8,
                               samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                               colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    rep.size = NSSize(width: size, height: size)
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    NSGraphicsContext.current?.imageInterpolation = .high
    NSColor.clear.set()
    NSRect(x: 0, y: 0, width: size, height: size).fill()
    source.draw(in: NSRect(x: 0, y: 0, width: size, height: size))
    NSGraphicsContext.restoreGraphicsState()
    if size == 1024 {
        let corner = rep.colorAt(x: 2, y: 2)!
        print("corner alpha at 1024: \(corner.alphaComponent)")
    }
    return rep.representation(using: .png, properties: [:])!
}

// macOS: an .iconset folder, then iconutil makes the .icns.
let iconset = root.appendingPathComponent("assets/logo/AppIcon.iconset")
try? FileManager.default.removeItem(at: iconset)
try! FileManager.default.createDirectory(at: iconset, withIntermediateDirectories: true)
for base in [16, 32, 128, 256, 512] {
    try! png(base).write(to: iconset.appendingPathComponent("icon_\(base)x\(base).png"))
    try! png(base * 2).write(to: iconset.appendingPathComponent("icon_\(base)x\(base)@2x.png"))
}
try! png(1024).write(to: root.appendingPathComponent("assets/logo/logo-1024.png"))
try! png(512).write(to: root.appendingPathComponent("assets/logo/logo-512.png"))

for (name, color) in [("lime", "#cef568"), ("white", "#ffffff")] {
    try png(512, source: shield(color)).write(to: root.appendingPathComponent("assets/logo/\(name)-512.png"))
}
let iconutil = Process()
iconutil.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
iconutil.arguments = ["-c", "icns", iconset.path, "-o", root.appendingPathComponent("assets/AppIcon.icns").path]
try iconutil.run()
iconutil.waitUntilExit()
guard iconutil.terminationStatus == 0 else { fatalError("iconutil failed") }
try FileManager.default.removeItem(at: iconset)

// Windows: an .ico holding PNG images (Vista and later read these).
let sizes = [16, 24, 32, 48, 64, 128, 256]
let images = sizes.map { png($0) }
var ico = Data([0, 0, 1, 0, UInt8(sizes.count), 0])
var offset = 6 + 16 * sizes.count
for (size, data) in zip(sizes, images) {
    let side = UInt8(size == 256 ? 0 : size)
    ico.append(contentsOf: [side, side, 0, 0, 1, 0, 32, 0])
    withUnsafeBytes(of: UInt32(data.count).littleEndian) { ico.append(contentsOf: $0) }
    withUnsafeBytes(of: UInt32(offset).littleEndian) { ico.append(contentsOf: $0) }
    offset += data.count
}
images.forEach { ico.append($0) }
try! ico.write(to: root.appendingPathComponent("assets/AppIcon.ico"))
print("done")
