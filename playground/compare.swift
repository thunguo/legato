import Foundation
import CoreGraphics
import ImageIO

struct Frame {
    let width: Int
    let height: Int
    let pixels: [UInt8]

    init(_ file: URL) throws {
        guard let src = CGImageSourceCreateWithURL(file as CFURL, nil),
              let image = CGImageSourceCreateImageAtIndex(src, 0, nil),
              let space = CGColorSpace(name: CGColorSpace.sRGB) else {
            throw CocoaError(.fileReadCorruptFile)
        }
        let w = image.width, h = image.height
        width = w
        height = h
        var bytes = [UInt8](repeating: 0, count: w*h*4)
        try bytes.withUnsafeMutableBytes { buffer in
            let flags = CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
            guard let ctx = CGContext(data: buffer.baseAddress, width: w, height: h,
                       bitsPerComponent: 8, bytesPerRow: w*4, space: space, bitmapInfo: flags) else {
                throw CocoaError(.fileReadUnknown)
            }
            ctx.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
        }
        pixels = bytes
    }
}

func compare(_ lhs: Frame, _ rhs: Frame) -> Bool {
    let w = lhs.width, h = lhs.height
    guard w == rhs.width, h == rhs.height else {
        print("Size changed \(w)x\(h) to \(rhs.width)x\(rhs.height)")
        return false
    }
    // A local shift in a small control can disappear in a whole-window average.
    let tile = 64, columns = (w+tile-1)/tile
    var changes = [Int](repeating: 0, count: columns*((h+tile-1)/tile))
    var count = 0
    for i in 0..<(w*h) {
        for c in 0..<4 where abs(Int(lhs.pixels[4*i+c])-Int(rhs.pixels[4*i+c])) > 28 {
            count += 1
            // AppKit recolors the three traffic lights when window activation changes.
            // Keep counting every pixel globally. For the known 2x capture geometry,
            // exempt only a red/yellow/green ↔ neutral transition from the tile limit.
            let x = i%w, y = i/w
            if ((w == 2280 && h == 1520) || (w == 1800 && h == 1380)),
               y >= 40, y <= 76, x >= 44, x <= 152,
               [62,98,134].contains(where: { center in
                   let dx = x - center, dy = y - 58
                   return dx*dx + dy*dy <= 17*17
               }) {
                func colorful(_ p: [UInt8]) -> Bool {
                    let r = p[i*4], g = p[i*4+1], b = p[i*4+2]
                    return max(r,g,b)-min(r,g,b) > 45
                }
                if colorful(lhs.pixels) != colorful(rhs.pixels) { break }
            }
            changes[y/tile*columns + x/tile] += 1
            break
        }
    }
    let peak = changes.max() ?? 0
    let index = changes.firstIndex(of: peak) ?? 0
    let percent = Double(count)*100.0 / Double(w*h)
    print(String(format: "%.4f%% Δ%d max=%d near (%d,%d)", percent, count, peak, index%columns*tile,index/columns*tile))
    return percent <= 0.4 && peak <= 490
}

func files(_ url: URL) throws -> Set<String> {
    Set(try FileManager.default.contentsOfDirectory(atPath: url.path).filter{$0.hasSuffix(".png")})
}

func run() throws {
    guard CommandLine.arguments.count == 3 else { print("compare BASELINE ACTUAL"); exit(2) }
    let a = URL(fileURLWithPath: CommandLine.arguments[1]), b = URL(fileURLWithPath: CommandLine.arguments[2])
    let base = try files(a), actual = try files(b)
    guard !base.isEmpty else {print("Empty baseline");exit(2)}
    var failed = 0
    for name in base.union(actual).sorted() {
        print(name, terminator: " ")
        guard base.contains(name),actual.contains(name) else {print("Missing image");failed += 1; continue}
        if try !compare(Frame(a.appendingPathComponent(name)), Frame(b.appendingPathComponent(name))) {
            print("FAIL \(name)")
            failed += 1
        }
    }
    print("\(base.union(actual).count) comparisons, \(failed) failed")
    if failed > 0 {exit(1)}
}
do {try run()} catch { print(error); exit(2) }
