// Upload templates: pure logic (template -> folders, file types, filters, rclone arguments). No uploads here.
// The model and its safety rules: docs/upload-templates.md
use crate::names::{self, Keep};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Junk rules shared with the mounts (scripts/filters.txt), plus Icon\r (Finder custom-icon files).
const FILTERS_TXT: &str = include_str!("../../../../scripts/filters.txt");
pub fn junk_rules() -> Vec<String> {
    let mut v: Vec<String> = FILTERS_TXT.lines().map(|l| l.trim()).filter(|l| l.starts_with("- ")).map(|l| l.to_string()).collect();
    v.push("- Icon?".into());
    v
}

// ---------- file types ----------
/// Groups of file endings the pages offer by name. In include/exclude lists a group is written "@RAW".
pub const KINDS: [(&str, &[&str]); 9] = [
    ("RAW", &["arw", "cr2", "cr3", "crw", "nef", "nrw", "raf", "dng", "orf", "rw2", "pef", "srw", "3fr", "fff", "iiq", "x3f", "rwl"]),
    ("JPEG", &["jpg", "jpeg"]), ("HEIC", &["heic", "heif", "hif"]), ("PNG", &["png"]), ("TIFF", &["tif", "tiff"]), ("Photoshop", &["psd", "psb"]),
    ("Video", &["mp4", "mov", "m4v", "avi", "mts", "m2ts", "mxf", "mkv", "braw", "r3d"]), ("Audio", &["wav", "mp3", "m4a", "aif", "aiff"]),
    ("Document", &["pdf", "docx", "doc", "xlsx", "xls", "pptx", "ppt", "pages", "numbers", "key", "txt", "rtf", "csv", "md"])];
pub const C1_FOLDERS: &str = "Capture One folders";
pub fn ending(name: &str) -> String { let b = name.rsplit('/').next().unwrap_or(name); b.rsplit_once('.').filter(|(a, _)| !a.is_empty()).map(|(_, e)| e.to_lowercase()).unwrap_or_default() }
pub fn kind_of(name: &str) -> &'static str { let e = ending(name); KINDS.iter().find(|(_, l)| l.contains(&e.as_str())).map(|(k, _)| *k).unwrap_or("Other") }
/// What the pages show for the groups: name and endings.
pub fn kinds_json() -> Value {
    let mut v: Vec<Value> = KINDS.iter().map(|(k, e)| json!({"name": k, "hint": e.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(", ")})).collect();
    v.push(json!({"name": C1_FOLDERS, "hint": "CaptureOne, Capture One", "folder": true}));
    json!(v)
}

// ---------- templates ----------
/// Starter template: sorts a Capture One export by year and session.
pub fn customer_photos(mount_id: &str) -> Value {
    json!({"v": 2, "id": "customer-photos", "name": "Customer Photos", "mountId": mount_id, "levels": [[{"part": "year"}], [{"part": "session"}]], "sort": null,
           "include": [], "exclude": ["@Capture One folders", "*.tmp", "*.crswap", "@TIFF", "@Photoshop"],
           "skipJunk": true, "conflictMode": "skip", "transferMode": "copy", "shortcut": "beside"})
}
/// The name part every Mac starts with: the Capture One session, from its date to the end (+20XX… or 20XX…).
pub fn session_part() -> Value {
    json!({"id": "session", "name": "Session name", "from": "file", "ext": ".cosessiondb", "missing": "stop", "bits": [{"rules": [{"k": "dateEndPlus"}]}], "join": " ", "tidy": {}})
}
/// Only for old templates with their own pattern: there a missing session meant the folder name.
fn session_or_folder() -> Value { let mut p = session_part(); p["id"] = json!("session-folder"); p["name"] = json!("Session or folder name"); p["missing"] = json!("folder"); p }
pub fn needs_session_or_folder(raw: &[Value]) -> Option<Value> {
    raw.iter().any(|t| normalize(t)["levels"].to_string().contains("\"session-folder\"")).then(session_or_folder)
}
fn pattern_levels(t: &Value) -> Value {
    let s = |k: &str| t[k].as_str().unwrap_or("").trim().to_string();
    let (mode, pat) = (s("nameMode"), s("pathPattern"));
    let pat = match mode.as_str() {
        "cosessiondb" => if pat.is_empty() { "{year}/{session}".into() } else { pat },
        "year_folder" => "{year}/{folder}".into(), "custom" if !pat.is_empty() => pat, _ => "{folder}".into() };
    let session = if mode == "cosessiondb" { "session" } else { "session-folder" };
    json!(format!("{}/{pat}", s("basePath")).split('/').map(|l| l.trim()).filter(|l| !l.is_empty() && *l != "." && *l != "..").map(|l| {
        let (mut items, mut rest) = (vec![], l);
        while let Some((at, tok, part)) = [("{year}", "year"), ("{session}", session), ("{folder}", "folder"), ("{parent}", "above")].iter().filter_map(|(t, p)| rest.find(t).map(|i| (i, *t, *p))).min() {
            if at > 0 { items.push(json!({"text": &rest[..at]})); }
            items.push(json!({"part": part})); rest = &rest[at + tok.len()..];
        }
        if !rest.is_empty() { items.push(json!({"text": rest})); }
        json!(items)
    }).collect::<Vec<_>>())
}
/// Fill defaults, and turn a template of the first version (one pattern) into folders.
pub fn normalize(t: &Value) -> Value {
    let mut o = json!({"v": 2, "id": "", "name": "New template", "mountId": "", "levels": [], "sort": null,
        "include": [], "exclude": [], "skipJunk": true, "conflictMode": "skip", "transferMode": "copy", "shortcut": "none"});
    if let Some(m) = t.as_object() { for (k, v) in m { o[k] = v.clone(); } }
    if t["levels"].is_null() {
        o["levels"] = pattern_levels(t);
        // an alias hangs Finder when the mount is off, so those templates make a shortcut too
        o["shortcut"] = json!(if t["createShortcut"] == true || t["createAlias"] == true { "beside" } else { "none" });
        // the same endings under one name; anything that is not exactly a group stays as it was typed
        let mut ex = list(&t["exclude"]);
        for (group, all) in [("@Photoshop", ["*.psd", "*.psb"]), ("@Capture One folders", ["CaptureOne", "Capture One"])] {
            if all.iter().all(|x| ex.iter().any(|e| e == x)) { ex.retain(|e| !all.contains(&e.as_str())); ex.insert(0, group.into()); }
        }
        o["exclude"] = json!(ex);
    }
    if t["conflictMode"].is_null() { if let Some(b) = t["ignoreExisting"].as_bool() { o["conflictMode"] = json!(if b { "skip" } else { "overwrite" }); } }
    o["v"] = json!(2);
    if let Some(m) = o.as_object_mut() { for k in ["ignoreExisting", "createAlias", "createShortcut", "nameMode", "pathPattern", "basePath"] { m.remove(k); } }
    for (k, ok, d) in [("conflictMode", &["skip", "newer", "overwrite"][..], "skip"), ("transferMode", &["copy", "move"][..], "copy"), ("shortcut", &["none", "inside", "beside", "desktop"][..], "none")] {
        if !ok.contains(&o[k].as_str().unwrap_or("")) { o[k] = json!(d); }
    }
    if !o["sort"]["rules"].as_array().map(|a| !a.is_empty()).unwrap_or(false) { o["sort"] = Value::Null; }
    o
}
/// Before saving: drop folders without a name and rules without a file type.
pub fn clean(t: &mut Value) -> Result<(), String> {
    fn levels(v: &mut Value) {
        let Some(a) = v.as_array_mut() else { *v = json!([]); return };
        for l in a.iter_mut() { if let Some(l) = l.as_array_mut() { l.retain(|x| x["part"].is_string() || x["text"].as_str().map(|s| !s.is_empty()).unwrap_or(false)); } }
        a.retain(|l| l.as_array().map(|l| l.iter().any(|x| x["part"].is_string() || !x["text"].as_str().unwrap_or("").trim().is_empty())).unwrap_or(false));
    }
    levels(&mut t["levels"]);
    if let Some(r) = t["sort"]["rules"].as_array_mut() { r.retain(|r| r["match"].as_array().map(|m| !m.is_empty()).unwrap_or(false)); for r in r { levels(&mut r["levels"]); } levels(&mut t["sort"]["rest"]); }
    *t = normalize(t);
    Ok(())
}
/// Does a file name pass the template's lists? Only for the invented example; real uploads leave this to rclone.
pub fn passes(t: &Value, name: &str) -> bool {
    let hit = |k: &str| list(&t[k]).iter().flat_map(|p| norm_pattern(p)).any(|p| glob(&p.to_lowercase().chars().collect::<Vec<_>>(), &name.to_lowercase().chars().collect::<Vec<_>>()));
    !hit("exclude") && (list(&t["include"]).is_empty() || hit("include"))
}
pub fn conflict_label(mode: &str) -> &'static str {
    match mode { "newer" => "Update if newer", "overwrite" => "Replace changed files", _ => "Skip existing files" }
}

// ---------- where files go ----------
/// What is known about the thing being uploaded. `beside`/`inside` are the file names next to and in the folder.
pub struct Ctx { pub folder: String, pub above: String, pub beside: Vec<String>, pub inside: Vec<String>, pub today: (i32, u32, u32) }
impl Ctx {
    pub fn of(p: &Path) -> Ctx {
        let nm = |q: Option<&Path>| q.and_then(|q| q.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let ls = |d: &Path| { let mut v: Vec<String> = std::fs::read_dir(d).map(|r| r.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| !n.starts_with('.')).collect()).unwrap_or_default(); v.sort(); v };
        Ctx { folder: nm(Some(p)), above: nm(p.parent()), beside: p.parent().map(ls).unwrap_or_default(), inside: ls(p), today: today() }
    }
    /// Name (without its ending) of the first file with this ending: next to the folder first, then inside it.
    pub fn file_named(&self, ext: &str) -> Option<String> {
        let want = names::nfc(&format!(".{}", ext.trim().trim_start_matches('.'))).to_lowercase();
        if want == "." { return None; }
        self.beside.iter().chain(&self.inside).find_map(|n| { let n = names::nfc(n); let c: Vec<char> = n.chars().collect(); let w = want.chars().count();
            (c.len() > w && c[c.len() - w..].iter().collect::<String>().to_lowercase() == want).then(|| c[..c.len() - w].iter().collect()) })
    }
}
/// Today in this Mac's time zone.
pub fn today() -> (i32, u32, u32) {
    unsafe { let t = libc::time(std::ptr::null_mut()); let mut tm: libc::tm = std::mem::zeroed(); libc::localtime_r(&t, &mut tm); (tm.tm_year + 1900, tm.tm_mon as u32 + 1, tm.tm_mday as u32) }
}
/// Facts about one file: shot, made (dates as 2026-03-14), camera, lens, photographer, rating, title, author.
pub type Info = HashMap<String, String>;
pub const FACTS: [&str; 10] = ["shot", "made", "camera", "lens", "photographer", "rating", "title", "author", "kind", "ext"];
/// "shotym" -> ("shot", "ym"); "camera" -> ("camera", ""). None when it is not about the files.
fn fact(part: &str) -> Option<(&'static str, &str)> {
    FACTS.iter().find_map(|f| { let r = part.strip_prefix(f)?; let date = *f == "shot" || *f == "made";
        (if date { ["date", "ym", "year", "month", "day", "flat"].contains(&r) } else { r.is_empty() }).then_some((*f, r)) })
}
fn items(levels: &Value) -> impl Iterator<Item = &Value> { levels.as_array().into_iter().flatten().flat_map(|l| l.as_array().into_iter().flatten()) }
fn all_items(t: &Value) -> Vec<&Value> {
    let mut v: Vec<&Value> = items(&t["levels"]).collect();
    for r in t["sort"]["rules"].as_array().into_iter().flatten() { v.extend(items(&r["levels"])); }
    v.extend(items(&t["sort"]["rest"])); v
}
pub fn uses_part(t: &Value, id: &str) -> bool { all_items(t).iter().any(|x| x["part"] == id) }
fn splits(x: &Value) -> bool { x["first"] != true && x["part"].as_str().and_then(fact).is_some() }
/// Can files of one upload land in different folders?
pub fn is_sorted(t: &Value) -> bool { !t["sort"].is_null() || items(&t["levels"]).any(splits) }
/// Does a folder name depend on the files at all?
pub fn about_files(t: &Value) -> bool { !t["sort"].is_null() || all_items(t).iter().any(|x| x["part"].as_str().and_then(fact).is_some()) }
/// Must the files be opened (capture date, camera …)? Type and ending come from the name.
pub fn needs_reading(t: &Value) -> bool {
    let f = |k: &str| !["kind", "ext"].contains(&k);
    all_items(t).iter().any(|x| x["part"].as_str().and_then(fact).map(|(k, _)| f(k)).unwrap_or(false))
        || t["sort"]["rules"].as_array().into_iter().flatten().flat_map(|r| r["match"].as_array().into_iter().flatten()).any(|m| m["f"].as_str().map(f).unwrap_or(false))
}
pub fn fact_text(k: &str, file: &str, i: &Info) -> String {
    match k { "kind" => kind_of(file).into(), "ext" => ending(file).to_uppercase(),
        "rating" => i.get("rating").and_then(|r| r.parse::<u32>().ok()).filter(|r| *r > 0).map(|r| format!("{r} star{}", if r > 1 { "s" } else { "" })).unwrap_or_default(),
        _ => i.get(k).cloned().unwrap_or_default() }
}
fn fact_value(x: &Value, file: &str, i: &Info) -> String {
    let Some((k, fmt)) = x["part"].as_str().and_then(fact) else { return String::new() };
    let mut v = fact_text(k, file, i);
    if v.is_empty() && k == "shot" && x["none"] == "made" { v = fact_text("made", file, i); }
    if fmt.is_empty() { return if v.is_empty() { format!("No {}", if k == "ext" { "file ending" } else { k }) } else { v }; }
    if v.len() < 10 || !v.is_ascii() { return "No date".into(); }
    match fmt { "ym" => v[..7].into(), "year" => v[..4].into(), "month" => v[5..7].into(), "day" => v[8..10].into(), "flat" => v[..10].replace('-', ""), _ => v[..10].into() }
}
/// A folder name that is safe on the drive: no separators, no control characters, no spaces at the ends.
fn safe(s: &str) -> String {
    let v: String = s.chars().map(|c| if c == '/' || c == ':' { '-' } else if c.is_control() { ' ' } else { c }).collect();
    let v = v.trim().to_string(); if v == "." || v == ".." { String::new() } else { v }
}
fn raw_name(p: &Value, c: &Ctx) -> Option<String> {
    match p["from"].as_str() { Some("file") => c.file_named(p["ext"].as_str().unwrap_or("")), Some("above") => Some(names::nfc(&c.above)), _ => Some(names::nfc(&c.folder)) }
}
fn own_part(id: &str, parts: &[Value], c: &Ctx) -> Result<String, String> {
    let p = parts.iter().find(|p| p["id"] == id).ok_or("A name part this template uses no longer exists. Edit the template.")?;
    let Some(n) = raw_name(p, c) else {
        if p["missing"] == "folder" { return Ok(names::nfc(&c.folder)); }
        return Err(format!("No {} file found next to this folder or inside it", p["ext"].as_str().unwrap_or("")));
    };
    let k: Keep = serde_json::from_value(p.clone()).map_err(|_| "A name part could not be read. Open it and save it again.".to_string())?;
    Ok(names::keep(&k, &n).0.unwrap_or(n))
}
/// The date the names give: what the template's own parts keep, then their full names, the folder, the folder above, else today.
fn name_date(t: &Value, parts: &[Value], c: &Ctx) -> (i32, u32, u32) {
    let own: Vec<&Value> = parts.iter().filter(|p| uses_part(t, p["id"].as_str().unwrap_or("?"))).collect();
    let kept = own.iter().filter_map(|p| own_part(p["id"].as_str().unwrap_or(""), parts, c).ok());
    let raw = own.iter().filter_map(|p| raw_name(p, c));
    match kept.chain(raw).chain([c.folder.clone(), c.above.clone()]).find_map(|n| names::find_date(&n)) { Some(d) => (d.y, d.m.unwrap_or(c.today.1), d.d.unwrap_or(c.today.2)), None => c.today }
}
pub struct File { pub path: String, pub info: Info }
pub struct Plan<'a> { t: &'a Value, parts: &'a [Value], c: &'a Ctx, date: (i32, u32, u32), files: &'a [File] }
impl<'a> Plan<'a> {
    pub fn new(t: &'a Value, parts: &'a [Value], c: &'a Ctx, files: &'a [File]) -> Self { Plan { t, parts, c, date: name_date(t, parts, c), files } }
    /// The file a "from the first file" part looks at: the earliest one that has it.
    fn first(&self, part: &str) -> Option<&File> {
        let k = fact(part)?.0;
        self.files.iter().min_by_key(|f| (fact_text(k, &f.path, &f.info).is_empty(), f.info.get("shot").cloned().unwrap_or("9".into()), f.path.clone()))
    }
    pub fn level(&self, l: &Value, f: Option<&File>) -> Result<String, String> {
        let mut s = String::new(); let none = File { path: String::new(), info: Info::new() };
        for x in l.as_array().into_iter().flatten() {
            let Some(p) = x["part"].as_str() else { s += x["text"].as_str().unwrap_or(""); continue };
            s += &match p {
                "folder" => names::nfc(&self.c.folder), "above" => names::nfc(&self.c.above),
                "year" => format!("{:04}", self.date.0), "month" => format!("{:02}", self.date.1), "day" => format!("{:02}", self.date.2),
                _ if fact(p).is_some() => { let g = if x["first"] == true { self.first(p) } else { f }.unwrap_or(&none); fact_value(x, &g.path, &g.info) }
                _ => own_part(p, self.parts, self.c)?,
            };
        }
        Ok(safe(&s))
    }
    fn path(&self, levels: &[&Value], f: Option<&File>) -> Result<String, String> {
        let v: Vec<String> = levels.iter().map(|l| self.level(l, f)).collect::<Result<_, _>>()?;
        if !levels.is_empty() && v.iter().all(|s| s.is_empty()) { return Err("The destination folder name came out empty".into()); }
        Ok(v.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/"))
    }
    fn arr(v: &'a Value) -> Vec<&'a Value> { v.as_array().map(|a| a.iter().collect()).unwrap_or_default() }
    /// Where one file goes.
    pub fn dest(&self, f: &File) -> Result<String, String> {
        let mut l = Self::arr(&self.t["levels"]);
        if !self.t["sort"].is_null() {
            let hit = Self::arr(&self.t["sort"]["rules"]).into_iter().find(|r| Self::arr(&r["match"]).iter().any(|m| fits(m, f)));
            l.extend(Self::arr(hit.map(|r| &r["levels"]).unwrap_or(&self.t["sort"]["rest"])));
        }
        self.path(&l, Some(f))
    }
    /// The folder every file shares: where a shortcut points.
    pub fn shared(&self) -> Result<String, String> {
        let l: Vec<&Value> = Self::arr(&self.t["levels"]).into_iter().take_while(|l| !l.as_array().into_iter().flatten().any(splits)).collect();
        self.path(&l, None)
    }
    /// destination -> files. Refuses when two files would get the same place: with Move one of them would be lost.
    pub fn groups(&self) -> Result<BTreeMap<String, Vec<String>>, String> {
        let mut g: BTreeMap<String, Vec<String>> = BTreeMap::new(); let mut seen: HashMap<String, &str> = HashMap::new();
        for f in self.files {
            let d = self.dest(f)?;
            if let Some(o) = seen.insert(names::nfc(format!("{d}/{}", f.path).trim_start_matches('/')).to_lowercase(), &f.path) {
                return Err(format!("“{o}” and “{}” would both land in “{d}” under the same name. Nothing was uploaded. Change the sorting or one of the names.", f.path));
            }
            g.entry(d).or_default().push(f.path.clone());
        }
        Ok(g)
    }
}
fn fits(m: &Value, f: &File) -> bool {
    if let Some(k) = m["f"].as_str() { return FACTS.contains(&k) && m["v"].as_str().map(|v| !v.is_empty() && fact_text(k, &f.path, &f.info) == v).unwrap_or(false); }
    let m = m.as_str().unwrap_or("").trim(); if m.is_empty() { return false; }
    if KINDS.iter().any(|(k, _)| *k == m) || m == "Other" { return kind_of(&f.path) == m; }
    glob(&names::nfc(m).to_lowercase().chars().collect::<Vec<_>>(), &names::nfc(f.path.rsplit('/').next().unwrap_or("")).to_lowercase().chars().collect::<Vec<_>>())
}
/// `*` and `?` in a file name.
fn glob(p: &[char], s: &[char]) -> bool {
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < s.len() {
        if i < p.len() && p[i] == '*' { star = Some((i, j)); i += 1; }
        else if i < p.len() && (p[i] == '?' || p[i] == s[j]) { i += 1; j += 1; }
        else if let Some((a, b)) = star { i = a + 1; j = b + 1; star = Some((a, b + 1)); } else { return false; }
    }
    p[i..].iter().all(|c| *c == '*')
}
/// The path for a list: real names where they are known now, the part's name where they depend on the files.
pub fn describe(t: &Value, parts: &[Value], c: &Ctx) -> Result<Vec<String>, String> {
    let p = Plan::new(t, parts, c, &[]); let mut v = vec![];
    for x in all_items(t) { if let Some(id) = x["part"].as_str() { if fact(id).is_none() && !["folder", "above", "year", "month", "day"].contains(&id) { own_part(id, parts, c)?; } } }
    for l in t["levels"].as_array().into_iter().flatten() {
        let mut s = String::new();
        for x in l.as_array().into_iter().flatten() {
            s += &match x["part"].as_str().and_then(fact) {
                Some((k, _)) => { let n = match k { "shot" => "capture date", "made" => "date made", "kind" => "file type", "ext" => "file ending", k => k }; if splits(x) { format!("(each {n})") } else { format!("({n})") } }
                None if x["text"].is_string() => x["text"].as_str().unwrap_or("").to_string(),
                None => p.level(&json!([x]), None)?,
            };
        }
        v.push(s);
    }
    if !t["sort"].is_null() { v.push("(sorted by rules)".into()); }
    Ok(v)
}

// ---------- filters & rclone arguments ----------
fn list(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str()).flat_map(|s| s.split(['\n', ','])).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()).unwrap_or_default()
}
/// J-MOUNT's own shortcuts point back at the mount; they never belong in an upload.
const OWN_SHORTCUTS: [&str; 2] = ["- GDrive - *.inetloc", "- J-MOUNT - *.inetloc"];
/// "@RAW" and the like as patterns.
fn group(p: &str) -> Option<Vec<String>> {
    let g = p.strip_prefix('@')?;
    if g == C1_FOLDERS { return Some(vec!["CaptureOne".into(), "Capture One".into()]); }
    KINDS.iter().find(|(k, _)| *k == g).map(|(_, e)| e.iter().map(|e| format!("*.{e}")).collect())
}
/// A bare name like `CaptureOne` means that file or folder anywhere (rsync --exclude behaviour); globs stay as typed.
pub fn norm_pattern(p: &str) -> Vec<String> {
    let p = p.trim();
    if p.is_empty() { return vec![]; }
    if let Some(g) = group(p) { return g.iter().flat_map(|x| norm_pattern(x)).collect(); }
    if p.contains(['*', '?', '[', '{', '/']) { return vec![p.to_string()]; }
    vec![p.to_string(), format!("{p}/**")]
}
/// rclone --filter rules, first match wins: junk, then excludes, then includes (and "- **" when includes are set).
pub fn filter_rules(t: &Value) -> Vec<String> {
    let mut r: Vec<String> = OWN_SHORTCUTS.iter().map(|s| s.to_string()).collect();
    if t["skipJunk"].as_bool().unwrap_or(true) { r.extend(junk_rules()); }
    for p in list(&t["exclude"]) { for q in norm_pattern(&p) { r.push(format!("- {q}")); } }
    let inc = list(&t["include"]);
    for p in &inc { for q in norm_pattern(p) { r.push(format!("+ {q}")); } }
    if !inc.is_empty() { r.push("- **".into()); }
    r
}
pub fn filter_args(t: &Value) -> Vec<String> { ["--ignore-case".to_string()].into_iter().chain(filter_rules(t).into_iter().flat_map(|r| ["--filter".to_string(), r])).collect() }
pub fn conflict_args(mode: &str) -> Vec<String> {
    match mode { "newer" => vec!["--update".into()], "overwrite" => vec![], _ => vec!["--ignore-existing".into()] }
}
/// Refuse settings that could lose local files. `move --update` deletes an OLDER local file without uploading it (tested).
pub fn check_safe(t: &Value) -> Result<(), String> {
    if t["transferMode"] == "move" && t["conflictMode"] == "newer" {
        return Err("Move can't be combined with \"Update if newer\": older local files would be deleted without being uploaded. Pick \"Skip existing files\" or \"Replace changed files\".".into());
    }
    Ok(())
}
/// Full argument list. Always copy or move (never sync), so Drive folders are merged, never wiped.
/// Never --delete-empty-src-dirs: excluded files and the session folder stay on this Mac.
pub fn rclone_args(t: &Value, src: &str, dest: &str, dry: bool) -> Vec<String> {
    let verb = if t["transferMode"] == "move" { "move" } else { "copy" };
    let mut a: Vec<String> = vec![verb.into(), src.into(), dest.into()];
    a.extend(filter_args(t));
    a.extend(tail_args(t, dry));
    a
}
/// Same, for a hand-picked selection: only the files named in `list_file` (paths relative to `src`, one per line).
/// The template's filters were already applied when that list was made.
pub fn rclone_args_files(t: &Value, src: &str, dest: &str, list_file: &str, dry: bool) -> Vec<String> {
    let verb = if t["transferMode"] == "move" { "move" } else { "copy" };
    let mut a: Vec<String> = vec![verb.into(), src.into(), dest.into(), "--files-from-raw".into(), list_file.into()];
    a.extend(tail_args(t, dry));
    a
}
fn tail_args(t: &Value, dry: bool) -> Vec<String> {
    let mut a = conflict_args(t["conflictMode"].as_str().unwrap_or("skip"));
    a.extend(["--local-unicode-normalization", "--use-json-log", "-v", "--stats", "1s", "--stats-log-level", "NOTICE"].map(String::from));
    if dry { a.push("--dry-run".into()); }
    a
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn selection_args_use_a_file_list_and_no_filters() {
        let mut t = customer_photos("m2"); t["transferMode"] = json!("move");
        let a = rclone_args_files(&t, "/src", "r:dst", "/tmp/l.txt", true);
        assert_eq!(&a[..5], ["move", "/src", "r:dst", "--files-from-raw", "/tmp/l.txt"]);
        assert!(!a.iter().any(|x| x == "--filter") && a.contains(&"--ignore-existing".to_string()) && a.contains(&"--dry-run".to_string()));
    }
    fn parts() -> Vec<Value> { vec![session_part(), session_or_folder(), json!({"id": "client", "name": "Client", "from": "above", "bits": [{"rules": [{"k": "before", "c": "+"}]}]})] }
    fn ctx(folder: &str, above: &str, beside: &[&str]) -> Ctx { Ctx { folder: folder.into(), above: above.into(), beside: beside.iter().map(|s| s.to_string()).collect(), inside: vec![], today: (2030, 1, 2) } }
    fn f(p: &str, shot: &str) -> File { let mut i = Info::new(); if !shot.is_empty() { i.insert("shot".into(), shot.into()); i.insert("camera".into(), "A7".into()); } i.insert("made".into(), "2026-05-05".into()); File { path: p.into(), info: i } }
    fn sub(t: &Value, c: &Ctx) -> Result<String, String> { Plan::new(t, &parts(), c, &[]).shared() }
    #[test] fn old_templates_keep_their_destination() {
        let old = |m: &str, pat: &str, base: &str| normalize(&json!({"nameMode": m, "pathPattern": pat, "basePath": base}));
        let kyoto = ctx("Output", "Tanaka+2026-03-14 Kyoto", &["Tanaka+2026-03-14 Kyoto.cosessiondb"]);
        let t = old("cosessiondb", "{year}/{session}", "");
        assert_eq!(sub(&t, &kyoto).unwrap(), "2026/+2026-03-14 Kyoto");
        assert!(sub(&t, &ctx("Output", "p", &[])).unwrap_err().contains(".cosessiondb"));
        assert_eq!(sub(&t, &ctx("O", "p", &["2019 old+2026 new.cosessiondb"])).unwrap(), "2026/+2026 new");
        assert_eq!(sub(&t, &ctx("O", "p", &["Wedding Smith.cosessiondb"])).unwrap(), "2030/Wedding Smith");
        assert_eq!(sub(&t, &ctx("O", "p", &["京都撮影+2026-04-01 田中様.cosessiondb"])).unwrap(), "2026/+2026-04-01 田中様");
        assert_eq!(sub(&old("year_folder", "", "/Clients/"), &ctx("2024 Smith", "p", &[])).unwrap(), "Clients/2024/2024 Smith");
        assert_eq!(sub(&old("folder", "", "Clients"), &ctx("Smith", "p", &[])).unwrap(), "Clients/Smith");
        assert_eq!(sub(&old("custom", "{parent}/{year}/x {folder}", "Clients"), &ctx("Smith", "Weddings", &[])).unwrap(), "Clients/Weddings/2030/x Smith");
        let s = json!({"nameMode": "custom", "pathPattern": "{session}"});
        assert_eq!(sub(&normalize(&s), &ctx("Smith", "p", &[])).unwrap(), "Smith");
        assert!(needs_session_or_folder(&[s]).is_some() && needs_session_or_folder(&[json!({"nameMode": "cosessiondb"})]).is_none());
        assert_eq!(normalize(&t), t, "moving over happens once");
    }
    #[test] fn old_options_move_over() {
        assert_eq!(normalize(&json!({"createAlias": true}))["shortcut"], "beside"); assert_eq!(normalize(&json!({"createShortcut": true}))["shortcut"], "beside");
        assert_eq!(normalize(&json!({}))["shortcut"], "none"); assert!(normalize(&json!({"createAlias": true})).get("createAlias").is_none());
        let t = normalize(&json!({"exclude": ["CaptureOne", "Capture One", "*.tmp", "*.tif", "*.psd", "*.psb"]}));
        assert_eq!(t["exclude"], json!(["@Capture One folders", "@Photoshop", "*.tmp", "*.tif"]));
    }
    #[test] fn sorting_by_type_and_date() {
        let t = normalize(&json!({"levels": [[{"part": "shotdate", "first": true}, {"text": " "}, {"part": "folder"}], [{"part": "kind"}], [{"part": "shotym"}]]}));
        let files = [f("b.ARW", "2026-03-15"), f("sub/a.jpg", "2026-03-14"), f("n.pdf", "")];
        let (p, c) = (parts(), ctx("Selects", "x", &[])); let pl = Plan::new(&t, &p, &c, &files);
        let g = pl.groups().unwrap();
        assert_eq!(g.keys().cloned().collect::<Vec<_>>(), ["2026-03-14 Selects/Document/No date", "2026-03-14 Selects/JPEG/2026-03", "2026-03-14 Selects/RAW/2026-03"]);
        assert_eq!(pl.shared().unwrap(), "2026-03-14 Selects"); assert!(is_sorted(&t) && needs_reading(&t) && about_files(&t));
        assert_eq!(describe(&t, &p, &c).unwrap(), ["(capture date) Selects", "(each file type)", "(each capture date)"]);
        let t = normalize(&json!({"levels": [[{"part": "shotdate", "none": "made"}]]})); let pl = Plan::new(&t, &p, &c, &files);
        assert!(pl.groups().unwrap().contains_key("2026-05-05")); assert!(!is_sorted(&customer_photos("m")) && !about_files(&customer_photos("m")));
        let k = normalize(&json!({"levels": [[{"part": "kind"}]]})); assert!(is_sorted(&k) && !needs_reading(&k));
    }
    #[test] fn own_rules_first_fit_decides() {
        let t = normalize(&json!({"levels": [], "sort": {"rules": [{"match": ["JPEG", "*_web.*"], "levels": [[{"text": "Clients"}], [{"part": "client"}]]}, {"match": ["RAW", {"f": "camera", "v": "A7"}], "levels": [[{"text": "Archive"}], [{"part": "year"}]]}], "rest": []}}));
        let (p, c) = (parts(), ctx("Selects", "Tanaka+2026-03-14 Kyoto", &[])); let files = [f("a.JPG", "2026-03-14"), f("x_WEB.arw", ""), f("a.arw", ""), f("c.mp4", "2026-03-14"), f("n.txt", "")];
        let g = Plan::new(&t, &p, &c, &files).groups().unwrap();
        assert_eq!(g["Clients/Tanaka"], ["a.JPG", "x_WEB.arw"]); assert_eq!(g["Archive/2026"], ["a.arw", "c.mp4"]); assert_eq!(g[""], ["n.txt"]);
        assert_eq!(g.values().map(|v| v.len()).sum::<usize>(), files.len(), "every file exactly once"); assert!(is_sorted(&t));
    }
    #[test] fn two_files_for_one_place_are_refused() {
        let t = normalize(&json!({"levels": [], "sort": {"rules": [{"match": ["*x*"], "levels": [[{"text": "RAW"}]]}], "rest": []}})); let (p, c) = (parts(), ctx("s", "a", &[]));
        assert!(Plan::new(&t, &p, &c, &[f("x.arw", ""), f("RAW/x.arw", "")]).groups().is_ok(), "the rule looks at the file name, so both move together");
        let t = normalize(&json!({"levels": [[{"part": "shotdate"}]]})); assert!(Plan::new(&t, &p, &c, &[f("a.jpg", "2026-01-01"), f("a.JPG", "2026-01-01")]).groups().is_err());
        let t = normalize(&json!({"levels": [], "sort": {"rules": [{"match": [{"f": "camera", "v": "A7"}], "levels": [[{"text": "RAW"}]]}], "rest": []}}));
        assert!(Plan::new(&t, &p, &c, &[f("x.arw", "2026-01-01"), f("RAW/x.arw", "")]).groups().unwrap_err().contains("same name"));
    }
    #[test] fn folder_names_stay_safe() {
        let p = parts(); let t = |x: &str| normalize(&json!({"levels": [[{"text": x}]]})); let c = ctx("a/b:c", "x", &[]);
        assert_eq!(sub(&normalize(&json!({"levels": [[{"part": "folder"}]]})), &c).unwrap(), "a-b-c");
        for bad in ["..", ".", "  ", "\n"] { assert!(sub(&t(bad), &c).is_err(), "{bad:?}"); }
        assert_eq!(sub(&t("a/../b"), &c).unwrap(), "a-..-b"); assert_eq!(sub(&normalize(&json!({"levels": []})), &c).unwrap(), "");
        assert!(Plan::new(&normalize(&json!({"levels": [[{"part": "gone"}]]})), &p, &c, &[]).shared().unwrap_err().contains("no longer exists"));
    }
    #[test] fn globs() {
        let g = |p: &str, s: &str| glob(&p.chars().collect::<Vec<_>>(), &s.chars().collect::<Vec<_>>());
        assert!(g("*_web.jpg", "a_web.jpg") && g("*", "") && g("a?c*", "abcd") && g("*a*b", "xaxb") && !g("*_web.jpg", "a_web.png") && !g("a", "ab") && !g("", "a"));
    }
    #[test] fn filters_exact_script_parity() {
        let r = filter_rules(&customer_photos("m2"));
        for want in ["- .DS_Store", "- ._*", "- .Spotlight-V100/**", "- Icon?", "- CaptureOne", "- CaptureOne/**",
                     "- Capture One", "- Capture One/**", "- *.tmp", "- *.crswap", "- *.tif", "- *.psd", "- *.psb", "- GDrive - *.inetloc", "- J-MOUNT - *.inetloc"] {
            assert!(r.contains(&want.to_string()), "missing {want}");
        }
        assert!(!r.iter().any(|x| x.starts_with('+') || x == "- **"), "no include rules means everything else is uploaded");
    }
    #[test] fn filters_include_and_order() {
        let t = normalize(&json!({"include": ["*.jpg, *.jpeg"], "exclude": ["Raw"], "skipJunk": false}));
        assert_eq!(filter_rules(&t), vec![OWN_SHORTCUTS[0], OWN_SHORTCUTS[1], "- Raw", "- Raw/**", "+ *.jpg", "+ *.jpeg", "- **"]);
        let t2 = normalize(&json!({"include": ["*.jpg"]}));
        let r = filter_rules(&t2);
        assert!(r.iter().position(|x| x == "- ._*").unwrap() < r.iter().position(|x| x == "+ *.jpg").unwrap(), "junk beats includes");
        assert_eq!(r.last().unwrap(), "- **");
    }
    #[test] fn conflict_modes() {
        assert_eq!(conflict_args("skip"), vec!["--ignore-existing"]);
        assert_eq!(conflict_args("newer"), vec!["--update"]);
        assert!(conflict_args("overwrite").is_empty());
        assert_eq!(normalize(&json!({"ignoreExisting": false}))["conflictMode"], "overwrite");
        assert_eq!(normalize(&json!({"conflictMode": "bogus"}))["conflictMode"], "skip");
    }
    #[test] fn transfer_modes() {
        let mut t = customer_photos("m2");
        let a = rclone_args(&t, "/src", "r:2026/x", false);
        assert_eq!(a[0], "copy"); assert!(a.contains(&"--ignore-existing".into())); assert!(!a.contains(&"--dry-run".into()));
        assert!(a.contains(&"--local-unicode-normalization".into()));
        t["transferMode"] = json!("move");
        let a = rclone_args(&t, "/src", "r:2026/x", true);
        assert_eq!(a[0], "move"); assert!(a.contains(&"--dry-run".into()));
        for a in [rclone_args(&t, "/s", "r:d", false), rclone_args(&customer_photos("m2"), "/s", "r:d", false)] {
            assert!(!a.iter().any(|x| x == "sync" || x == "--delete-empty-src-dirs" || x.starts_with("--delete")));
        }
        assert!(check_safe(&t).is_ok());
        t["conflictMode"] = json!("newer"); assert!(check_safe(&t).is_err());
        t["transferMode"] = json!("copy"); assert!(check_safe(&t).is_ok());
        assert_eq!(normalize(&json!({"transferMode": "x"}))["transferMode"], "copy");
    }
    /// End-to-end with the real rclone, local /tmp to local /tmp only (no network, no Drive).
    /// Run: JM_RCLONE=<path to rclone> cargo test e2e -- --ignored --nocapture
    #[test] #[ignore] fn e2e_local_rclone() {
        use std::collections::BTreeSet;
        let rc = std::env::var("JM_RCLONE").expect("set JM_RCLONE");
        let root = std::env::temp_dir().join("jm-e2e"); let _ = std::fs::remove_dir_all(&root);
        let src = root.join("Tanaka+2026-03-14 Kyoto/Output");
        let w = |p: &str, b: &str| { let f = src.join(p); std::fs::create_dir_all(f.parent().unwrap()).unwrap(); std::fs::write(f, b).unwrap(); };
        for f in ["a.jpg", "c.psd", "d.tif", "e.psb", "._a.jpg", ".DS_Store", "CaptureOne/Cache/x.jpg", "Capture One/y.cop", "sub/e.jpg", "sub/.DS_Store",
                  "写真.jpg", "\u{30AB}\u{3099}イド.jpg", "UP.PSD", "GDrive - x.inetloc", "Icon\r", "t.crswap", "z.tmp", "sub/notes.txt", ".Spotlight-V100/s.db"] { w(f, "data") }
        std::fs::write(root.join("Tanaka+2026-03-14 Kyoto/Tanaka+2026-03-14 Kyoto.cosessiondb"), "x").unwrap();
        let mut t = customer_photos("m2");
        let to = Plan::new(&t, &parts(), &Ctx::of(&src), &[]).shared().unwrap();
        assert_eq!(to, "2026/+2026-03-14 Kyoto");
        let dest = root.join("drive").join(&to);
        let run = |t: &Value, dry: bool| -> BTreeSet<String> {
            let a = rclone_args(t, src.to_str().unwrap(), dest.to_str().unwrap(), dry);
            let o = std::process::Command::new(&rc).args(&a).env("RCLONE_CONFIG", "/dev/null").output().unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8_lossy(&o.stderr).lines().filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .filter(|v| v["msg"].as_str().map(|m| m.contains("dry-run") && m.contains("Skipped") && !m.contains("delete") && !m.contains("directory")).unwrap_or(false))
                .filter_map(|v| v["object"].as_str().map(|s| s.to_string())).collect()
        };
        let want: BTreeSet<String> = ["a.jpg", "sub/e.jpg", "sub/notes.txt", "写真.jpg", "ガイド.jpg"].iter().map(|s| s.to_string()).collect();
        let got = run(&t, true); println!("copy --dry-run would upload: {got:?}"); assert_eq!(got, want);
        assert!(!root.join("drive").exists(), "dry run wrote nothing");
        t["transferMode"] = json!("move");
        let got = run(&t, true); println!("move --dry-run would move: {got:?}"); assert_eq!(got, want);
        assert!(src.join("a.jpg").exists(), "move dry run deleted nothing");
        t["transferMode"] = json!("copy"); t["include"] = json!(["*.jpg"]);
        let got = run(&t, true); println!("include *.jpg: {got:?}");
        assert_eq!(got, ["a.jpg", "sub/e.jpg", "写真.jpg", "ガイド.jpg"].iter().map(|s| s.to_string()).collect());
        // real local copy, then conflict modes against a changed file on the "Drive" side
        t["include"] = json!([]); run(&t, false);
        assert!(dest.join("a.jpg").exists() && !dest.join("c.psd").exists() && !dest.join(".DS_Store").exists() && !dest.join("CaptureOne").exists());
        std::fs::write(dest.join("keep-me.jpg"), "drive only").unwrap();
        std::fs::write(src.join("a.jpg"), "changed locally").unwrap();
        t["conflictMode"] = json!("skip"); assert!(run(&t, true).is_empty(), "skip leaves existing files alone");
        t["conflictMode"] = json!("overwrite"); assert_eq!(run(&t, true), ["a.jpg".to_string()].into_iter().collect());
        t["conflictMode"] = json!("newer"); assert_eq!(run(&t, true), ["a.jpg".to_string()].into_iter().collect());
        t["conflictMode"] = json!("overwrite"); run(&t, false);
        assert_eq!(std::fs::read_to_string(dest.join("a.jpg")).unwrap(), "changed locally");
        assert!(dest.join("keep-me.jpg").exists(), "merge: other Drive files are never removed");
        // real move: uploaded files leave the Mac, skipped/excluded ones and folders stay
        w("new.jpg", "n"); t["transferMode"] = json!("move"); t["conflictMode"] = json!("skip"); run(&t, false);
        assert!(dest.join("new.jpg").exists() && !src.join("new.jpg").exists());
        assert!(src.join("c.psd").exists() && src.join("CaptureOne/Cache/x.jpg").exists() && src.join("sub").is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }
}
