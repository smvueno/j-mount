//! A drive's Finder sidebar favourite is hidden while the mount is off (user decision 2026-12-16, as Mountain Duck does).
//! Off, a favourite of a network drive cannot reach it: clicking it hangs or opens a "connect" dialog.
//! - J-MOUNT sees the favourite while the mount is on (its entry resolves to the mount's folder) and notes its id and
//!   the entry before it, in config/sidebar.json.
//! - The mount goes off (off switch, quit, Remove, an eject in Finder, anything): J-MOUNT removes that entry and keeps
//!   "hidden". The mount is on again: the favourite comes back after the same entry (else at the end).
//! - The user removed the favourite while the mount was on: J-MOUNT forgets it and never puts it back.
//! - The mount is renamed in J-MOUNT (its folder ~/Mounts/<name> changes when it next connects): the favourite follows.
//!   An entry still at the old folder is removed and the new folder added at the same place; a favourite remembered
//!   after the renamed drive's entry now sits after the new folder (else at the end).
//! - The mount is removed in J-MOUNT: an entry still showing is removed, then the mount is forgotten.
//! The list is read every 15 s and at once when a mount is switched or ejected; at start the same pass tidies up.
//! The macOS calls are in fav.m; only this file decides. Each call has a 10 s limit and only one runs at a time.
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::Duration;

/// What J-MOUNT knows about one mount's favourite. `dir`: the mount folder the entry was seen at (None: stored by an
/// older J-MOUNT; filled in at the next pass).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Rec { pub id: u32, pub before_path: Option<String>, pub before_name: Option<String>, pub dir: Option<String> }
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum State { None, Shown(Rec), Hidden(Rec) }
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Act { Nothing, Remove(u32), Add(Rec) }

/// The decision for one mount. `on`: the mount is mounted and not being switched off. `found`: the favourite entry
/// that resolves to the mount's folder right now (only possible while it is mounted). The new state is what to keep
/// if the action succeeds (see `after_remove` / `after_add`).
pub(crate) fn decide(state: &State, on: bool, found: Option<Rec>) -> (State, Act) {
    match (on, found, state) {
        (true, Some(r), _) => (State::Shown(r), Act::Nothing),
        (true, None, State::Shown(_)) => (State::None, Act::Nothing), // the user removed it while the drive was on
        (true, None, State::Hidden(r)) => (State::Shown(r.clone()), Act::Add(r.clone())),
        (true, None, State::None) => (State::None, Act::Nothing),
        (false, Some(r), _) => (State::Hidden(r.clone()), Act::Remove(r.id)),
        (false, None, State::Shown(r)) => (State::Hidden(r.clone()), Act::Remove(r.id)), // gone off unseen (eject, crash)
        (false, None, s) => (s.clone(), Act::Nothing),
    }
}
/// Removing: 0 removed, 1 not there (the user removed it, or it changed): forget; anything else: try again later.
pub(crate) fn after_remove(old: &State, new: State, rc: Option<i32>) -> State {
    match rc { Some(0) => new, Some(1) => State::None, _ => old.clone() }
}
/// Adding: the new entry's id (> 0) → shown with that id; refused or failed: stay hidden, try again later.
pub(crate) fn after_add(old: &State, rec: &Rec, rc: Option<i64>) -> State {
    match rc { Some(id) if id > 0 => State::Shown(Rec { id: id as u32, ..rec.clone() }), _ => old.clone() }
}
/// The entry that resolves to `dir`, and the one before it, from a list as fav.m gives it.
pub(crate) fn find_in(list: &[Value], dir: &str) -> Option<Rec> {
    let k = list.iter().position(|e| e["path"].as_str() == Some(dir))?;
    let before = k.checked_sub(1).map(|b| &list[b]);
    Some(Rec { id: list[k]["id"].as_u64()? as u32,
               before_path: before.and_then(|b| b["path"].as_str().map(String::from)),
               before_name: before.and_then(|b| b["name"].as_str().map(String::from)), dir: Some(dir.to_string()) })
}
fn last(p: &str) -> String { p.rsplit('/').next().unwrap_or("").to_string() }
fn rec_mut(s: &mut State) -> Option<&mut Rec> { match s { State::Shown(r) | State::Hidden(r) => Some(r), State::None => None } }

/// An entry that still points at a mount's old folder and has to go: (drive id, entry id, old folder).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stale { pub drive: String, pub fid: u32, pub old_dir: String }
/// Before the pass: bring the remembered folders up to date with `dirs` (drive id → its folder now; a mount missing
/// there was removed). A drive whose folder changed (renamed in J-MOUNT) or that is gone, while its favourite is shown,
/// keeps its state until the old entry is removed (see `after_stale`): it is returned and skipped by `decide` this time.
/// Every favourite that sat after the renamed drive's entry now sits after the new folder.
pub(crate) fn follow_dirs(all: &mut HashMap<String, State>, dirs: &HashMap<String, String>) -> Vec<Stale> {
    let (mut moved, mut stale) = (vec![], vec![]);
    for (id, s) in all.iter_mut() {
        let now = dirs.get(id);
        let shown = matches!(s, State::Shown(_));
        let Some(r) = rec_mut(s) else { continue };
        match (r.dir.clone(), now) {
            (None, Some(n)) => r.dir = Some(n.clone()),
            (Some(old), Some(n)) if &old != n => {
                moved.push((old.clone(), n.clone()));
                if shown { stale.push(Stale { drive: id.clone(), fid: r.id, old_dir: old }); } else { r.dir = Some(n.clone()); }
            }
            (Some(old), None) if shown => stale.push(Stale { drive: id.clone(), fid: r.id, old_dir: old }),
            _ => {}
        }
    }
    for s in all.values_mut() {
        let Some(r) = rec_mut(s) else { continue };
        for (old, new) in &moved {
            if r.before_path.as_deref() == Some(old.as_str()) { r.before_path = Some(new.clone()); r.before_name = Some(last(new)); }
        }
    }
    stale
}
/// After removing a stale entry (rc as for `jm_fav_remove`): removed → hidden at the new folder (put back there when
/// the mount is on) or, for a removed drive, forgotten; not there, or not ours any more → forgotten; failed → try later.
pub(crate) fn after_stale(old: &State, now_dir: Option<&str>, rc: Option<i32>) -> State {
    match (rc, old, now_dir) {
        (Some(0), State::Shown(r) | State::Hidden(r), Some(d)) => State::Hidden(Rec { dir: Some(d.to_string()), ..r.clone() }),
        (Some(0 | 1 | 2), _, _) => State::None,
        _ => old.clone(),
    }
}

fn to_json(s: &State) -> Value {
    let r = |kind: &str, r: &Rec| json!({"state": kind, "id": r.id, "beforePath": r.before_path, "beforeName": r.before_name, "dir": r.dir});
    match s { State::None => Value::Null, State::Shown(x) => r("shown", x), State::Hidden(x) => r("hidden", x) }
}
fn from_json(v: &Value) -> State {
    let rec = || Rec { id: v["id"].as_u64().unwrap_or(0) as u32, before_path: v["beforePath"].as_str().map(String::from),
                      before_name: v["beforeName"].as_str().map(String::from), dir: v["dir"].as_str().map(String::from) };
    match v["state"].as_str() { Some("shown") => State::Shown(rec()), Some("hidden") => State::Hidden(rec()), _ => State::None }
}
fn store() -> std::path::PathBuf { crate::data_dir().join("config/sidebar.json") }
fn load() -> HashMap<String, State> {
    let v = crate::read_json(&store()).unwrap_or(json!({}));
    v.as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), from_json(v))).collect()).unwrap_or_default()
}
fn save(all: &HashMap<String, State>) {
    let o: serde_json::Map<String, Value> = all.iter().filter(|(_, s)| **s != State::None).map(|(k, s)| (k.clone(), to_json(s))).collect();
    let _ = crate::write_json(&store(), &Value::Object(o));
}
fn log(msg: &str) {
    let p = crate::data_dir().join("logs/sidebar.log");
    if std::fs::metadata(&p).map(|m| m.len() > 200_000).unwrap_or(false) { let _ = std::fs::remove_file(&p); }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        use std::io::Write;
        let _ = writeln!(f, "{} {msg}", crate::now_secs());
    }
}

// ---------- the macOS calls (fav.m), each in its own thread with a time limit, one at a time ----------
#[cfg(target_os = "macos")]
mod sys {
    use std::ffi::{c_char, CStr, CString};
    extern "C" {
        fn jm_fav_list(names_json: *const c_char) -> *mut c_char;
        fn jm_fav_free(s: *mut c_char);
        fn jm_fav_remove(id: u32, name: *const c_char, path: *const c_char, alt: *const c_char) -> i32;
        fn jm_fav_add(path: *const c_char, after_path: *const c_char, after_name: *const c_char) -> i64;
    }
    fn c(s: &str) -> CString { CString::new(s.replace('\0', "")).unwrap_or_default() }
    pub fn list(names: &str) -> Option<String> {
        let n = c(names);
        unsafe { let p = jm_fav_list(n.as_ptr()); if p.is_null() { return None; } let s = CStr::from_ptr(p).to_string_lossy().into_owned(); jm_fav_free(p); Some(s) }
    }
    /// `alt`: the mount's new folder after a rename ("" none): the old entry may already resolve there.
    pub fn remove(id: u32, name: &str, path: &str, alt: &str) -> i32 {
        let (n, p, a) = (c(name), c(path), c(alt));
        unsafe { jm_fav_remove(id, n.as_ptr(), p.as_ptr(), if alt.is_empty() { std::ptr::null() } else { a.as_ptr() }) }
    }
    pub fn add(path: &str, after_path: &str, after_name: &str) -> i64 {
        let (p, a, n) = (c(path), c(after_path), c(after_name));
        unsafe { jm_fav_add(p.as_ptr(), if after_path.is_empty() { std::ptr::null() } else { a.as_ptr() }, if after_name.is_empty() { std::ptr::null() } else { n.as_ptr() }) }
    }
}
#[cfg(not(target_os = "macos"))]
mod sys {
    pub fn list(_: &str) -> Option<String> { None }
    pub fn remove(_: u32, _: &str, _: &str, _: &str) -> i32 { -1 }
    pub fn add(_: &str, _: &str, _: &str) -> i64 { -1 }
}
static BUSY: AtomicBool = AtomicBool::new(false);
/// Run `f` in its own thread; None when it takes over 10 s (it is left to finish; no other call starts until it has).
fn limited<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    if BUSY.swap(true, Ordering::SeqCst) { return None; }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || { let r = f(); BUSY.store(false, Ordering::SeqCst); let _ = tx.send(r); });
    rx.recv_timeout(Duration::from_secs(10)).ok()
}

static RUN: Mutex<()> = Mutex::new(());
/// One pass over all mounts (see the top of this file).
pub(crate) fn sync() {
    let _g = RUN.lock().unwrap_or_else(|e| e.into_inner());
    let drives = crate::load_all();
    let mut all = load();
    let table = std::process::Command::new("mount").output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    // only entries with these names are resolved: the mounts and the entries their favourites sat after
    let mut names: Vec<String> = drives.iter().filter_map(|m| m["dir"].as_str().and_then(|d| d.rsplit('/').next()).map(String::from)).collect();
    for s in all.values() { if let State::Shown(r) | State::Hidden(r) = s { if let Some(n) = &r.before_name { names.push(n.clone()); } } }
    let names = json!(names).to_string();
    let Some(Some(raw)) = limited(move || sys::list(&names)) else { log("could not read the Favorites list (no answer within 10 s)"); return };
    let mut list: Vec<Value> = serde_json::from_str(&raw).unwrap_or_default();
    let before = all.clone();
    // renamed or removed drives first: an entry at an old folder goes, neighbours follow the new folder
    let dirs: HashMap<String, String> = drives.iter().filter_map(|m| Some((m["id"].as_str()?.to_string(), m["dir"].as_str()?.to_string()))).collect();
    let stale = follow_dirs(&mut all, &dirs);
    let mut skip = std::collections::HashSet::new();
    for st in &stale {
        let now = dirs.get(&st.drive).cloned();
        let (fid, n, d, alt) = (st.fid, last(&st.old_dir), st.old_dir.clone(), now.clone().unwrap_or_default());
        let rc = limited(move || sys::remove(fid, &n, &d, &alt));
        let old = all.get(&st.drive).cloned().unwrap_or(State::None);
        let next = after_stale(&old, now.as_deref(), rc);
        log(&format!("{}: {} — favourite at {:?} (entry {fid}): {}", st.drive, if now.is_some() { "drive renamed" } else { "drive removed" }, st.old_dir,
                     match rc { Some(0) => "removed".into(), Some(1 | 2) => "not there any more, forgotten".into(), x => format!("not now ({x:?})") }));
        if next == old { skip.insert(st.drive.clone()); } // try again at the next pass; decide() would forget it meanwhile
        if rc == Some(0) { list.retain(|e| e["id"].as_u64() != Some(fid as u64)); } // (it may have resolved to the new folder)
        all.insert(st.drive.clone(), next);
    }
    for m in &drives {
        let (Some(id), Some(dir)) = (m["id"].as_str(), m["dir"].as_str()) else { continue };
        if skip.contains(id) { continue; }
        let run = |x: &str| crate::data_dir().join(format!("run/{id}.{x}")).exists();
        let on = crate::in_mount_table(&table, dir) && !run("stop") && !crate::ejected(id);
        let old = all.get(id).cloned().unwrap_or(State::None);
        let (new, act) = decide(&old, on, find_in(&list, dir));
        let name = last(dir);
        let next = match act {
            Act::Nothing => new,
            Act::Remove(fid) => {
                let (n, d) = (name.clone(), dir.to_string());
                let rc = limited(move || sys::remove(fid, &n, &d, ""));
                log(&format!("{id}: drive off, removing its favourite (entry {fid}): {}", match rc { Some(0) => "removed".into(), Some(1) => "not there any more, forgotten".into(), x => format!("not now ({x:?})") }));
                after_remove(&old, new, rc)
            }
            Act::Add(r) => {
                let (d, ap, an) = (dir.to_string(), r.before_path.clone().unwrap_or_default(), r.before_name.clone().unwrap_or_default());
                let rc = limited(move || sys::add(&d, &ap, &an));
                log(&format!("{id}: drive on, favourite back after {an:?}: {rc:?}", an = r.before_name));
                after_add(&old, &r, rc)
            }
        };
        if next != old { if next == State::None { log(&format!("{id}: favourite no longer remembered")); } all.insert(id.to_string(), next); }
    }
    // drives that no longer exist (Remove): forgotten, once an entry still showing is gone (above)
    all.retain(|k, s| dirs.contains_key(k) || skip.contains(k) && *s != State::None);
    all.retain(|_, s| *s != State::None);
    if all != before { save(&all); }
}

/// Is any favourite still showing that J-MOUNT put back or saw (Uninstall runs a second pass then)?
pub(crate) fn any_shown() -> bool { load().values().any(|s| matches!(s, State::Shown(_))) }

static KICK: Mutex<Option<mpsc::Sender<()>>> = Mutex::new(None);
/// Look at the Favorites list soon (a mount was switched, ejected or removed).
pub(crate) fn kick() { if let Some(tx) = KICK.lock().unwrap().as_ref() { let _ = tx.send(()); } }
/// The background pass: at start (the tidy-up), every 15 s, and after each kick.
pub(crate) fn start() {
    let (tx, rx) = mpsc::channel::<()>();
    *KICK.lock().unwrap() = Some(tx);
    std::thread::spawn(move || loop {
        sync();
        let _ = rx.recv_timeout(Duration::from_secs(15));
        while rx.try_recv().is_ok() {} // several kicks at once: one pass
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rec(id: u32) -> Rec { Rec { id, before_path: Some("/Users/x/Documents".into()), before_name: Some("Documents".into()), dir: None } }
    fn at(id: u32, dir: &str, before: Option<&str>) -> Rec {
        Rec { id, before_path: before.map(String::from), before_name: before.map(last), dir: Some(dir.into()) }
    }
    fn map(v: &[(&str, State)]) -> HashMap<String, State> { v.iter().map(|(k, s)| (k.to_string(), s.clone())).collect() }
    fn dirs(v: &[(&str, &str)]) -> HashMap<String, String> { v.iter().map(|(k, d)| (k.to_string(), d.to_string())).collect() }
    const A: &str = "/Users/x/Mounts/Share"; const A2: &str = "/Users/x/Mounts/Clients"; const B: &str = "/Users/x/Mounts/Photos";
    #[test] fn renamed_while_shown_the_old_entry_goes_and_the_new_folder_takes_its_place() {
        let mut all = map(&[("m2", State::Shown(at(7, A, Some("/Users/x/Documents")))), ("m3", State::Shown(at(9, B, Some(A))))]);
        let stale = follow_dirs(&mut all, &dirs(&[("m2", A2), ("m3", B)]));
        assert_eq!(stale, vec![Stale { drive: "m2".into(), fid: 7, old_dir: A.into() }]);
        assert_eq!(all["m2"], State::Shown(at(7, A, Some("/Users/x/Documents"))), "kept as it was until the old entry is gone");
        assert_eq!(all["m3"], State::Shown(at(9, B, Some(A2))), "the neighbour now sits after the new folder");
        // removed: hidden at the new folder, so the normal pass puts it back after Documents while the mount is on
        let h = after_stale(&all["m2"], Some(A2), Some(0));
        assert_eq!(h, State::Hidden(at(7, A2, Some("/Users/x/Documents"))));
        assert_eq!(decide(&h, true, None), (State::Shown(at(7, A2, Some("/Users/x/Documents"))), Act::Add(at(7, A2, Some("/Users/x/Documents")))));
        assert_eq!(decide(&h, false, None).1, Act::Nothing, "off: stays hidden, nothing at the old place");
        // not there or not ours any more: forgotten; failed or timed out: unchanged, tried again
        for rc in [Some(1), Some(2)] { assert_eq!(after_stale(&all["m2"], Some(A2), rc), State::None); }
        for rc in [Some(-1), Some(-2), None] { assert_eq!(after_stale(&all["m2"], Some(A2), rc), all["m2"]); }
        // nothing else moves: a second pass with the same folders finds nothing to do
        let mut again = map(&[("m2", h.clone()), ("m3", all["m3"].clone())]);
        assert!(follow_dirs(&mut again, &dirs(&[("m2", A2), ("m3", B)])).is_empty());
        assert_eq!(again, map(&[("m2", h), ("m3", all["m3"].clone())]));
    }
    #[test] fn renamed_while_hidden_only_the_folder_changes() {
        let mut all = map(&[("m2", State::Hidden(at(7, A, None))), ("m3", State::Hidden(at(9, B, Some(A)))), ("m4", State::Shown(at(5, "/Users/x/Mounts/X", Some("/Users/x/Documents"))))]);
        assert!(follow_dirs(&mut all, &dirs(&[("m2", A2), ("m3", B), ("m4", "/Users/x/Mounts/X")])).is_empty());
        assert_eq!(all["m2"], State::Hidden(at(7, A2, None)));
        assert_eq!(all["m3"], State::Hidden(at(9, B, Some(A2))));
        assert_eq!(all["m4"], State::Shown(at(5, "/Users/x/Mounts/X", Some("/Users/x/Documents"))), "an unrelated entry is untouched");
        // what jm_fav_add gets for the neighbour: the new folder and its name, so it finds the renamed drive's new entry
        let State::Hidden(r) = &all["m3"] else { panic!() };
        assert_eq!((r.before_path.as_deref(), r.before_name.as_deref()), (Some(A2), Some("Clients")));
    }
    #[test] fn a_record_from_an_older_jmount_gets_its_folder() {
        let mut all = map(&[("m2", State::Hidden(rec(7))), ("m3", State::Shown(rec(9)))]);
        assert!(follow_dirs(&mut all, &dirs(&[("m2", A), ("m3", B)])).is_empty());
        assert_eq!(all["m2"], State::Hidden(Rec { dir: Some(A.into()), ..rec(7) }));
        assert_eq!(all["m3"], State::Shown(Rec { dir: Some(B.into()), ..rec(9) }));
    }
    #[test] fn removed_drive_its_entry_goes_then_it_is_forgotten() {
        let mut all = map(&[("m2", State::Shown(at(7, A, None))), ("m3", State::Hidden(at(9, B, None)))]);
        let stale = follow_dirs(&mut all, &dirs(&[]));
        assert_eq!(stale, vec![Stale { drive: "m2".into(), fid: 7, old_dir: A.into() }], "a hidden one has no entry to remove");
        for rc in [Some(0), Some(1), Some(2)] { assert_eq!(after_stale(&all["m2"], None, rc), State::None); }
        assert_eq!(after_stale(&all["m2"], None, None), all["m2"], "no answer: tried again");
    }
    #[test] fn shown_while_on_hidden_while_off() {
        // on and in the list: remembered as shown (any earlier state)
        for s in [State::None, State::Shown(rec(1)), State::Hidden(rec(1))] { assert_eq!(decide(&s, true, Some(rec(7))), (State::Shown(rec(7)), Act::Nothing)); }
        // switched off while still mounted (found): removed, hidden
        assert_eq!(decide(&State::Shown(rec(7)), false, Some(rec(7))), (State::Hidden(rec(7)), Act::Remove(7)));
        assert_eq!(decide(&State::None, false, Some(rec(8))), (State::Hidden(rec(8)), Act::Remove(8)));
        // gone off unseen (Finder's Eject, a crash): the remembered entry is removed by its id
        assert_eq!(decide(&State::Shown(rec(7)), false, None), (State::Hidden(rec(7)), Act::Remove(7)));
        // on again: put back after the same entry
        assert_eq!(decide(&State::Hidden(rec(7)), true, None), (State::Shown(rec(7)), Act::Add(rec(7))));
        // off and hidden, or never a favourite: nothing
        assert_eq!(decide(&State::Hidden(rec(7)), false, None), (State::Hidden(rec(7)), Act::Nothing));
        assert_eq!(decide(&State::None, false, None), (State::None, Act::Nothing));
        assert_eq!(decide(&State::None, true, None), (State::None, Act::Nothing));
    }
    #[test] fn removed_by_the_user_while_on_is_forgotten() {
        assert_eq!(decide(&State::Shown(rec(7)), true, None), (State::None, Act::Nothing));
        // and nothing comes back later
        assert_eq!(decide(&State::None, false, None).1, Act::Nothing);
        assert_eq!(decide(&State::None, true, None).1, Act::Nothing);
    }
    #[test] fn results_of_the_calls() {
        let (old, new) = (State::Shown(rec(7)), State::Hidden(rec(7)));
        assert_eq!(after_remove(&old, new.clone(), Some(0)), new);
        assert_eq!(after_remove(&old, new.clone(), Some(1)), State::None, "not there: forget, never re-add");
        for rc in [Some(2), Some(-1), Some(-2), None] { assert_eq!(after_remove(&old, new.clone(), rc), old, "refused/failed/timed out: keep, try later"); }
        let h = State::Hidden(rec(7));
        assert_eq!(after_add(&h, &rec(7), Some(42)), State::Shown(rec(42)));
        for rc in [Some(0), Some(-1), Some(-2), None] { assert_eq!(after_add(&h, &rec(7), rc), h); }
    }
    #[test] fn finds_only_the_exact_folder() {
        let l = vec![json!({"id": 1, "name": "Documents", "path": "/Users/x/Documents"}), json!({"id": 2, "name": "Share 2", "path": "/Users/x/Mounts/Share 2"}),
                     json!({"id": 3, "name": "Share"}), json!({"id": 4, "name": "Share", "path": "/Users/x/Mounts/Share"})];
        assert_eq!(find_in(&l, "/Users/x/Mounts/Share"), Some(Rec { id: 4, before_path: None, before_name: Some("Share".into()), dir: Some("/Users/x/Mounts/Share".into()) }), "an entry that does not resolve is never taken");
        assert_eq!(find_in(&l, "/Users/x/Mounts/Share 2"), Some(Rec { id: 2, before_path: Some("/Users/x/Documents".into()), before_name: Some("Documents".into()), dir: Some("/Users/x/Mounts/Share 2".into()) }));
        assert_eq!(find_in(&l, "/Users/x/Mounts/Shar"), None);
        assert_eq!(find_in(&l[..1], "/Users/x/Documents").map(|r| r.before_name), Some(None));
    }
    /// Only reads. A test program is not signed, so macOS shows it 0 entries: this proves the call works, not the list.
    #[test] #[ignore] fn the_list_can_be_read() {
        let raw = limited(|| sys::list(r#"["Documents"]"#)).flatten().expect("list");
        let v: Vec<Value> = serde_json::from_str(&raw).expect("json");
        eprintln!("{} entries", v.len());
    }
    #[test] fn stored_state_round_trips() {
        for s in [State::Shown(rec(3)), State::Hidden(rec(4)), State::Hidden(Rec { id: 5, before_path: None, before_name: None, dir: None }), State::Shown(at(6, A, Some(B)))] { assert_eq!(from_json(&to_json(&s)), s); }
        assert_eq!(from_json(&Value::Null), State::None);
    }
}
