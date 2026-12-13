// jm-fileinfo: what is written inside files. Reads paths from stdin (each ended by a zero byte) and prints one JSON object
// per line: {"i": position, "shot": "2026-03-14", "camera": …}. Only reads. Uses macOS's own readers, nothing to install.
// Kept apart from the app so that a broken file can only end this process. Built by build-app.sh.
import AVFoundation
import Foundation
import ImageIO
import PDFKit

let images: Set = ["arw", "cr2", "cr3", "crw", "nef", "nrw", "raf", "dng", "orf", "rw2", "pef", "srw", "3fr", "fff", "iiq", "x3f", "rwl", "jpg", "jpeg", "heic", "heif", "hif", "png", "tif", "tiff", "psd", "psb", "webp"]
let videos: Set = ["mp4", "mov", "m4v"], office: Set = ["docx", "xlsx", "pptx"]
let day: DateFormatter = { let f = DateFormatter(); f.locale = Locale(identifier: "en_US_POSIX"); f.dateFormat = "yyyy-MM-dd"; return f }()

/// "2026:03:14 10:50:22" or "2026-03-14T…" -> "2026-03-14"
func dateText(_ v: Any?) -> String? {
    guard let s = v as? String, s.count >= 10 else { return nil }
    let d = s.prefix(10).replacingOccurrences(of: ":", with: "-")
    return d.range(of: "^(19|20)\\d\\d-(0[1-9]|1[0-2])-(0[1-9]|[12]\\d|3[01])$", options: .regularExpression) == nil ? nil : d
}
func text(_ v: Any?) -> String? {
    guard let v = v else { return nil }
    let s = ((v as? [Any])?.first.map { "\($0)" } ?? "\(v)").trimmingCharacters(in: CharacterSet.whitespacesAndNewlines.union(.controlCharacters))
    return s.isEmpty ? nil : String(s.prefix(120))
}
func image(_ u: URL, _ o: inout [String: Any]) {
    guard let s = CGImageSourceCreateWithURL(u as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary), let p = CGImageSourceCopyPropertiesAtIndex(s, 0, nil) as? [String: Any] else { return }
    func d(_ k: String) -> [String: Any] { p[k] as? [String: Any] ?? [:] }
    let ex = d("{Exif}"), ti = d("{TIFF}"), ip = d("{IPTC}"), au = d("{ExifAux}")
    o["shot"] = dateText(ex["DateTimeOriginal"]) ?? dateText(ex["DateTimeDigitized"])
    o["camera"] = text(ti["Model"]); o["lens"] = text(ex["LensModel"] ?? au["LensModel"])
    o["photographer"] = text(ti["Artist"]) ?? text(ip["Byline"]); o["title"] = text(ip["ObjectName"])
    if let r = Int(text(ip["StarRating"]) ?? ""), (1...5).contains(r) { o["rating"] = String(r) }
}
func video(_ u: URL, _ o: inout [String: Any]) {
    let a = AVURLAsset(url: u)
    // the camera's own clock when it is written as text with a time zone, else the moment in this Mac's time zone
    o["shot"] = dateText(a.creationDate?.stringValue) ?? a.creationDate?.dateValue.map { day.string(from: $0) }
    if let s = o["shot"] as? String, s < "1990" { o["shot"] = nil }   // cameras without a clock write 1904 or 1970
    o["camera"] = text(AVMetadataItem.metadataItems(from: a.metadata, filteredByIdentifier: .quickTimeMetadataModel).first?.stringValue) ?? text(AVMetadataItem.metadataItems(from: a.commonMetadata, filteredByIdentifier: .commonIdentifierModel).first?.stringValue)
}
func pdf(_ u: URL, _ o: inout [String: Any]) {
    guard let a = PDFDocument(url: u)?.documentAttributes else { return }
    o["title"] = text(a[PDFDocumentAttribute.titleAttribute]); o["author"] = text(a[PDFDocumentAttribute.authorAttribute])
    if let d = a[PDFDocumentAttribute.creationDateAttribute] as? Date { o["made"] = day.string(from: d) }
}
func officeDoc(_ u: URL, _ o: inout [String: Any]) {
    let p = Process(), out = Pipe(); p.executableURL = URL(fileURLWithPath: "/usr/bin/unzip"); p.arguments = ["-p", u.path, "docProps/core.xml"]
    p.standardOutput = out; p.standardError = FileHandle.nullDevice; p.standardInput = FileHandle.nullDevice
    guard (try? p.run()) != nil else { return }
    let d = out.fileHandleForReading.readDataToEndOfFile(); p.waitUntilExit()
    guard d.count < 1_000_000, let x = try? XMLDocument(data: d, options: .nodeLoadExternalEntitiesNever) else { return }
    func v(_ n: String) -> String? { text((try? x.nodes(forXPath: "//*[local-name()='\(n)']"))?.first?.stringValue) }
    o["title"] = v("title"); o["author"] = v("creator"); if let c = dateText(v("created")) { o["made"] = c }
}
func read(_ path: String) -> [String: Any] {
    var o: [String: Any] = [:]; let u = URL(fileURLWithPath: path), e = u.pathExtension.lowercased()
    // the older of "created" and "changed": copying a file makes a new "created" but keeps "changed"
    if let a = try? FileManager.default.attributesOfItem(atPath: path), let m = [a[.creationDate], a[.modificationDate]].compactMap({ $0 as? Date }).filter({ $0.timeIntervalSince1970 > 86400 }).min() { o["made"] = day.string(from: m) }
    if images.contains(e) { image(u, &o) } else if videos.contains(e) { video(u, &o) } else if e == "pdf" { pdf(u, &o) } else if office.contains(e) { officeDoc(u, &o) }
    return o
}

let paths = FileHandle.standardInput.readDataToEndOfFile().split(separator: 0).map { String(decoding: $0, as: UTF8.self) }
let lock = NSLock()
DispatchQueue.concurrentPerform(iterations: paths.count) { i in
    autoreleasepool {
        var o = read(paths[i]); o["i"] = i
        guard let d = try? JSONSerialization.data(withJSONObject: o) else { return }
        lock.lock(); FileHandle.standardOutput.write(d + Data([10])); lock.unlock()
    }
}
