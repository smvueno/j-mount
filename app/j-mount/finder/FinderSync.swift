// J-MOUNT Finder extension: adds "J-MOUNT ▸" to the right-click menu.
//  - inside J-MOUNT drives: Share, links, refresh (files, folders, empty space)
//  - on local files/folders under the home folder or /Volumes: one item per upload template + "Choose Template and Preview…"
// Actions are handed to the J-MOUNT app via jmount:// URLs.
import Cocoa
import FinderSync

class FinderSync: FIFinderSync {
    // the extension is sandboxed: NSHomeDirectory() would be its container, so ask the system for the real home folder
    static let home: String = {
        if let pw = getpwuid(getuid()), let dir = pw.pointee.pw_dir { return String(cString: dir) }
        return "/Users/" + NSUserName()
    }()
    static let mountsFile = home + "/Library/Application Support/j-mount/config/mounts.json"
    static let templatesFile = home + "/Library/Application Support/j-mount/config/templates.json"
    /// What each drive is and can do, from mounts.json. Entries without them are Google drives (the plan's "Shared interface").
    struct Drive { let dir: String; let provider: String; let link: Bool; let people: Bool }
    var drives: [Drive] = []
    /// What the open menu was built for. Finder can report a stale or empty selection by the time an item is clicked.
    var menuTarget: URL?

    override init() {
        super.init()
        refresh()
        Timer.scheduledTimer(withTimeInterval: 20, repeats: true) { [weak self] _ in self?.refresh() }
    }

    func refresh() {
        var a: [[String: Any]] = []
        do {
            let d = try Data(contentsOf: URL(fileURLWithPath: Self.mountsFile))
            a = (try JSONSerialization.jsonObject(with: d) as? [[String: Any]]) ?? []
        } catch { /* unreadable: still watch home + /Volumes below */ }
        drives = a.compactMap { m in
            guard let dir = m["dir"] as? String else { return nil }
            let p = (m["provider"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "drive"
            let caps = m["caps"] as? [String: Any]
            return Drive(dir: dir, provider: p, link: caps?["link"] as? Bool ?? (p == "drive"), people: caps?["people"] as? Bool ?? (p == "drive"))
        }
        // drives + the home folder + external volumes (upload menu). Badges are never drawn, so watching is cheap.
        // Watching "/Volumes" alone does not reach into the disks mounted there: each disk has to be listed itself.
        let disks = (FileManager.default.mountedVolumeURLs(includingResourceValuesForKeys: nil, options: [.skipHiddenVolumes]) ?? [])
            .filter { $0.path.hasPrefix("/Volumes/") }
        let dirs = Set(drives.map { URL(fileURLWithPath: $0.dir) } + [URL(fileURLWithPath: Self.home), URL(fileURLWithPath: "/Volumes")] + disks)
        if dirs != FIFinderSyncController.default().directoryURLs { FIFinderSyncController.default().directoryURLs = dirs }
    }

    /// The drive a path is in (the longest matching folder wins).
    func mount(of path: String) -> Drive? {
        drives.filter { path == $0.dir || path.hasPrefix($0.dir + "/") }.max { $0.dir.count < $1.dir.count }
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
    // (2026-12-13: every drive action did nothing). So an item carries a tag, and these lists say what the tag means.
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
        // items: the clicked/selected item. Empty space or sidebar: the folder itself (never an old selection).
        let probe = menuKind == .contextualMenuForItems ? (c.selectedItemURLs()?.first ?? c.targetedURL()) : c.targetedURL()
        menuTarget = probe
        if let p = probe?.path, let d = mount(of: p) { return driveMenu(d) }
        guard menuKind != .contextualMenuForSidebar else { return menu }
        // local folder: upload templates
        guard let pick = uploadSource(menuKind), !inMount(pick.folder.path) else { return menu }
        uploadPick = pick
        menuTemplates = []
        let p = pick.items.isEmpty ? pick.folder.path : pick.folder.path + "/" + pick.items[0]
        guard p.hasPrefix(Self.home + "/") || p.hasPrefix("/Volumes/") else { return menu }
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
        if let u = appURL("upload", q) { NSWorkspace.shared.open(u) }
    }

    /// jmount://<action>?key=value… with everything except unreserved characters and "/" percent-encoded
    /// (URLComponents leaves "+", "&" handling to chance; names like "+2025-04-06 - Client" must survive).
    func appURL(_ action: String, _ query: [String: String]) -> URL? {
        let ok = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~/")
        let q = query.sorted { $0.key < $1.key }
            .map { $0.key + "=" + ($0.value.addingPercentEncoding(withAllowedCharacters: ok) ?? "") }.joined(separator: "&")
        return URL(string: "jmount://" + action + "?" + q)
    }

    /// Items follow what the drive can do; the action travels as a tag into menuActions. Separators only between items that show.
    func driveMenu(_ d: Drive) -> NSMenu {
        let g = d.provider == "drive"
        let groups: [[(String, String)]] = [
            [d.people ? ("Share with People…", "share") : nil,
             d.link ? (g ? "Copy Google Drive Link" : "Copy Link", "copylink") : nil,
             d.link ? (g ? "Open in Google Drive (Browser)" : "Open Link in Browser", "web") : nil].compactMap { $0 },
            [("Create Shortcut on Desktop", "shortcut"), ("Copy Folder Path in Drive", "copypath")],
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
            NSWorkspace.shared.open(u)
        }
    }
}
