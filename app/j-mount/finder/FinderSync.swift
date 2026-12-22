// J-MOUNT Finder extension: adds "J-MOUNT ▸" to the right-click menu.
//  - inside J-MOUNT drives: Share, links, refresh (files, folders, empty space)
//  - on local files/folders under the home folder or on an external disk: one item per upload template +
//    "Choose Template and Preview…"
// Built twice (build-app.sh, docs/finder.md rule 9): Finder draws one sidebar symbol on every folder an extension
// registers, taken from the app that extension sits in. JMountFinder (in J-MOUNT: its own symbol) registers the mounts
// and the home folder; JMountDisks (-D DISKS, in the helper app "J-MOUNT Disks": the standard disk symbol) registers
// external disks, so they keep their normal look.
// Actions are handed to the J-MOUNT app via jmount:// URLs.
import Cocoa
import FinderSync
import os

class FinderSync: FIFinderSync {
    // the extension is sandboxed: NSHomeDirectory() would be its container, so ask the system for the real home folder
    static let home: String = {
        if let pw = getpwuid(getuid()), let dir = pw.pointee.pw_dir { return String(cString: dir) }
        return "/Users/" + NSUserName()
    }()
    static let mountsFile = home + "/Library/Application Support/j-mount/config/mounts.json"
    static let templatesFile = home + "/Library/Application Support/j-mount/config/templates.json"
    /// What each mount is and can do, from mounts.json. Entries without them are Google drives (the plan's "Shared interface").
    struct Drive { let name: String; let dir: String; let provider: String; let link: Bool; let people: Bool }
    var drives: [Drive] = []
    /// What the open menu was built for. Finder can report a stale or empty selection by the time an item is clicked.
    var menuTarget: URL?

    static let log = Logger(subsystem: "com.jmount.app.finder", category: "menu")
    /// Mount points + filesystem ids of the mounts, as the kernel lists them. A remount keeps the path but changes the id.
    var mountSignature = ""
    var assigned = false

    override init() {
        super.init()
        refresh("start")
        Timer.scheduledTimer(withTimeInterval: 20, repeats: true) { [weak self] _ in self?.refresh("timer") }
        // a mount switched off/on is a new filesystem under the same path: Finder must be told again
        let nc = NSWorkspace.shared.notificationCenter
        for n in [NSWorkspace.didMountNotification, NSWorkspace.didUnmountNotification, NSWorkspace.didRenameVolumeNotification] {
            nc.addObserver(forName: n, object: nil, queue: .main) { [weak self] _ in self?.refresh("volume change") }
        }
    }

    /// The kernel's mount table only (getmntinfo reads memory, never the drives: a frozen NFS drive cannot hang this).
    func signature(of dirs: [String]) -> String {
        var buf: UnsafeMutablePointer<statfs>?
        let n = getmntinfo(&buf, MNT_NOWAIT)
        var table: [String: String] = [:]
        if n > 0, let b = buf {
            for i in 0..<Int(n) {
                var e = b[i]
                let on = withUnsafePointer(to: &e.f_mntonname) { $0.withMemoryRebound(to: CChar.self, capacity: Int(MAXPATHLEN)) { String(cString: $0) } }
                table[on] = "\(e.f_fsid.val.0).\(e.f_fsid.val.1)"
            }
        }
        return dirs.sorted().map { "\($0)=\(table[$0] ?? "-")" }.joined(separator: ";")
    }

    func refresh(_ reason: String = "refresh") {
        var a: [[String: Any]] = []
        do {
            let d = try Data(contentsOf: URL(fileURLWithPath: Self.mountsFile))
            a = (try JSONSerialization.jsonObject(with: d) as? [[String: Any]]) ?? []
        } catch { /* unreadable: still watch home below */ }
        drives = a.compactMap { m in
            guard let dir = m["dir"] as? String else { return nil }
            let p = (m["provider"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "drive"
            let caps = m["caps"] as? [String: Any]
            return Drive(name: (m["name"] as? String) ?? "mount", dir: dir, provider: p, link: caps?["link"] as? Bool ?? (p == "drive"), people: caps?["people"] as? Bool ?? (p == "drive"))
        }
        // Badges are never drawn, so watching is cheap.
#if DISKS
        // external disks only (upload menu). Watching "/Volumes" alone does not reach into the disks mounted there.
        let dirs = Set(Self.externalDisks().map { URL(fileURLWithPath: $0) })
#else
        // mounts + the home folder (upload menu).
        // NEVER register a disk that is not ours here (USB, other apps' mounts, anything in /Volumes): Finder draws
        // J-MOUNT's symbol on every folder this extension registers. External disks belong to JMountDisks.
        // Each mount's own folder must be listed: without it the menu is missing inside the mount. Finder then draws the
        // drive's sidebar favourite from the app's CFBundleSymbolName (src-tauri/Info.plist), see docs/ui-design.md.
        let dirs = Set(drives.map { URL(fileURLWithPath: $0.dir) } + [URL(fileURLWithPath: Self.home)])
#endif
        let sig = signature(of: drives.map { $0.dir })
        let c = FIFinderSyncController.default()
        let same = dirs == c.directoryURLs
        guard !same || sig != mountSignature || !assigned else { return }
        let remounted = same && assigned
        if remounted {
            // same set but a new filesystem under a drive: drop the mounts first so Finder registers them anew
            c.directoryURLs = dirs.filter { u in !drives.contains { $0.dir == u.path } }
        }
        c.directoryURLs = dirs
        mountSignature = sig; assigned = true
        let list = dirs.map { $0.absoluteString }.sorted().joined(separator: " ")
        Self.log.notice("directoryURLs assigned: \(dirs.count, privacy: .public) urls, reason \(reason, privacy: .public), remount \(remounted, privacy: .public), mounts [\(sig, privacy: .public)] urls [\(list, privacy: .public)]")
    }

    /// Disks Finder shows with the standard external-disk symbol: local (never a network mount, so asking about one
    /// cannot hang), visible, under /Volumes, not internal. From the kernel's mount table, like signature(of:).
    static func externalDisks() -> [String] {
        var buf: UnsafeMutablePointer<statfs>?
        let n = getmntinfo(&buf, MNT_NOWAIT)
        guard n > 0, let b = buf else { return [] }
        var out: [String] = []
        for i in 0..<Int(n) {
            var e = b[i]
            guard e.f_flags & UInt32(MNT_LOCAL) != 0, e.f_flags & UInt32(MNT_DONTBROWSE) == 0 else { continue }
            let on = withUnsafePointer(to: &e.f_mntonname) { $0.withMemoryRebound(to: CChar.self, capacity: Int(MAXPATHLEN)) { String(cString: $0) } }
            guard on.hasPrefix("/Volumes/") else { continue }
            let v = try? URL(fileURLWithPath: on).resourceValues(forKeys: [.volumeIsInternalKey])
            if v?.volumeIsInternal == true { continue }
            out.append(on)
        }
        return out
    }

    /// The mount a path is in (the longest matching folder wins).
    func mount(of path: String) -> Drive? {
        // tolerate a trailing slash on either side (the mount's own top folder may arrive as ".../Name/")
        func norm(_ s: String) -> String { s.count > 1 && s.hasSuffix("/") ? String(s.dropLast()) : s }
        let path = norm(path)
        return drives.filter { let d = norm($0.dir); return path == d || path.hasPrefix(d + "/") }.max { $0.dir.count < $1.dir.count }
    }
    func inMount(_ path: String) -> Bool { mount(of: path) != nil }
    /// Tiny file, so it is read on every menu open and is always current.
    func templates() -> [(id: String, name: String, move: Bool)] {
        guard let d = try? Data(contentsOf: URL(fileURLWithPath: Self.templatesFile)),
              let a = try? JSONSerialization.jsonObject(with: d) as? [[String: Any]] else { return [] }
        return a.compactMap { t in
            guard let id = t["id"] as? String, let name = t["name"] as? String else { return nil }
            return (id, name, (t["transferMode"] as? String) == "move")
        }
    }
    func isFolder(_ u: URL) -> Bool {
        var d: ObjCBool = false
        return u.hasDirectoryPath || (FileManager.default.fileExists(atPath: u.path, isDirectory: &d) && d.boolValue)
    }
    /// What an upload from this menu would send: one whole folder (items empty), or picked items inside `folder`.
    struct UploadPick { let folder: URL; let items: [String] }
    var uploadPick: UploadPick?
    // Finder rebuilds our menu items on its side and keeps only title, image and tag: representedObject is lost
    // (2026-12-13: every mount action did nothing). So an item carries a tag, and these lists say what the tag means.
    var menuActions: [String] = []
    var menuTemplates: [String] = []
    func uploadSource(_ kind: FIMenuKind) -> UploadPick? {
        let c = FIFinderSyncController.default()
        guard kind == .contextualMenuForItems else { return c.targetedURL().map { UploadPick(folder: $0, items: []) } }
        guard let sel = c.selectedItemURLs(), !sel.isEmpty else { return nil }
        if sel.count == 1, isFolder(sel[0]) { return UploadPick(folder: sel[0], items: []) }
        // files, or several items: they must sit in the same folder
        let parent = sel[0].deletingLastPathComponent()
        guard sel.allSatisfy({ $0.deletingLastPathComponent().path == parent.path }) else { return nil }
        return UploadPick(folder: parent, items: sel.map { $0.lastPathComponent })
    }

    override func menu(for menuKind: FIMenuKind) -> NSMenu {
        let menu = NSMenu(title: "")
        guard menuKind == .contextualMenuForItems || menuKind == .contextualMenuForContainer || menuKind == .contextualMenuForSidebar else { return menu }
        let c = FIFinderSyncController.default()
        // items: the clicked/selected item. Sidebar: the clicked sidebar entry, which Finder reports as the selection
        // (targetedURL is the folder open in the window, often another place). Empty space: the folder itself (never an
        // old selection).
        let probe: URL?
        switch menuKind {
        case .contextualMenuForItems: probe = c.selectedItemURLs()?.first ?? c.targetedURL()
        case .contextualMenuForSidebar: probe = c.selectedItemURLs()?.first
        default: probe = c.targetedURL()
        }
        menuTarget = probe
        let sel = (c.selectedItemURLs() ?? []).prefix(3).map { $0.path }.joined(separator: " | ")
        Self.log.notice("menu kind \(menuKind.rawValue, privacy: .public) target \(c.targetedURL()?.path ?? "nil", privacy: .public) selected [\(sel, privacy: .public)] probe \(probe?.path ?? "nil", privacy: .public) drive \(probe.flatMap { self.mount(of: $0.path) }?.dir ?? "none", privacy: .public)")
        if let p = probe?.path, let d = mount(of: p) { return driveMenu(d) }
        guard menuKind != .contextualMenuForSidebar else { return menu }
        // local folder: upload templates
        guard let pick = uploadSource(menuKind), !inMount(pick.folder.path) else { return menu }
        uploadPick = pick
        menuTemplates = []
        let p = pick.items.isEmpty ? pick.folder.path : pick.folder.path + "/" + pick.items[0]
#if DISKS
        guard p.hasPrefix("/Volumes/") else { return menu }
#else
        guard p.hasPrefix(Self.home + "/") else { return menu }
#endif
        let sub = NSMenu(title: "J-MOUNT")
        let head = NSMenuItem(title: pick.items.isEmpty ? "Upload This Folder" : pick.items.count == 1 ? "Upload This Item" : "Upload \(pick.items.count) Selected Items", action: nil, keyEquivalent: ""); head.isEnabled = false; sub.addItem(head)
        for t in templates() {
            let it = NSMenuItem(title: "Upload to “" + t.name + "”" + (t.move ? " (moves files off this Mac)" : ""), action: #selector(upload(_:)), keyEquivalent: "")
            menuTemplates.append(t.id); it.tag = menuTemplates.count; sub.addItem(it)
        }
        sub.addItem(.separator())
        let choose = NSMenuItem(title: "Choose Template and Preview…", action: #selector(upload(_:)), keyEquivalent: ""); choose.tag = 0; sub.addItem(choose)
        menu.addItem(topItem(sub))
        return menu
    }

    func topItem(_ sub: NSMenu) -> NSMenuItem {
        let top = NSMenuItem(title: "MOUNT", action: nil, keyEquivalent: "")
        let dark = NSApp.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        if let img = Bundle(for: FinderSync.self).image(forResource: dark ? "menuicon-light" : "menuicon-dark") { img.size = NSSize(width: 16, height: 16); top.image = img }
        top.submenu = sub
        return top
    }

    @objc func upload(_ sender: NSMenuItem) {
        // use what the menu was built for: Finder may have cleared or changed the selection by now
        guard let pick = uploadPick else { return }
        var q = ["path": pick.folder.path]
        if !pick.items.isEmpty { q["items"] = pick.items.joined(separator: "/") }
        if sender.tag >= 1 && sender.tag <= menuTemplates.count { q["template"] = menuTemplates[sender.tag - 1] }
        if let u = appURL("upload", q) { send(u, activate: true) }
    }

    /// Hand a jmount:// link to the app. A plain open() makes J-MOUNT the front app, and macOS holds back the banners of the
    /// front app ("Link copied" would only show after a click elsewhere). So actions that open no window must not activate
    /// the app: Finder keeps focus. Actions that open a J-MOUNT window (Share, Upload) do activate it.
    func send(_ url: URL, activate: Bool) {
        let cfg = NSWorkspace.OpenConfiguration()
        cfg.activates = activate
        NSWorkspace.shared.open(url, configuration: cfg) { _, error in
            if let error = error { NSLog("J-MOUNT Finder: open failed: %@", error.localizedDescription) }
        }
    }

    /// jmount://<action>?key=value… with everything except unreserved characters and "/" percent-encoded
    /// (URLComponents leaves "+", "&" handling to chance; names like "+2025-04-06 - Client" must survive).
    func appURL(_ action: String, _ query: [String: String]) -> URL? {
        let ok = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~/")
        let q = query.sorted { $0.key < $1.key }
            .map { $0.key + "=" + ($0.value.addingPercentEncoding(withAllowedCharacters: ok) ?? "") }.joined(separator: "&")
        return URL(string: "jmount://" + action + "?" + q)
    }

    /// Items follow what the mount can do; the action travels as a tag into menuActions. Separators only between items that show.
    func driveMenu(_ d: Drive) -> NSMenu {
        let g = d.provider == "drive"
        let groups: [[(String, String)]] = [
            [d.people ? ("Share with People…", "share") : nil,
             d.link ? (g ? "Copy Google Drive Link" : "Copy Link", "copylink") : nil,
             d.link ? (g ? "Open in Google Drive (Browser)" : "Open Link in Browser", "web") : nil].compactMap { $0 },
            [("Create Shortcut on Desktop", "shortcut"), ("Copy Path in \(d.name)", "copypath")],
            [(g ? "Reload from Google Drive" : "Reload", "refresh")]].filter { !$0.isEmpty }
        let sub = NSMenu(title: "J-MOUNT")
        menuActions = []
        for (i, grp) in groups.enumerated() {
            if i > 0 { sub.addItem(.separator()) }
            for (title, action) in grp {
                let it = NSMenuItem(title: title, action: #selector(run(_:)), keyEquivalent: ""); it.tag = menuActions.count; menuActions.append(action); sub.addItem(it)
            }
        }
        let menu = NSMenu(title: "")
        menu.addItem(topItem(sub))
        return menu
    }

    @objc func run(_ sender: NSMenuItem) {
        let c = FIFinderSyncController.default()
        guard sender.tag >= 0 && sender.tag < menuActions.count,
              let url = menuTarget ?? c.selectedItemURLs()?.first ?? c.targetedURL() else { NSLog("J-MOUNT Finder: no target"); return }
        let action = menuActions[sender.tag]
        NSLog("J-MOUNT Finder: action %@", action)
        if let u = appURL(action, ["path": url.path]) {
            NSLog("J-MOUNT Finder: %@", u.absoluteString)
            let opensWindow: Set = ["share"]
            send(u, activate: opensWindow.contains(action))
        }
    }
}
