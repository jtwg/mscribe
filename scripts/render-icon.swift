// Render the mscribe icon artwork into a macOS app icon PNG.
//
//   swift scripts/render-icon.swift assets/icon/mscribe.svg assets/icon/mscribe.png
//
// The artwork fills Apple's rounded-square icon shape (824 x 824 on a
// 1024 x 1024 canvas, the grid macOS icons have used since Big Sur), with
// transparent margins and a soft drop shadow. Text in the SVG must use fonts
// installed on this Mac.

import AppKit

let args = CommandLine.arguments
guard args.count == 3 else {
    FileHandle.standardError.write("usage: render-icon.swift INPUT.svg OUTPUT.png\n".data(using: .utf8)!)
    exit(1)
}
guard let art = NSImage(contentsOf: URL(fileURLWithPath: args[1])) else {
    FileHandle.standardError.write("could not read \(args[1])\n".data(using: .utf8)!)
    exit(1)
}

let canvas: CGFloat = 1024
let tile = NSRect(x: 100, y: 100, width: 824, height: 824)
let radius: CGFloat = 185.4

guard let rep = NSBitmapImageRep(
    bitmapDataPlanes: nil, pixelsWide: Int(canvas), pixelsHigh: Int(canvas),
    bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
    colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)
else { exit(1) }
rep.size = NSSize(width: canvas, height: canvas)

NSGraphicsContext.saveGraphicsState()
NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
NSGraphicsContext.current?.imageInterpolation = .high

let shape = NSBezierPath(roundedRect: tile, xRadius: radius, yRadius: radius)

// Soft shadow under the tile.
NSGraphicsContext.saveGraphicsState()
let shadow = NSShadow()
shadow.shadowColor = NSColor.black.withAlphaComponent(0.3)
shadow.shadowOffset = NSSize(width: 0, height: -10)
shadow.shadowBlurRadius = 28
shadow.set()
NSColor.black.setFill()
shape.fill()
NSGraphicsContext.restoreGraphicsState()

// The artwork, scaled to fill the tile and clipped to its shape.
NSGraphicsContext.saveGraphicsState()
shape.addClip()
art.draw(in: tile, from: .zero, operation: .copy, fraction: 1)
NSGraphicsContext.restoreGraphicsState()

NSGraphicsContext.restoreGraphicsState()

guard let png = rep.representation(using: .png, properties: [:]) else { exit(1) }
try png.write(to: URL(fileURLWithPath: args[2]))
