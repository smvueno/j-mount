// Upload templates: storage, the commands behind the pages, dry run and real uploads (rclone copy/move, never sync).
// Safety rules for uploads: docs/upload-templates.md
use crate::names;
use crate::templates as tp;
use crate::{data_dir, find, home_dir, load_all, mounts_dir, notify_always, open_named, rclone, rconf, read_json, res, write_json};
use serde_json::{json, Value};
use std::{collections::HashMap, io::{BufRead, BufReader, Write}, path::{Path, PathBuf}, process::{Command, Stdio}, sync::Mutex, thread};
use std::sync::atomic::Ordering::SeqCst;
use tauri::{AppHandle, Emitter};

fn tpl_file() -> PathBuf { data_dir().join("config/templates.json") }
/// Templates with defaults filled in. Seeds "Customer Photos" the first time (file missing or blank).
pub fn load_templates() -> Vec<Value> {
    let raw = std::fs::read_to_string(tpl_file()).unwrap_or_default();
    if !raw.trim().is_empty() {
        return read_json(&tpl_file()).and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().map(tp::normalize).collect();
    }
    let mounts = load_all();
    let mid = mounts.iter().find(|m| m["name"] == "Photo Archive").or_else(|| mounts.iter().find(|m| m["id"] != "A"))
        .or(mounts.first()).and_then(|m| m["id"].as_str()).unwrap_or("A").to_string();
    let seed = vec![tp::customer_photos(&mid)];
    let _ = write_json(&tpl_file(), &json!(seed));
    seed
}
fn save_templates(all: &[Value]) -> Result<(), String> {
    // the first save in the new form keeps the old file next to it
    let old = read_json(&tpl_file()).and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let keep = data_dir().join("config/templates-old.json");
    if old.iter().any(|t| t["levels"].is_null()) && !keep.exists() { let _ = std::fs::copy(tpl_file(), keep); }
    let _ = write_json(&part_file(), &json!(load_parts())); // an old pattern may need its part stored before it is gone
    write_json(&tpl_file(), &json!(all))
}
fn part_file() -> PathBuf { data_dir().join("config/nameparts.json") }
/// The user's own name parts. A new Mac starts with the Capture One session.
pub fn load_parts() -> Vec<Value> {
    let mut v = read_json(&part_file()).and_then(|v| v.as_array().cloned()).unwrap_or_else(|| vec![tp::session_part()]);
    let raw = read_json(&tpl_file()).and_then(|v| v.as_array().cloned()).unwrap_or_default();
    if let Some(p) = tp::needs_session_or_folder(&raw) { if !v.iter().any(|x| x["id"] == p["id"]) { v.push(p); } }
    v
}
fn free_id(prefix: &str, all: &[Value]) -> String { (1..).map(|i| format!("{prefix}{i}")).find(|i| !all.iter().any(|x| x["id"] == i.as_str())).unwrap() }
fn remote_of(m: &Value) -> String {
    m["remote"].as_str().filter(|s| !s.is_empty()).map(|s| s.to_string()).unwrap_or_else(|| if m["id"] == "A" { "gdrive-test".into() } else { String::new() })
}
fn display(m: &Value, sub: &str) -> String {
    let mut parts = vec![m["name"].as_str().unwrap_or("?").to_string()];
    parts.extend(sub.split('/').filter(|s| !s.is_empty()).map(|s| s.to_string()));
    parts.join(" / ")
}

// ---------- template management ----------
#[tauri::command]
pub fn tpl_list() -> Value {
    let ts: Vec<Value> = load_templates().into_iter().map(|mut t| { t["conflictLabel"] = json!(tp::conflict_label(t["conflictMode"].as_str().unwrap_or(""))); t }).collect();
    let ms: Vec<Value> = load_all().iter().map(|m| json!({"id": m["id"], "name": m["name"], "provider": m["provider"], "caps": m["caps"], "service": m["service"]})).collect();
    let parts: Vec<Value> = load_parts().into_iter().map(|mut p| {
        let keeps: Vec<String> = p["bits"].as_array().into_iter().flatten().filter_map(|b| serde_json::from_value::<names::Bit>(b.clone()).ok()).filter_map(|b| b.rules.first().map(names::say)).collect();
        p["says"] = json!(if keeps.is_empty() { "The whole name".to_string() } else { keeps.join(" + ") });
        p["used"] = json!(ts.iter().filter(|t| tp::uses_part(t, p["id"].as_str().unwrap_or("?"))).map(|t| t["name"].clone()).collect::<Vec<_>>()); p }).collect();
    json!({"templates": ts, "mounts": ms, "parts": parts, "kinds": tp::kinds_json(), "sampleFiles": SAMPLE_FILES.iter().map(|f| f.0).collect::<Vec<_>>()})
}
#[tauri::command]
pub fn tpl_save(template: Value) -> Result<String, String> {
    let mut t = tp::normalize(&template);
    tp::clean(&mut t)?;
    for k in ["conflictLabel", "dest", "error"] { if let Some(o) = t.as_object_mut() { o.remove(k); } }
    if t["name"].as_str().unwrap_or("").trim().is_empty() { return Err("Give the template a name.".into()); }
    if find(t["mountId"].as_str().unwrap_or("")).is_none() { return Err("Choose a drive.".into()); }
    tp::check_safe(&t)?;
    let mut all = load_templates();
    if t["id"].as_str().unwrap_or("").is_empty() { t["id"] = json!(free_id("t", &all)); }
    let id = t["id"].as_str().unwrap_or("").to_string();
    match all.iter_mut().find(|x| x["id"] == id.as_str()) { Some(x) => *x = t, None => all.push(t) }
    save_templates(&all)?;
    Ok(id)
}
#[tauri::command]
pub fn tpl_delete(id: String) -> Result<(), String> {
    let all: Vec<Value> = load_templates().into_iter().filter(|x| x["id"] != id.as_str()).collect();
    save_templates(&all)
}
#[tauri::command]
pub fn part_save(part: Value) -> Result<String, String> {
    let mut p = json!({"id": part["id"].as_str().unwrap_or(""), "name": part["name"].as_str().unwrap_or("").trim(), "from": part["from"], "ext": part["ext"].as_str().unwrap_or("").trim(),
        "missing": if part["missing"] == "folder" { "folder" } else { "stop" }, "exs": part["exs"]});
    if p["name"] == "" { return Err("Give the name part a name.".into()); }
    if !["folder", "above", "file"].contains(&p["from"].as_str().unwrap_or("")) { return Err("Choose where to read it from.".into()); }
    if p["from"] == "file" && p["ext"].as_str().unwrap_or("").trim_matches(['.', '*', ' ']).is_empty() { return Err("Type how the file ends, for example .cosessiondb".into()); }
    let k: names::Keep = serde_json::from_value(part.clone()).map_err(|_| "This name part could not be read.".to_string())?;
    if k.bits.iter().any(|b| b.rules.is_empty()) { return Err("One of the marked bits has no clear rule yet. Try a little more or less.".into()); }
    let k = json!(k); for f in ["bits", "join", "tidy"] { p[f] = k[f].clone(); }
    let mut all = load_parts();
    if p["id"] == "" { p["id"] = json!(free_id("p", &all)); }
    let id = p["id"].as_str().unwrap_or("").to_string();
    match all.iter_mut().find(|x| x["id"] == id.as_str()) { Some(x) => *x = p, None => all.push(p) }
    write_json(&part_file(), &json!(all))?;
    Ok(id)
}
#[tauri::command]
pub fn part_delete(id: String) -> Result<(), String> {
    if let Some(t) = load_templates().iter().find(|t| tp::uses_part(t, &id)) { return Err(format!("“{}” still uses this name part. Take it out there first.", t["name"].as_str().unwrap_or("A template"))); }
    write_json(&part_file(), &json!(load_parts().into_iter().filter(|p| p["id"] != id.as_str()).collect::<Vec<_>>()))
}

// ---------- reading what is inside files ----------
type Seen = HashMap<PathBuf, (std::time::SystemTime, tp::Info)>;
static FACTS: Mutex<Option<Seen>> = Mutex::new(None);
/// One run of the reader (see fileinfo/main.swift). None: it did not answer for every file.
fn read_batch(files: &[PathBuf]) -> Option<Vec<tp::Info>> {
    use std::os::unix::ffi::OsStrExt;
    let mut c = Command::new(res("bin/jm-fileinfo")).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut input = c.stdin.take()?; let bytes: Vec<u8> = files.iter().flat_map(|f| f.as_os_str().as_bytes().iter().copied().chain([0])).collect();
    let w = thread::spawn(move || { let _ = input.write_all(&bytes); });
    let o = c.wait_with_output().ok()?; let _ = w.join();
    let mut v: Vec<Option<tp::Info>> = vec![None; files.len()];
    for l in parse_json_lines(&o.stdout) {
        let info = l.as_object()?.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).collect();
        if let Some(x) = l["i"].as_u64().and_then(|i| v.get_mut(i as usize)) { *x = Some(info); }
    }
    v.into_iter().collect()
}
/// Capture date, camera … of files (paths relative to `base`). A file the reader cannot digest comes back empty; no reader
/// at all is an error, because then every file would look as if it had no date.
fn read_facts(base: &str, rels: &[String]) -> Result<Vec<tp::Info>, String> {
    if !res("bin/jm-fileinfo").exists() { return Err("J-MOUNT's file reader is missing. Install J-MOUNT again.".into()); }
    let paths: Vec<PathBuf> = rels.iter().map(|r| Path::new(base).join(r)).collect();
    let stamp = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let todo: Vec<PathBuf> = { let mut g = FACTS.lock().unwrap(); let c = g.get_or_insert_with(HashMap::new); if c.len() > 50_000 { c.clear(); }
        paths.iter().filter(|p| stamp(p).map(|s| c.get(*p).map(|x| x.0 != s).unwrap_or(true)).unwrap_or(false)).cloned().collect() };
    for chunk in todo.chunks(200) {
        if CANCELLED.load(SeqCst) { return Err("Cancelled".into()); }
        let got = read_batch(chunk).unwrap_or_else(|| chunk.iter().map(|f| read_batch(std::slice::from_ref(f)).and_then(|mut v| v.pop()).unwrap_or_default()).collect());
        let mut g = FACTS.lock().unwrap(); let c = g.get_or_insert_with(HashMap::new);
        for (p, i) in chunk.iter().zip(got) { if let Some(s) = stamp(p) { c.insert(p.clone(), (s, i)); } }
    }
    let g = FACTS.lock().unwrap();
    Ok(paths.iter().map(|p| g.as_ref().and_then(|c| c.get(p)).map(|x| x.1.clone()).unwrap_or_default()).collect())
}

// ---------- for the editor: examples, trying a template, choosing from a file ----------
const SAMPLE_FILES: [(&str, &[(&str, &str)]); 8] = [
    ("DSC04210.ARW", &[("shot", "2026-03-14"), ("made", "2026-03-14"), ("camera", "ILCE-7M4"), ("lens", "FE 35mm F1.4 GM"), ("photographer", "J. Sample"), ("rating", "5")]),
    ("DSC04210.jpg", &[("shot", "2026-03-14"), ("made", "2026-03-14"), ("camera", "ILCE-7M4"), ("lens", "FE 35mm F1.4 GM"), ("photographer", "J. Sample"), ("rating", "5")]),
    ("DSC04388.ARW", &[("shot", "2026-03-15"), ("made", "2026-03-15"), ("camera", "ILCE-7M4"), ("lens", "FE 85mm F1.4 GM"), ("photographer", "J. Sample")]),
    ("DSC04388.jpg", &[("shot", "2026-03-15"), ("made", "2026-03-15"), ("camera", "ILCE-7M4"), ("lens", "FE 85mm F1.4 GM"), ("photographer", "J. Sample")]),
    ("C0012.mp4", &[("shot", "2026-03-15"), ("made", "2026-03-15"), ("camera", "ILME-FX3")]), ("Cover.psd", &[("made", "2026-03-20")]),
    ("Screenshot.png", &[("made", "2026-03-20")]), ("Invoice.pdf", &[("made", "2026-03-20"), ("title", "Invoice 1042"), ("author", "J. Sample")])];
const SAMPLE_ABOVE: &str = "Tanaka+2026-03-14 Kyoto";
fn sample_info(i: usize) -> tp::Info { SAMPLE_FILES[i].1.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() }

/// Try a template on a folder, without any upload and without the drive: which folders it makes and what lands in them.
/// No folder given: an invented Capture One export. Large folders: the first files only.
#[tauri::command]
pub async fn tpl_try(template: Value, path: String) -> Value {
    const MANY: usize = 300;
    let t = tp::normalize(&template); let parts = load_parts(); let p = Path::new(&path);
    let warning = tp::check_safe(&t).err();
    let mount = find(t["mountId"].as_str().unwrap_or(""));
    let drive = mount.as_ref().and_then(|m| m["name"].as_str().map(String::from)).unwrap_or("?".into());
    let provider = mount.as_ref().map(|m| crate::conn::provider(m).to_string()).unwrap_or("drive".into());
    // what every name part gives here, for the "+" menu
    let values = |c: &tp::Ctx, files: &[tp::File]| -> Value {
        let plan = tp::Plan::new(&t, &parts, c, files); let mut v = json!({});
        for id in ["folder", "above", "year", "month", "day"].into_iter().chain(parts.iter().filter_map(|p| p["id"].as_str())) { v[id] = json!(plan.level(&json!([{"part": id}]), None).ok()); }
        if files.iter().any(|f| f.info.contains_key("shot")) { v["shotdate"] = json!(plan.level(&json!([{"part": "shotdate", "first": true}]), None).ok()); }
        v
    };
    let run = || -> Result<Value, (tp::Ctx, String)> {
        let sample = path.is_empty();
        let ctx = if sample { tp::Ctx { folder: "Selects".into(), above: SAMPLE_ABOVE.into(), beside: vec![format!("{SAMPLE_ABOVE}.cosessiondb")], inside: vec![], today: tp::today() } } else { tp::Ctx::of(p) };
        if !sample && !p.is_dir() { return Err((ctx, "This folder is gone. Choose another one.".into())); }
        let (mut inc, all): (Vec<String>, usize) = if sample { (SAMPLE_FILES.iter().map(|f| f.0.to_string()).filter(|n| tp::passes(&t, n)).collect(), SAMPLE_FILES.len()) } else {
            if !few_files(p, 20_000) { return Err((ctx, "This folder holds very many files. Try a smaller one.".into())); }
            match (list_files(&path, Some(&t), &[]), list_files(&path, None, &[])) { (Ok(a), Ok(b)) => (a.into_keys().collect(), b.len()), (Err(e), _) | (_, Err(e)) => return Err((ctx, e)) } };
        // real photos and documents first: a Capture One folder starts with over a thousand small cache files
        inc.sort_by_cached_key(|n| (tp::kind_of(n) == "Other", n.matches('/').count(), n.clone())); let total = inc.len(); inc.truncate(MANY);
        let infos = if sample { inc.iter().map(|n| sample_info(SAMPLE_FILES.iter().position(|f| f.0 == n).unwrap())).collect() } else if tp::needs_reading(&t) { match read_facts(&path, &inc) { Ok(v) => v, Err(e) => return Err((ctx, e)) } } else { vec![tp::Info::new(); inc.len()] };
        let files: Vec<tp::File> = inc.into_iter().zip(infos).map(|(path, info)| tp::File { path, info }).collect();
        let plan = tp::Plan::new(&t, &parts, &ctx, &files);
        let (shared, groups) = match plan.shared().and_then(|s| plan.groups().map(|g| (s, g))) { Ok(x) => x, Err(e) => return Err((ctx, e)) };
        // an empty folder still shows where it would go
        let mut g: Vec<Value> = groups.iter().map(|(d, f)| json!({"path": d.split('/').filter(|x| !x.is_empty()).collect::<Vec<_>>(), "files": f.iter().take(3).collect::<Vec<_>>(), "count": f.len()})).collect();
        if g.is_empty() { g.push(json!({"path": shared.split('/').filter(|x| !x.is_empty()).collect::<Vec<_>>(), "files": [], "count": 0})); }
        let named: Vec<String> = parts.iter().filter(|x| x["from"] == "file" && tp::uses_part(&t, x["id"].as_str().unwrap_or("?"))).filter_map(|x| { let e = x["ext"].as_str()?; ctx.file_named(e).map(|n| format!("{n}.{}", e.trim_start_matches('.'))) }).collect();
        let beside: Vec<&String> = named.iter().filter(|n| ctx.beside.iter().any(|b| names::nfc(b).eq_ignore_ascii_case(n))).collect();
        let inside: Vec<&String> = named.iter().filter(|n| !beside.contains(n)).collect();
        Ok(json!({"drive": drive, "groups": g, "total": total, "shown": files.len(), "left": all - total, "folder": ctx.folder, "above": ctx.above, "beside": beside, "inside": inside,
            "shortcut": shortcut_name(&shared, &drive, &provider), "warning": warning.clone(), "values": values(&ctx, &files)}))
    };
    run().unwrap_or_else(|(c, e)| json!({"error": e, "drive": drive, "folder": c.folder, "above": c.above, "warning": warning, "values": values(&c, &[])}))
}
/// Is this folder small enough to look through while the user waits?
fn few_files(p: &Path, max: usize) -> bool {
    let (mut n, mut todo) = (0, vec![p.to_path_buf()]);
    while let Some(d) = todo.pop() { for e in std::fs::read_dir(&d).into_iter().flatten().flatten() { n += 1; if n > max { return false; } if e.file_type().map(|t| t.is_dir()).unwrap_or(false) { todo.push(e.path()); } } }
    true
}
/// What one file says about itself. No path: one of the invented files.
#[tauri::command]
pub async fn file_facts(path: String, sample: usize) -> Result<Value, String> {
    let (name, info) = if path.is_empty() { let i = sample.min(SAMPLE_FILES.len() - 1); (SAMPLE_FILES[i].0.to_string(), sample_info(i)) } else {
        let p = Path::new(&path); if !p.is_file() { return Err("This file is gone. Choose another one.".into()); }
        let n = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        (n.clone(), read_facts(&p.parent().unwrap_or(p).to_string_lossy(), &[n])?.remove(0)) };
    let mut facts = json!({});
    for k in tp::FACTS { facts[k] = json!(tp::fact_text(k, &name, &info)); }
    Ok(json!({"name": name, "facts": facts}))
}
/// A real name to drag on, and others from the same place to compare with.
#[tauri::command]
pub async fn name_examples(path: String, from: String, ext: String) -> Value {
    let p = Path::new(&path); let nm = |p: &Path| p.file_name().map(|n| names::nfc(&n.to_string_lossy())).unwrap_or_default();
    let dirs = |d: &Path| { let mut v: Vec<PathBuf> = std::fs::read_dir(d).into_iter().flatten().flatten().filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false)).map(|e| e.path()).filter(|p| !nm(p).starts_with('.')).collect(); v.sort(); v.truncate(400); v };
    let within = |d: &Path| { let mut c = tp::Ctx::of(d); c.beside = vec![]; c.file_named(&ext) };
    let (ex, mut others): (Option<String>, Vec<String>) = if path.is_empty() || !p.is_dir() { (None, vec![]) } else { match from.as_str() {
        "file" => { let home = if p.parent().and_then(within).is_some() { p.parent().unwrap() } else { p };
            (tp::Ctx::of(p).file_named(&ext), home.parent().map(|d| dirs(d).iter().filter_map(|d| within(d)).collect()).unwrap_or_default()) }
        f => { let x = if f == "above" { p.parent().unwrap_or(p) } else { p }; (Some(nm(x)).filter(|n| !n.is_empty()), x.parent().map(|d| dirs(d).iter().map(|d| nm(d)).collect()).unwrap_or_default()) }
    } };
    others.retain(|n| Some(n) != ex.as_ref()); others.dedup();
    let step = (others.len() / 6).max(1); let mut pick: Vec<String> = others.into_iter().step_by(step).take(6).collect();
    let own = !pick.is_empty();
    if !own { pick = ["Suzuki+2025-11-02 Nara", "Session 2024_05_01 Family", "Wedding Smith", "鈴木様_お宮参り_2025年11月2日", "七五三（高橋）2025.10.5"].map(String::from).to_vec(); }
    json!({"example": ex.unwrap_or(SAMPLE_ABOVE.into()), "others": pick, "real": own})
}
#[tauri::command] pub fn name_learn(q: Value) -> Value { names::learn(&q) }
/// A name as the page needs it to draw: its date (dragged as one piece), what is in it, and where the given bits are.
#[tauri::command]
pub fn name_read(name: String, bits: Vec<names::Bit>) -> Value {
    let n = names::nfc(&name);
    json!({"name": n, "date": names::find_date(&n).map(|d| d.at), "found": names::found(&n), "at": bits.iter().map(|b| names::bit_at(b, &n)).collect::<Vec<_>>()})
}
#[tauri::command]
pub async fn pick_path(app: AppHandle, folder: bool) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    let d = app.dialog().file();
    let p = if folder { d.blocking_pick_folder() } else { d.blocking_pick_file() }?;
    p.into_path().ok().map(|p| p.to_string_lossy().to_string())
}
/// The same commands for the browser preview (dev/preview.py), without windows.
#[cfg(debug_assertions)]
pub fn engine(cmd: &str, a: &Value) -> Result<Value, String> {
    let s = |k: &str| a[k].as_str().unwrap_or("").to_string(); let run = |f| tauri::async_runtime::block_on(f);
    let items = || serde_json::from_value::<Option<Vec<String>>>(a["items"].clone()).unwrap_or(None);
    Ok(match cmd {
        "tpl_list" => tpl_list(), "tpl_save" => json!(tpl_save(a["template"].clone())?), "tpl_delete" => json!(tpl_delete(s("id"))?),
        "part_save" => json!(part_save(a["part"].clone())?), "part_delete" => json!(part_delete(s("id"))?),
        "tpl_try" => run(Box::pin(async { Ok(tpl_try(a["template"].clone(), s("path")).await) }) as std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, String>>>>)?,
        "file_facts" => run(Box::pin(file_facts(s("path"), a["sample"].as_u64().unwrap_or(0) as usize)))?,
        "name_examples" => run(Box::pin(async { Ok(name_examples(s("path"), s("from"), s("ext")).await) }))?,
        "name_learn" => name_learn(a["q"].clone()), "name_read" => name_read(s("name"), serde_json::from_value(a["bits"].clone()).unwrap_or_default()),
        "upload_targets" => upload_targets(s("path"), items()), "upload_dry_run" => run(Box::pin(upload_dry_run(s("path"), s("id"), items())))?,
        _ => return Err(format!("unknown: {cmd}")),
    })
}

// ---------- resolving a clicked folder ----------
struct Target { t: Value, m: Value, parts: Vec<Value>, ctx: tp::Ctx, path: PathBuf }
fn resolve(path: &str, id: &str) -> Result<Target, String> {
    let p = Path::new(path);
    if !p.is_dir() { return Err("Pick a folder (not a file).".into()); }
    if p.starts_with(mounts_dir()) { return Err("This folder is already inside a J-MOUNT drive.".into()); }
    let t = load_templates().into_iter().find(|x| x["id"] == id).ok_or("Template not found")?;
    let m = find(t["mountId"].as_str().unwrap_or("")).ok_or("This template's drive no longer exists. Edit the template.")?;
    if remote_of(&m).is_empty() { return Err("No sign-in is stored for this drive".into()); }
    Ok(Target { t, m, parts: load_parts(), ctx: tp::Ctx::of(p), path: p.to_path_buf() })
}
/// One rclone run: a destination, and the files for it. `None` = the whole folder through the template's filters.
struct Run { sub: String, files: Option<Vec<String>> }
/// Everything decided before the first byte moves.
struct Job { x: Target, runs: Vec<Run>, shared: String, inc: HashMap<String, u64>, all: HashMap<String, u64>, sorted: bool }
fn plan(path: &str, id: &str, items: &Option<Vec<String>>) -> Result<Job, String> {
    let x = resolve(path, id)?;
    tp::check_safe(&x.t)?;
    let has_sel = items.as_ref().map(|i| !i.is_empty()).unwrap_or(false);
    let (inc, all) = scope(path, &x.t, items)?;
    let mut rels: Vec<String> = inc.keys().cloned().collect(); rels.sort();
    let sorted = tp::is_sorted(&x.t);
    let (shared, runs) = {
        let infos = if tp::needs_reading(&x.t) { read_facts(path, &rels)? } else { vec![tp::Info::new(); rels.len()] };
        let files: Vec<tp::File> = if tp::about_files(&x.t) { rels.iter().cloned().zip(infos).map(|(path, info)| tp::File { path, info }).collect() } else { vec![] };
        let p = tp::Plan::new(&x.t, &x.parts, &x.ctx, &files);
        let shared = p.shared()?;
        let runs: Vec<Run> = if sorted { p.groups()?.into_iter().map(|(sub, f)| Run { sub, files: Some(f) }).collect() }
            else if has_sel { if rels.is_empty() { vec![] } else { vec![Run { sub: shared.clone(), files: Some(rels) }] } }
            else { vec![Run { sub: shared.clone(), files: None }] };
        (shared, runs)
    };
    let mut j = Job { x, runs, shared, inc, all, sorted };
    if !j.inc.is_empty() {
        let remote = remote_of(&j.x.m); let mut seen = HashMap::new();
        for r in &mut j.runs { r.sub = same_folder(&remote, &r.sub, &mut seen)?; }
        j.shared = same_folder(&remote, &j.shared, &mut seen)?;
    }
    Ok(j)
}
/// Google Drive takes ガ written as one character or as two for different names. When a folder already exists in the other
/// spelling, use that one, so an upload never makes a look-alike next to it.
fn same_folder(remote: &str, sub: &str, seen: &mut HashMap<String, Vec<String>>) -> Result<String, String> {
    use unicode_normalization::UnicodeNormalization;
    let mut out: Vec<String> = vec![]; let mut exists = true;
    for c in sub.split('/').filter(|c| !c.is_empty()) {
        let mut name = c.to_string();
        if exists && c.nfd().collect::<String>() != c.nfc().collect::<String>() {
            let parent = out.join("/");
            if !seen.contains_key(&parent) {
                let o = rclone_proc(&["lsjson".into(), "--dirs-only".into(), "--no-modtime".into(), format!("{remote}:{parent}")]).output().map_err(|e| e.to_string())?;
                let v = if o.status.success() { serde_json::from_slice::<Value>(&o.stdout).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().filter_map(|f| f["Name"].as_str().map(String::from)).collect() }
                    else if o.status.code() == Some(3) { vec![] } // the parent does not exist yet
                    else { return Err(String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("Could not look at the drive").to_string()) };
                seen.insert(parent.clone(), v);
            }
            let there = &seen[&parent];
            if !there.contains(&name) { match there.iter().find(|n| names::nfc(n) == names::nfc(c)) { Some(n) => name = n.clone(), None => exists = false } }
        }
        out.push(name);
    }
    Ok(out.join("/"))
}

// ---------- a selection (files and/or several items) instead of one whole folder ----------
// `path` is then the folder the items sit in and `items` their names. The destination is the one that folder would get,
// so each item lands exactly where a full upload of the folder would put it.
/// (device, inode) of every selected item. Identity instead of names: Finder may hand over NFD names while rclone
/// lists NFC, and a name mismatch must never widen what gets uploaded.
fn selection(path: &str, items: &[String]) -> Result<Vec<(u64, u64)>, String> {
    use std::os::unix::fs::MetadataExt;
    if items.is_empty() { return Err("Nothing is selected.".into()); }
    items.iter().map(|n| {
        if n.is_empty() || n.contains('/') || n.contains('\n') || n == "." || n == ".." { return Err(format!("Can't upload “{n}”.")); }
        std::fs::symlink_metadata(Path::new(path).join(n)).map(|m| (m.dev(), m.ino())).map_err(|_| format!("“{n}” is no longer in this folder."))
    }).collect()
}
fn glob_escape(s: &str) -> String { s.chars().flat_map(|c| if "\\*?[]{}".contains(c) { vec!['\\', c] } else { vec![c] }).collect() }
/// Listing speed-up only: skip folders next to the selection. A rule that fails to match just costs time.
fn prune_rules(path: &str, sel: &[(u64, u64)]) -> Vec<String> {
    use std::os::unix::fs::MetadataExt;
    let mut v: Vec<String> = std::fs::read_dir(path).map(|d| d.filter_map(|e| e.ok()).filter_map(|e| {
        let m = e.metadata().ok()?;
        if !m.is_dir() || sel.contains(&(m.dev(), m.ino())) { return None; }
        Some(format!("- /{}/**", glob_escape(&e.file_name().to_string_lossy())))
    }).collect()).unwrap_or_default();
    if v.len() > 2000 { v.clear(); }
    v
}
/// Keep only listed files that are, or sit inside, a selected item.
fn keep_selected(path: &str, sel: &[(u64, u64)], files: HashMap<String, u64>) -> HashMap<String, u64> {
    use std::os::unix::fs::MetadataExt;
    let mut top: HashMap<String, bool> = HashMap::new();
    files.into_iter().filter(|(k, _)| {
        let first = k.split('/').next().unwrap_or("").to_string();
        *top.entry(first.clone()).or_insert_with(|| std::fs::symlink_metadata(Path::new(path).join(&first)).map(|m| sel.contains(&(m.dev(), m.ino()))).unwrap_or(false))
    }).collect()
}
/// The files of this upload (template filters applied) and all files in scope without filters.
fn scope(path: &str, t: &Value, items: &Option<Vec<String>>) -> Result<(HashMap<String, u64>, HashMap<String, u64>), String> {
    match items.as_ref().filter(|i| !i.is_empty()) {
        None => Ok((list_files(path, Some(t), &[])?, list_files(path, None, &[])?)),
        Some(items) => {
            let sel = selection(path, items)?;
            let prune = prune_rules(path, &sel);
            Ok((keep_selected(path, &sel, list_files(path, Some(t), &prune)?), keep_selected(path, &sel, list_files(path, None, &prune)?)))
        }
    }
}
/// rclone arguments for one run. An empty list is refused, never passed on (rclone would take it as "everything").
fn run_args(j: &Job, r: &Run, dry: bool) -> Result<Vec<String>, String> {
    let (src, dest) = (j.x.path.to_string_lossy().to_string(), format!("{}:{}", remote_of(&j.x.m), r.sub));
    let Some(files) = &r.files else { return Ok(tp::rclone_args(&j.x.t, &src, &dest, dry)) };
    if files.is_empty() { return Err("None of the selected files pass this template's filters.".into()); }
    if let Some(f) = files.iter().find(|f| f.contains('\n')) { return Err(format!("The name of “{}” has a line break in it. Rename it first.", f.replace('\n', " "))); }
    let f = data_dir().join(if dry { "run/upload-preview.txt" } else { "run/upload-files.txt" });
    std::fs::write(&f, files.iter().map(|n| format!("{n}\n")).collect::<String>()).map_err(|e| e.to_string())?;
    Ok(tp::rclone_args_files(&j.x.t, &src, &dest, &f.to_string_lossy(), dry))
}
fn dest_text(j: &Job) -> String {
    let d = display(&j.x.m, &j.shared);
    if j.sorted { format!("{d}, sorted into {} folder{}", j.runs.len(), if j.runs.len() == 1 { "" } else { "s" }) } else { d }
}

#[tauri::command]
pub fn upload_targets(path: String, items: Option<Vec<String>>) -> Value {
    let sel_err = items.as_ref().filter(|i| !i.is_empty()).and_then(|i| selection(&path, i).err());
    let list: Vec<Value> = load_templates().into_iter().map(|t| {
        let id = t["id"].as_str().unwrap_or("").to_string();
        let base = json!({"id": id, "name": t["name"], "mountId": t["mountId"], "transferMode": t["transferMode"], "conflictLabel": tp::conflict_label(t["conflictMode"].as_str().unwrap_or(""))});
        let mut o = base;
        match sel_err.clone().map(Err).unwrap_or_else(|| resolve(&path, &id)).and_then(|x| { tp::check_safe(&x.t)?; tp::describe(&x.t, &x.parts, &x.ctx).map(|d| (x, d)) }) {
            Ok((x, d)) => { o["dest"] = json!([vec![x.m["name"].as_str().unwrap_or("?").to_string()], d].concat().join(" / ")); o["shortcut"] = x.t["shortcut"].clone(); }
            Err(e) => { o["error"] = json!(e); }
        }
        o
    }).collect();
    json!({"path": path, "templates": list, "running": JOB.lock().unwrap().is_some()})
}

// ---------- rclone runs ----------
fn rclone_proc(args: &[String]) -> Command {
    let mut c = Command::new(rclone());
    c.args(args).env("RCLONE_CONFIG", rconf()).env("LANG", "en_US.UTF-8").env("LC_ALL", "en_US.UTF-8");
    c
}
/// Recursive local file list (path -> size), optionally with the template's filters.
fn list_files(src: &str, t: Option<&Value>, first_rules: &[String]) -> Result<HashMap<String, u64>, String> {
    let mut a: Vec<String> = ["lsjson", "-R", "--files-only", "--no-mimetype", "--no-modtime", "--local-unicode-normalization", src].map(String::from).to_vec();
    a.extend(first_rules.iter().flat_map(|r| ["--filter".to_string(), r.clone()]));
    if let Some(t) = t { a.extend(tp::filter_args(t)); }
    let o = rclone_proc(&a).output().map_err(|e| e.to_string())?;
    if !o.status.success() { return Err(String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("Could not list the folder").to_string()); }
    let v: Value = serde_json::from_slice(&o.stdout).unwrap_or(json!([]));
    Ok(v.as_array().cloned().unwrap_or_default().iter().map(|f| (f["Path"].as_str().unwrap_or("").to_string(), f["Size"].as_u64().unwrap_or(0))).collect())
}
fn last_error(lines: &[Value]) -> Option<String> {
    lines.iter().rev().find(|l| l["level"] == "error" || l["level"] == "critical")
        .map(|l| { let o = l["object"].as_str().unwrap_or(""); let m = l["msg"].as_str().unwrap_or("").trim(); if o.is_empty() { m.to_string() } else { format!("{o}: {m}") } })
}
fn parse_json_lines(b: &[u8]) -> Vec<Value> { String::from_utf8_lossy(b).lines().filter_map(|l| serde_json::from_str(l).ok()).collect() }
fn sample(mut v: Vec<String>, n: usize) -> Vec<String> { v.sort(); v.truncate(n); v }

#[tauri::command]
pub async fn upload_dry_run(path: String, id: String, items: Option<Vec<String>>) -> Result<Value, String> {
    let j = plan(&path, &id, &items)?;
    let excluded: Vec<String> = j.all.keys().filter(|k| !j.inc.contains_key(*k)).cloned().collect();
    let mut would: Vec<String> = vec![]; let mut dests: Vec<Value> = vec![];
    if !j.inc.is_empty() {
        for r in &j.runs {
            let o = rclone_proc(&run_args(&j, r, true)?).output().map_err(|e| e.to_string())?;
            let lines = parse_json_lines(&o.stderr);
            if !o.status.success() { return Err(last_error(&lines).unwrap_or_else(|| "The dry run failed".into())); }
            let w: Vec<String> = lines.iter().filter(|l| l["msg"].as_str().map(|m| m.contains("dry-run") && m.contains("Skipped") && !m.contains("delete")).unwrap_or(false))
                .filter_map(|l| l["object"].as_str().map(|s| s.to_string())).filter(|s| j.inc.contains_key(s)).collect();
            dests.push(json!({"dest": display(&j.x.m, &r.sub), "files": r.files.as_ref().map(|f| f.len()).unwrap_or(j.inc.len()), "upload": w.len()}));
            would.extend(w);
        }
    }
    let would_bytes: u64 = would.iter().map(|k| j.inc[k]).sum();
    Ok(json!({"files": j.inc.len(), "bytes": j.inc.values().sum::<u64>(), "upload": would.len(), "uploadBytes": would_bytes, "dests": if j.sorted { json!(dests) } else { json!([]) },
              "skipped": j.inc.len().saturating_sub(would.len()), "excluded": excluded.len(), "excludedSample": sample(excluded, 8),
              "uploadSample": sample(would, 8), "dest": dest_text(&j), "transferMode": j.x.t["transferMode"]}))
}

/// The one upload that may run: its rclone process, or 0 while it is between two processes.
static JOB: Mutex<Option<u32>> = Mutex::new(None);
static CANCELLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Frees the place for the next upload, however this one ends.
struct Busy;
impl Busy {
    fn take() -> Result<Busy, String> {
        let mut j = JOB.lock().unwrap();
        if j.is_some() { return Err("Another upload is still running. Wait for it or cancel it first.".into()); }
        *j = Some(0); CANCELLED.store(false, SeqCst); Ok(Busy)
    }
}
impl Drop for Busy { fn drop(&mut self) { if let Ok(mut j) = JOB.lock() { *j = None; } CANCELLED.store(false, SeqCst); } }

#[tauri::command]
pub fn upload_cancel() {
    if let Some(pid) = *JOB.lock().unwrap() {
        CANCELLED.store(true, SeqCst);
        if pid > 0 { let _ = Command::new("kill").args(["-TERM", &pid.to_string()]).status(); }
    }
}

/// Checks the request and takes the one upload place; both callers (the window and AI access) start from here.
fn upload_prepare(path: &str, id: &str, items: &Option<Vec<String>>) -> Result<(Busy, Job), String> {
    let busy = Busy::take()?;
    let j = plan(path, id, items)?;
    if j.runs.is_empty() || (j.sorted && j.inc.is_empty()) { return Err("None of these files pass this template's filters.".into()); }
    Ok((busy, j))
}
fn upload_note(d: &Value, dest: &str) {
    notify_always("J-MOUNT", &if d["cancelled"] == true { "Upload cancelled".to_string() } else if d["ok"] == true { format!("Uploaded {} file(s) to {dest}", d["files"]) } else { format!("Upload to {dest} had a problem") });
}

#[tauri::command]
pub async fn upload_start(app: AppHandle, path: String, id: String, items: Option<Vec<String>>) -> Result<(), String> {
    let (busy, j) = upload_prepare(&path, &id, &items)?;
    let dest = dest_text(&j);
    let _ = app.emit("upload-progress", json!({"pct": 0, "dest": dest}));
    thread::spawn(move || {
        let d = run_job(&j, &|p| { let _ = app.emit("upload-progress", p); });
        drop(busy);
        let _ = app.emit("upload-done", &d);
        upload_note(&d, &dest);
    });
    Ok(())
}

/// The same upload for AI access: runs in the caller's thread (an AI job) and answers when it ends. `tell` gets the
/// progress numbers. The window is not told; the AI's own notification comes from the channel.
pub fn upload_blocking(path: &str, id: &str, items: &Option<Vec<String>>, tell: &dyn Fn(Value)) -> Result<Value, String> {
    let (busy, j) = upload_prepare(path, id, items)?;
    let d = run_job(&j, tell);
    drop(busy);
    Ok(d)
}
/// All runs of a job, one after the other. A run with a problem does not stop the others; the job then counts as not ok.
fn run_job(j: &Job, tell: &dyn Fn(Value)) -> Value {
    let dest = dest_text(j); let many = j.runs.len() > 1; let total: u64 = j.inc.values().sum();
    let size = |r: &Run| r.files.as_ref().map(|f| f.iter().filter_map(|n| j.inc.get(n)).sum::<u64>()).unwrap_or(total);
    let (mut ok, mut error, mut files, mut bytes, mut before) = (true, None::<String>, 0u64, 0.0, 0u64);
    for r in &j.runs {
        if CANCELLED.load(SeqCst) { break; }
        let sure = if many { make_sure_folder(&remote_of(&j.x.m), &r.sub) } else { Ok(()) };
        match sure.and_then(|_| run_args(j, r, false)).and_then(|a| run_rclone(&a, &|s| {
            let (b, tb) = (s["bytes"].as_f64().unwrap_or(0.0), s["totalBytes"].as_f64().unwrap_or(0.0));
            let (done, all) = if many { (before as f64 + b.min(size(r) as f64), total as f64) } else { (b, tb) };
            let cur = s["transferring"].as_array().and_then(|a| a.first()).and_then(|t| t["name"].as_str()).unwrap_or("");
            let f = s["transfers"].as_u64().unwrap_or(0);
            tell(json!({"pct": if all > 0.0 { (done / all * 100.0).floor() } else { 0.0 }, "bytes": done, "totalBytes": all, "files": if many { json!(files + f) } else { s["transfers"].clone() },
                "totalFiles": if many { json!(j.inc.len()) } else { s["totalTransfers"].clone() }, "speed": s["speed"], "eta": s["eta"], "errors": s["errors"], "current": cur, "dest": dest}));
        }, &|file, size| {
            // these uploads have their own rclone, so the drive's list of finished transfers never sees them
            let name = if r.sub.is_empty() { file.to_string() } else { format!("{}/{file}", r.sub) };
            crate::append_history(&json!({"ts": crate::now_secs(), "mountId": j.x.m["id"], "mount": j.x.m["name"], "name": name, "size": size, "dir": "up"}));
        })) {
            Ok((good, stats, err)) => { files += stats["transfers"].as_u64().unwrap_or(0); bytes += stats["bytes"].as_f64().unwrap_or(0.0); if !good { ok = false; error = error.or(err); } }
            Err(e) => { ok = false; error = error.or(Some(e)); }
        }
        before += size(r);
    }
    let _ = std::fs::remove_file(data_dir().join("run/upload-files.txt"));
    let cancelled = CANCELLED.load(SeqCst);
    let note = if ok && !cancelled && j.x.t["shortcut"] != "none" { Some(make_shortcut(j)) } else { None };
    let error = if ok || cancelled { None } else { error.or(Some("The upload stopped with an error".into())) };
    json!({"ok": ok, "cancelled": cancelled, "error": error, "files": files, "bytes": bytes, "dest": dest, "alias": note, "transferMode": j.x.t["transferMode"]})
}
/// One rclone process from start to end: (went well, last numbers, what went wrong).
fn run_rclone(args: &[String], tell: &dyn Fn(&Value), copied: &dyn Fn(&str, &Value)) -> Result<(bool, Value, Option<String>), String> {
    let mut child = {
        let mut job = JOB.lock().unwrap();
        if CANCELLED.load(SeqCst) { return Err("Cancelled".into()); }
        let c = rclone_proc(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
        *job = Some(c.id()); c
    };
    let mut stats = json!({}); let mut errs: Vec<Value> = vec![];
    if let Some(err) = child.stderr.take() {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            if v["level"] == "error" || v["level"] == "critical" { errs.push(v.clone()); }
            if v["stats"].is_object() { stats = v["stats"].clone(); tell(&stats); }
            if v["msg"].as_str().is_some_and(|m| m.contains("Copied (")) { if let Some(n) = v["object"].as_str() { copied(n, &v["size"]); } }
        }
    }
    *JOB.lock().unwrap() = Some(0); // before wait(): a process that is not collected yet keeps its number, so cancel never hits a stranger
    let ok = child.wait().map(|s| s.success()).unwrap_or(false);
    Ok((ok, stats, last_error(&errs)))
}
/// Make a destination and wait until the drive shows it. The next run then finds the shared folders instead of making them
/// again (Google allows two folders of the same name).
fn make_sure_folder(remote: &str, sub: &str) -> Result<(), String> {
    if sub.is_empty() { return Ok(()); }
    let dest = format!("{remote}:{sub}");
    let o = rclone_proc(&["mkdir".into(), dest.clone()]).output().map_err(|e| e.to_string())?;
    if !o.status.success() { return Err(String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("Could not make the folder").to_string()); }
    for _ in 0..15 {
        let o = rclone_proc(&["lsjson".into(), "--stat".into(), "--no-modtime".into(), dest.clone()]).output().map_err(|e| e.to_string())?;
        if o.status.success() && serde_json::from_slice::<Value>(&o.stdout).map(|v| v["IsDir"] == true).unwrap_or(false) { return Ok(()); }
        if CANCELLED.load(SeqCst) { return Err("Cancelled".into()); }
        thread::sleep(std::time::Duration::from_secs(1));
    }
    Err(format!("“{sub}” did not show up on the drive. Its files were not uploaded."))
}

fn shortcut_name(shared: &str, drive: &str, provider: &str) -> String { format!("{}{}", crate::conn::shortcut_prefix(provider), shared.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or(drive).replace(['/', ':'], "-")) }
/// J-MOUNT shortcut "GDrive - <name>.inetloc" to the folder all files share. Needs no connected drive, and opening it
/// later offers to connect the drive (a Finder alias hangs Finder instead).
fn make_shortcut(j: &Job) -> String {
    let name = shortcut_name(&j.shared, j.x.m["name"].as_str().unwrap_or("drive"), crate::conn::provider(&j.x.m));
    let dir = match j.x.t["shortcut"].as_str() { Some("inside") => j.x.path.clone(), Some("desktop") => home_dir().join("Desktop"), _ => j.x.path.parent().unwrap_or(&j.x.path).to_path_buf() };
    let file = dir.join(format!("{name}.inetloc"));
    match std::fs::write(&file, crate::shortcut_plist(j.x.m["id"].as_str().unwrap_or(""), &j.shared)) {
        Ok(_) => { crate::shortcut_icon(&file); format!("J-MOUNT shortcut “{name}” made") }
        Err(e) => format!("No J-MOUNT shortcut: {e}"),
    }
}

/// Open the picker for a folder (from the Finder menu).
pub fn open_upload(app: &AppHandle, path: &str, template: &str, items: &str) {
    let enc = |v: &str| -> String { v.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect() };
    let mut q = format!("path={}", enc(path));
    if !template.is_empty() { q.push_str(&format!("&template={}", enc(template))); }
    if !items.is_empty() { q.push_str(&format!("&items={}", enc(items))); } // names joined with "/" (never part of a name)
    let _ = open_named(app, "upload", &q);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_keeps_only_picked_items_even_with_nfd_names() {
        let d = std::env::temp_dir().join(format!("jm-sel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let nfd = "カ\u{3099}イト\u{3099}.jpg"; // ガイド.jpg, decomposed like Finder hands it over
        let nfc = "ガイド.jpg";               // what rclone lists with --local-unicode-normalization
        for p in ["a.jpg", "sub/in.jpg", "other/x.jpg", "we[i]rd*/y.jpg", nfd] {
            let f = d.join(p); std::fs::create_dir_all(f.parent().unwrap()).unwrap(); std::fs::write(f, b"x").unwrap();
        }
        let path = d.to_string_lossy().to_string();
        let sel = selection(&path, &["a.jpg".into(), "sub".into(), nfd.into()]).unwrap();
        let listed: HashMap<String, u64> = ["a.jpg", "sub/in.jpg", "other/x.jpg", "we[i]rd*/y.jpg", nfc].iter().map(|k| (k.to_string(), 1)).collect();
        let mut kept: Vec<String> = keep_selected(&path, &sel, listed).into_keys().collect(); kept.sort();
        assert_eq!(kept, ["a.jpg", "sub/in.jpg", nfc]);
        let mut prune = prune_rules(&path, &sel); prune.sort();
        assert_eq!(prune, ["- /other/**", "- /we\\[i\\]rd\\*/**"]);
        assert!(selection(&path, &["gone.jpg".into()]).is_err() && selection(&path, &["../x".into()]).is_err() && selection(&path, &[]).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A small JPEG with a capture date and a camera written in it.
    fn photo(p: &Path, plain: &[u8], shot: &str, camera: &str) {
        let mut t: Vec<u8> = b"II*\0\x08\0\0\0".to_vec(); let cam = format!("{camera}\0"); let date = format!("{shot}\0");
        let entry = |tag: u16, ty: u16, n: usize, v: usize| { let mut e = vec![]; e.extend(tag.to_le_bytes()); e.extend(ty.to_le_bytes()); e.extend((n as u32).to_le_bytes()); e.extend((v as u32).to_le_bytes()); e };
        let (exif, data) = (8 + 2 + 24 + 4, 8 + 2 + 24 + 4 + 2 + 12 + 4);
        t.extend(2u16.to_le_bytes()); t.extend(entry(0x0110, 2, cam.len(), data)); t.extend(entry(0x8769, 4, 1, exif)); t.extend([0; 4]);
        t.extend(1u16.to_le_bytes()); t.extend(entry(0x9003, 2, date.len(), data + cam.len())); t.extend([0; 4]); t.extend(cam.bytes()); t.extend(date.bytes());
        let mut o = vec![0xFF, 0xD8, 0xFF, 0xE1]; o.extend(((t.len() + 8) as u16).to_be_bytes()); o.extend(b"Exif\0\0"); o.extend(t); o.extend(&plain[2..]);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, o).unwrap();
    }
    fn tree(d: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        let (mut v, mut todo) = (std::collections::BTreeMap::new(), vec![d.to_path_buf()]);
        while let Some(x) = todo.pop() { for e in std::fs::read_dir(&x).unwrap().flatten() { if e.path().is_dir() { todo.push(e.path()) } else { v.insert(names::nfc(&e.path().strip_prefix(d).unwrap().to_string_lossy()), std::fs::read(e.path()).unwrap()); } } }
        v
    }
    /// Sorted uploads for real, in a sandbox: HOME is a temp folder and the "drive" a local folder (no network, no Google,
    /// none of the user's drives). Needs bin/jm-fileinfo (build-app.sh makes it).
    /// Run: JM_RCLONE=<path to rclone> cargo test e2e_sorted -- --ignored --nocapture
    #[test] #[ignore] fn e2e_sorted_upload() {
        let rc = std::env::var("JM_RCLONE").expect("set JM_RCLONE");
        let home = std::env::temp_dir().canonicalize().unwrap().join(format!("jm-sort-{}", std::process::id())); let _ = std::fs::remove_dir_all(&home); std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("HOME", &home); crate::ensure_dirs(); std::fs::create_dir_all(home.join("Desktop")).unwrap();
        let drive = home.join("drive"); std::fs::create_dir_all(&drive).unwrap();
        std::os::unix::fs::symlink(&rc, rclone()).unwrap();
        std::fs::write(rconf(), format!("[jmtest]\ntype = alias\nremote = {}\n", drive.display())).unwrap();
        write_json(&data_dir().join("config/mounts.json"), &json!([{"id": "m9", "name": "Sandbox", "dir": home.join("Mounts/Sandbox"), "remote": "jmtest"}])).unwrap();
        // the old form moves over: the old file stays next to the new one
        write_json(&tpl_file(), &json!([{"id": "old", "name": "Old", "mountId": "m9", "nameMode": "cosessiondb", "pathPattern": "{year}/{session}", "createAlias": true, "exclude": ["*.psd", "*.psb"], "skipJunk": true, "conflictMode": "skip", "transferMode": "copy"}])).unwrap();
        let jpg = home.join("plain.jpg");
        assert!(Command::new("sips").args(["-s", "format", "jpeg", "-z", "8", "8"]).arg(concat!(env!("CARGO_MANIFEST_DIR"), "/icons/32x32.png")).arg("--out").arg(&jpg).output().unwrap().status.success());
        let plain = std::fs::read(&jpg).unwrap();
        let src = home.join("Pictures/Tanaka+2026-03-14 ガイド/Selects"); let s = src.to_string_lossy().to_string();
        let fill = || { let _ = std::fs::remove_dir_all(&src);
            photo(&src.join("a.JPG"), &plain, "2026:03:14 10:00:00", "Sony A7"); photo(&src.join("sub/b.jpg"), &plain, "2026:03:15 00:10:00", "Canon R5"); photo(&src.join("カ\u{3099}.jpg"), &plain, "2026:03:15 00:11:00", "Sony A7");
            for f in ["none.jpg", "raw.ARW", "Notes.pdf", "x.PSD", ".DS_Store", "GDrive - old.inetloc", "broken.cr3"] { std::fs::write(src.join(f), if f == "none.jpg" { plain.clone() } else { f.as_bytes().to_vec() }).unwrap(); } };
        fill(); std::fs::write(src.parent().unwrap().join("Tanaka+2026-03-14 ガイド.cosessiondb"), "x").unwrap();
        let go = |id: &str, items: Option<Vec<String>>| { let b = Busy::take().unwrap(); let j = plan(&s, id, &items).unwrap(); let r = run_job(&j, &|_| {}); drop(b); r };
        let save = |t: Value| tpl_save(t).unwrap();
        let keys = |t: &std::collections::BTreeMap<String, Vec<u8>>| t.keys().cloned().collect::<Vec<_>>();

        // 1) the old template: one run, same place as before, shortcut next to the folder
        let r = go("old", None); assert_eq!(r["ok"], true, "{r}");
        let got = tree(&drive); println!("old: {:?}", keys(&got));
        assert!(got.keys().all(|k| k.starts_with("2026/+2026-03-14 ガイド/")) && got.len() == 7 && !got.keys().any(|k| k.contains("PSD") || k.contains("inetloc")));
        assert!(src.parent().unwrap().join("GDrive - +2026-03-14 ガイド.inetloc").exists());
        // 2) sorted by own rules and capture date, copy
        let id = save(json!({"name": "S", "mountId": "m9", "exclude": ["@Photoshop"], "shortcut": "desktop", "levels": [[{"text": "Sorted"}]],
            "sort": {"rules": [{"match": [{"f": "camera", "v": "Canon R5"}], "levels": [[{"text": "R5"}]]}, {"match": ["JPEG"], "levels": [[{"part": "shotdate"}]]}, {"match": [], "levels": []}], "rest": [[{"part": "kind"}], []]}}));
        assert!(data_dir().join("config/templates-old.json").exists()); assert_eq!(load_templates()[0]["shortcut"], "beside");
        let dry = tauri::async_runtime::block_on(upload_dry_run(s.clone(), id.clone(), None)).unwrap();
        assert_eq!((dry["upload"].as_u64(), dry["excluded"].as_u64(), dry["dests"].as_array().unwrap().len()), (Some(7), Some(3), 6), "{dry}"); assert!(!drive.join("Sorted").exists(), "a preview makes nothing");
        let r = go(&id, None); assert_eq!((r["ok"].clone(), r["files"].as_u64()), (json!(true), Some(7)), "{r}");
        let got = tree(&drive.join("Sorted")); println!("sorted: {:?}", keys(&got));
        assert_eq!(keys(&got), ["2026-03-14/a.JPG", "2026-03-15/ガ.jpg", "Document/Notes.pdf", "No date/none.jpg", "R5/sub/b.jpg", "RAW/broken.cr3", "RAW/raw.ARW"]);
        let history: Vec<String> = crate::get_history(100).as_array().unwrap().iter().filter(|e| e["mountId"] == "m9" && e["dir"] == "up").map(|e| names::nfc(e["name"].as_str().unwrap())).collect();
        for k in keys(&got) { assert!(history.contains(&format!("Sorted/{k}")), "uploaded but not in the history: {k}: {history:?}"); }
        assert_eq!(got["2026-03-14/a.JPG"], std::fs::read(src.join("a.JPG")).unwrap()); assert!(home.join("Desktop/GDrive - Sorted.inetloc").exists());
        // 3) a selection goes to the same places, and only the selection
        std::fs::remove_dir_all(drive.join("Sorted")).unwrap();
        go(&id, Some(vec!["sub".into(), "raw.ARW".into()])); assert_eq!(keys(&tree(&drive.join("Sorted"))), ["R5/sub/b.jpg", "RAW/raw.ARW"]);
        // 4) move: uploaded files leave the Mac, everything else stays; a file already there stays too ("leave alone")
        std::fs::write(drive.join("Sorted/RAW/raw.ARW"), "older on the drive").unwrap();
        let mut t = load_templates().into_iter().find(|t| t["id"] == id.as_str()).unwrap(); t["transferMode"] = json!("move"); save(t.clone());
        let before = tree(&src); let r = go(&id, None); assert_eq!(r["ok"], true, "{r}");
        let (left, there) = (tree(&src), tree(&drive.join("Sorted"))); println!("left on the Mac after move: {:?}", keys(&left));
        assert_eq!(keys(&left), [".DS_Store", "GDrive - old.inetloc", "raw.ARW", "sub/b.jpg", "x.PSD"], "files the drive already had stay here");
        for (k, v) in &before { assert!(left.get(k) == Some(v) || there.values().any(|x| x == v), "{k} is neither here nor there"); }
        assert_eq!(there["RAW/raw.ARW"], b"older on the drive");
        // 5) two files for one place: refused before anything moves
        fill(); std::fs::create_dir_all(src.join("R5")).unwrap(); photo(&src.join("R5/q.jpg"), &plain, "2026:03:15 00:10:00", "Sony A7"); photo(&src.join("q.jpg"), &plain, "2026:03:15 00:10:00", "Canon R5");
        t["levels"] = json!([]); t["sort"] = json!({"rules": [{"match": [{"f": "camera", "v": "Canon R5"}], "levels": [[{"text": "R5"}]]}], "rest": []}); t["conflictMode"] = json!("overwrite"); save(t.clone());
        let before = (tree(&src), tree(&drive)); let e = plan(&s, &id, &None).err().unwrap(); println!("refused: {e}"); assert!(e.contains("same name")); assert_eq!(before, (tree(&src), tree(&drive)));
        // 6) cancel before the first run: nothing moves, no shortcut, and the next upload may start
        std::fs::remove_dir_all(src.join("R5")).unwrap();
        { let _b = Busy::take().unwrap(); assert!(Busy::take().is_err()); let j = plan(&s, &id, &None).unwrap(); upload_cancel(); let r = run_job(&j, &|_| {}); assert_eq!(r["cancelled"], true); assert_eq!(r["files"], 0); }
        assert_eq!(tree(&src).len(), before.0.len() - 1); assert!(Busy::take().is_ok());
        // 7) a drive that cannot take files: an error, and Move deletes nothing
        std::fs::write(drive.join("R5"), "a file where the folder should go").unwrap();
        let n = tree(&src); let r = go(&id, Some(vec!["q.jpg".into(), "none.jpg".into()])); println!("problem: {}", r["error"]); assert_eq!(r["ok"], false);
        assert_eq!(tree(&src).get("q.jpg"), n.get("q.jpg")); assert!(tree(&drive).contains_key("none.jpg"), "the other run still went through");
        // 8) a folder in the other spelling of ガ is found and reused
        let nfd = "カ\u{3099}イト\u{3099}"; std::fs::create_dir_all(drive.join("Kana").join(nfd)).unwrap();
        assert_eq!(same_folder("jmtest", "Kana/ガイド/x", &mut HashMap::new()).unwrap(), format!("Kana/{nfd}/x")); assert_eq!(same_folder("jmtest", "New/ガイド", &mut HashMap::new()).unwrap(), "New/ガイド");
        assert!(same_folder("nosuch", "ガ", &mut HashMap::new()).is_err(), "when the drive cannot be asked, do not guess");
        // 9) name parts: a used one cannot be deleted
        assert!(part_delete("session".into()).is_err()); let p = part_save(json!({"name": "Client", "from": "above", "bits": [{"rules": [{"k": "before", "c": "+"}]}]})).unwrap(); part_delete(p).unwrap(); assert_eq!(load_parts().len(), 1);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The same against Google itself, with five tiny files, only inside the project's test folder (remote gdrive-test, bench/).
    /// Google allows two folders of one name, so this is where doubles would show. Removes what it made.
    /// Run: JM_RCLONE=<rclone> JM_CONF=<project rclone.conf> cargo test e2e_google -- --ignored --nocapture
    #[test] #[ignore] fn e2e_google_no_double_folders() {
        let (rc, conf) = (std::env::var("JM_RCLONE").expect("set JM_RCLONE"), std::env::var("JM_CONF").expect("set JM_CONF"));
        let home = std::env::temp_dir().canonicalize().unwrap().join(format!("jm-google-{}", std::process::id())); std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("HOME", &home); crate::ensure_dirs();
        std::os::unix::fs::symlink(&rc, rclone()).unwrap(); let _ = std::fs::remove_file(rconf()); std::os::unix::fs::symlink(&conf, rconf()).unwrap();
        write_json(&data_dir().join("config/mounts.json"), &json!([{"id": "m9", "name": "Test", "dir": home.join("Mounts/Test"), "remote": "gdrive-test"}])).unwrap();
        let top = format!("jm-sort-{}", std::process::id()); let root = format!("gdrive-test:bench/{top}");
        let rc = |a: &[&str]| { let o = rclone_proc(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>()).output().unwrap(); (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string()) };
        let src = home.join("Pictures/ガイド"); std::fs::create_dir_all(&src).unwrap(); let s = src.to_string_lossy().to_string();
        for f in ["a.jpg", "b.jpg", "c.ARW", "d.pdf", "e.mp4"] { std::fs::write(src.join(f), f).unwrap(); }
        write_json(&tpl_file(), &json!([{"v": 2, "id": "g", "name": "G", "mountId": "m9", "levels": [[{"text": "bench"}], [{"text": top}], [{"part": "folder"}], [{"part": "kind"}]]}])).unwrap();
        assert!(rc(&["mkdir", &format!("{root}/カ\u{3099}イト\u{3099}")]).0); // the folder is already there, in the other spelling
        let go = || { let b = Busy::take().unwrap(); let j = plan(&s, "g", &None).unwrap(); let r = run_job(&j, &|_| {}); drop(b); r };
        let (one, two) = (go(), go()); let list: Vec<Value> = serde_json::from_str(&rc(&["lsjson", "-R", &root]).1).unwrap();
        let mut paths: Vec<String> = list.iter().map(|f| names::nfc(f["Path"].as_str().unwrap())).collect(); paths.sort(); println!("{paths:?}");
        let purged = rc(&["purge", &root]).0; let _ = std::fs::remove_dir_all(&home);
        assert_eq!((one["ok"].clone(), one["files"].as_u64()), (json!(true), Some(5)), "{one}"); assert_eq!((two["ok"].clone(), two["files"].as_u64()), (json!(true), Some(0)), "again: nothing new");
        assert_eq!(paths, ["ガイド", "ガイド/Document", "ガイド/Document/d.pdf", "ガイド/JPEG", "ガイド/JPEG/a.jpg", "ガイド/JPEG/b.jpg", "ガイド/RAW", "ガイド/RAW/c.ARW", "ガイド/Video", "ガイド/Video/e.mp4"]); assert!(purged);
    }
}
