#!/usr/bin/env bash
# Renders assets/macos/icon{,-small}.svg into assets/macos/AppIcon.icns.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SRC="$ROOT/assets/macos"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

ICONSET="$WORK/AppIcon.iconset"
mkdir -p "$ICONSET"

cat > "$WORK/render.swift" <<'SWIFT'
import AppKit

let args = CommandLine.arguments
guard args.count == 4, let px = Int(args[3]) else {
    FileHandle.standardError.write("usage: render <svg> <out.png> <px>\n".data(using: .utf8)!)
    exit(2)
}
let svgPath = args[1], outPath = args[2]
let size = CGFloat(px)
let full = NSRect(x: 0, y: 0, width: size, height: size)

guard let svg = NSImage(contentsOfFile: svgPath) else {
    FileHandle.standardError.write("cannot load \(svgPath)\n".data(using: .utf8)!)
    exit(1)
}

// Genuinely sRGB, premultiplied RGBA, exact pixel size.
func makeContext(_ n: Int) -> CGContext {
    let cs = CGColorSpace(name: CGColorSpace.sRGB)!
    return CGContext(data: nil, width: n, height: n, bitsPerComponent: 8, bytesPerRow: 0,
        space: cs, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
}
func render(_ cg: CGContext, _ body: () -> Void) {
    let ctx = NSGraphicsContext(cgContext: cg, flipped: false)
    ctx.imageInterpolation = .high
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = ctx
    body()
    NSGraphicsContext.restoreGraphicsState()
}

// 1. Rasterise the SVG alone (no shadow) at exact pixel size.
let bodyCtx = makeContext(px)
render(bodyCtx) {
    svg.draw(in: full, from: .zero, operation: .sourceOver, fraction: 1.0)
}
let bodyImg = NSImage(cgImage: bodyCtx.makeImage()!, size: NSSize(width: size, height: size))

// 2. Draw that bitmap once with a single soft shadow.
let outCtx = makeContext(px)
render(outCtx) {
    let sh = NSShadow()
    sh.shadowColor = NSColor(srgbRed: 0, green: 0, blue: 0, alpha: 0.30)
    sh.shadowOffset = NSSize(width: 0, height: -10.0 / 1024.0 * size)
    sh.shadowBlurRadius = 24.0 / 1024.0 * size
    sh.set()
    bodyImg.draw(in: full, from: .zero, operation: .sourceOver, fraction: 1.0)
}
let rep = NSBitmapImageRep(cgImage: outCtx.makeImage()!)
guard let png = rep.representation(using: .png, properties: [:]) else { exit(1) }
try! png.write(to: URL(fileURLWithPath: outPath))
SWIFT

# Swift's @main-less script: compile once.
swiftc -O -o "$WORK/render" "$WORK/render.swift"

render() { # name pixels
  local name="$1" px="$2" svg="$SRC/icon.svg"
  if [[ "$px" -le 32 ]]; then svg="$SRC/icon-small.svg"; fi
  "$WORK/render" "$svg" "$ICONSET/$name.png" "$px"
}

render icon_16x16 16
render icon_16x16@2x 32
render icon_32x32 32
render icon_32x32@2x 64
render icon_128x128 128
render icon_128x128@2x 256
render icon_256x256 256
render icon_256x256@2x 512
render icon_512x512 512
render icon_512x512@2x 1024

iconutil -c icns "$ICONSET" -o "$SRC/AppIcon.icns"
echo "Wrote $SRC/AppIcon.icns"
