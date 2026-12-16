import AppKit
let args = CommandLine.arguments   // app out
let bundle = Bundle(path: args[1])!
let out = args[2]
let S: CGFloat = 3
let names: [(String, String?)] = [("Now: system network-drive symbol", nil), ("A  outline cloud + J", "jmount.cloud.outline"), ("B  filled cloud, J knocked out", "jmount.cloud.fill"), ("C  outline cloud + J + line below", "jmount.cloud.base")]
let rows = ["Photos", "Projects", "Team Share"]
func symbol(_ n: String?) -> NSImage {
  let cfg = NSImage.SymbolConfiguration(pointSize: 14, weight: .regular, scale: .medium)
  if let n = n { return NSImage(symbolName: n, bundle: bundle, variableValue: 1)!.withSymbolConfiguration(cfg)! }
  return NSImage(systemSymbolName: "externaldrive.connected.to.line.below", accessibilityDescription: nil)!.withSymbolConfiguration(cfg)!
}
func tinted(_ img: NSImage, _ c: NSColor, _ box: NSSize) -> NSImage {
  let r = NSImage(size: box)
  r.lockFocus()
  let s = img.size; let k = min(box.width / s.width, box.height / s.height, 1)
  let w = s.width * k, h = s.height * k
  let rect = NSRect(x: (box.width - w) / 2, y: (box.height - h) / 2, width: w, height: h)
  img.draw(in: rect)
  c.set(); rect.fill(using: .sourceAtop)
  r.unlockFocus(); return r
}
let pw: CGFloat = 215, ph: CGFloat = 132, gap: CGFloat = 14, head: CGFloat = 30
let W = (pw + gap) * 4 + gap, H = (ph + head + gap) * 2 + gap + 34
let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(W * S), pixelsHigh: Int(H * S), bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
NSGraphicsContext.saveGraphicsState()
let g = NSGraphicsContext(bitmapImageRep: rep)!; NSGraphicsContext.current = g
g.cgContext.scaleBy(x: S, y: S)
NSColor(white: 0.5, alpha: 1).setFill()   // backdrop mid-grey so both panels read
NSColor(calibratedWhite: 0.93, alpha: 1).setFill(); NSRect(x: 0, y: 0, width: W, height: H).fill()
let title = NSAttributedString(string: "Finder sidebar, Favorites: mount rows at real size (icon 16 pt, shown 3x). Tinted by Finder with the accent colour.", attributes: [.font: NSFont.systemFont(ofSize: 11, weight: .medium), .foregroundColor: NSColor(white: 0.2, alpha: 1)])
title.draw(at: NSPoint(x: gap, y: H - 24))
for (mi, dark) in [true, false].enumerated() {
  let bg = dark ? NSColor(calibratedRed: 0.17, green: 0.17, blue: 0.19, alpha: 1) : NSColor(calibratedRed: 0.90, green: 0.89, blue: 0.91, alpha: 1)
  let fg = dark ? NSColor(white: 0.92, alpha: 1) : NSColor(white: 0.12, alpha: 1)
  let sec = dark ? NSColor(white: 0.55, alpha: 1) : NSColor(white: 0.45, alpha: 1)
  let accent = dark ? NSColor(calibratedRed: 0.04, green: 0.52, blue: 1, alpha: 1) : NSColor(calibratedRed: 0, green: 0.48, blue: 1, alpha: 1)
  let top = H - 34 - CGFloat(mi) * (ph + head + gap)
  for (ci, (label, name)) in names.enumerated() {
    let x = gap + CGFloat(ci) * (pw + gap)
    let lab = NSAttributedString(string: (dark ? "dark  " : "light  ") + label, attributes: [.font: NSFont.systemFont(ofSize: 10.5), .foregroundColor: NSColor(white: 0.25, alpha: 1)])
    lab.draw(at: NSPoint(x: x, y: top - 16))
    let panel = NSRect(x: x, y: top - head - ph + 12, width: pw, height: ph)
    bg.setFill(); NSBezierPath(roundedRect: panel, xRadius: 8, yRadius: 8).fill()
    NSAttributedString(string: "Favorites", attributes: [.font: NSFont.systemFont(ofSize: 11, weight: .semibold), .foregroundColor: sec]).draw(at: NSPoint(x: panel.minX + 14, y: panel.maxY - 22))
    let img = symbol(name)
    for (ri, r) in rows.enumerated() {
      let ry = panel.maxY - 30 - 28 * CGFloat(ri + 1) + 6
      if ri == 0 { (dark ? NSColor(white: 1, alpha: 0.12) : NSColor(white: 0, alpha: 0.09)).setFill(); NSBezierPath(roundedRect: NSRect(x: panel.minX + 6, y: ry - 3, width: pw - 12, height: 26), xRadius: 6, yRadius: 6).fill() }
      tinted(img, accent, NSSize(width: 20, height: 18)).draw(in: NSRect(x: panel.minX + 14, y: ry, width: 20, height: 18))
      NSAttributedString(string: r, attributes: [.font: NSFont.systemFont(ofSize: 13), .foregroundColor: fg]).draw(at: NSPoint(x: panel.minX + 42, y: ry + 1))
    }
  }
}
NSGraphicsContext.restoreGraphicsState()
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: out))
print("ok", W * S, H * S)
