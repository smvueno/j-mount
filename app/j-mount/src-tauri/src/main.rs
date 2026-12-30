// J-MOUNT — menu-bar app for rclone mounts.
// Mount lifecycle (self-healing, folder lock, prewarm) is done by the tested scripts/supervise.sh;
// this app manages mounts, settings and shows live status from each rclone's rc API.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod fav;
mod aichan;
mod ask;
mod conn;
mod names;
mod safe;
mod secrets;
mod templates;
mod uploads;

use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, path::PathBuf, process::{Command, Stdio}, sync::Mutex, thread, time::{Duration, Instant}};
use tauri::{
    image::Image,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_positioner::{Position, WindowExt};

// ---------- paths & storage ----------
/// Code folder (this repo): scripts/, app/. Fixed at build time.
/// A file the app needs at run time: "scripts/…" (mount scripts, junk filter list) or "finder/…".
/// The installed app carries its own copies in Contents/Resources (build-app.sh puts them there), so it does not
/// depend on the source folder. A plain `cargo build` binary falls back to the repo it was built from.
fn res(rel: &str) -> PathBuf {
    if let Some(p) = std::env::current_exe().ok().and_then(|e| e.parent().and_then(|m| m.parent()).map(|c| c.join("Resources").join(rel))).filter(|p| p.exists()) { return p; }
    // only a development build knows the source folder; a release build must not carry this Mac's paths
    #[cfg(debug_assertions)]
    { let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
      return match rel.strip_prefix("finder/") { Some(f) => repo.join("app/j-mount/finder").join(f), None => repo.join(rel) }; }
    #[cfg(not(debug_assertions))]
    PathBuf::from("/nonexistent").join(rel)
}
fn home_dir() -> PathBuf { PathBuf::from(std::env::var("HOME").unwrap_or_default()) }
/// Runtime data, never in git: config, cache, logs, run, bin (rclone). Same path as DATA_DIR in scripts/env.sh.
fn data_dir() -> PathBuf { home_dir().join("Library/Application Support/j-mount") }
/// Drives mount directly in ~/Mounts/<Drive Name>.
fn mounts_dir() -> PathBuf { home_dir().join("Mounts") }
fn ensure_dirs() {
    for s in ["config", "cache", "logs", "run", "bin"] { let _ = std::fs::create_dir_all(data_dir().join(s)); }
    let _ = std::fs::create_dir_all(mounts_dir());
}
fn rclone() -> PathBuf { data_dir().join("bin/rclone") }
/// The scripts run rclone from the data folder: put the copy that travels inside the app there, on a new Mac and again
/// whenever an update of the app brings another one.
fn ensure_rclone() { install_copy(&res("bin/rclone"), &rclone()); }
/// Copy a program unless the same one is already there. Always through a new file and a rename: running drives keep
/// the old one.
fn install_copy(src: &std::path::Path, dst: &std::path::Path) {
    let Ok(new) = std::fs::read(src) else { return };
    if std::fs::metadata(dst).is_ok_and(|m| m.len() == new.len() as u64) && std::fs::read(dst).is_ok_and(|old| old == new) { return; }
    let tmp = dst.with_extension("new");
    let _ = std::fs::remove_file(&tmp);
    if std::fs::copy(src, &tmp).is_err() { let _ = std::fs::remove_file(&tmp); return; }
    let _ = Command::new("chmod").arg("755").arg(&tmp).status();
    let _ = Command::new("xattr").args(["-d", "com.apple.quarantine"]).arg(&tmp).output();
    let _ = std::fs::rename(&tmp, dst);
}
/// macOS runs a freshly downloaded app from a hidden read-only copy until it is moved with Finder. From there the
/// Finder menu cannot be registered and nothing would survive a restart, so ask for the move and stop.
fn stop_if_translocated() {
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    if !exe.contains("/AppTranslocation/") { return; }
    let _ = Command::new("osascript").args(["-e", "activate", "-e", "display dialog \"Please move J-MOUNT into the Applications folder first (drag it there in Finder), then open it again.\" with title \"J-MOUNT\" buttons {\"OK\"} default button 1"]).status();
    std::process::exit(0);
}
fn rconf() -> PathBuf { data_dir().join("config/rclone.conf") }
fn mounts_file() -> PathBuf { data_dir().join("config/mounts.json") }
fn app_file() -> PathBuf { data_dir().join("config/app.json") }

fn read_json(p: &PathBuf) -> Option<Value> { std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str(&s).ok()) }
fn write_json(p: &PathBuf, v: &Value) -> Result<(), String> {
    let _ = std::fs::create_dir_all(data_dir().join("config"));
    // what load_all() derives (service name, default caps) is never kept in mounts.json
    let out = match v.as_array() { Some(a) if *p == mounts_file() => json!(a.iter().map(conn::for_storage).collect::<Vec<_>>()), _ => v.clone() };
    // written next to the file and moved over it: a reader (another thread, the Finder menu) never sees a half-written
    // list, and a crash in the middle leaves the old file whole. The new file has the old one's mode from the start (oauth.json is 600).
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tmp = p.with_extension(format!("tmp{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let mode = std::fs::metadata(p).map(|m| m.permissions().mode() & 0o777).unwrap_or(0o666);
    let done = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)
        .and_then(|mut f| std::io::Write::write_all(&mut f, serde_json::to_string_pretty(&out).unwrap().as_bytes()))
        .and_then(|_| std::fs::rename(&tmp, p));
    if done.is_err() { let _ = std::fs::remove_file(&tmp); }
    done.map_err(|e| e.to_string())
}
/// A name that is safe as a folder or volume name ("/" and ":" are not allowed).
fn safe_name(s: &str) -> String { s.chars().map(|c| if c == '/' || c == ':' { '-' } else { c }).collect() }
fn default_settings() -> Value {
    json!({"cacheMaxGB": 20, "cacheMaxHours": 2, "minFreeGB": 50, "readOnly": false, "connectAtLogin": true, "requireVpn": false, "extraFlags": ""})
}
fn default_app() -> Value { json!({"launchAtLogin": false, "notifications": true, "bwLimitMB": 0, "vpnOnlyAll": false, "blockJunk": true, "keepMountsOnQuit": true, "aiAccess": "off", "aiApprovedPeople": [], "aiViewLinks": true, "aiLinksPerDay": 20}) }

/// All mounts with defaults filled in (settings, type, caps, service name), exactly as listed in mounts.json.
fn load_all() -> Vec<Value> {
    let mut list: Vec<Value> = read_json(&mounts_file()).and_then(|v| v.as_array().cloned()).unwrap_or_default();
    for m in list.iter_mut() {
        let mut set = default_settings();
        if let Some(o) = m["settings"].as_object() { for (k, v) in o { set[k] = v.clone(); } }
        m["settings"] = set;
        if m["rc_port"].is_null() { m["rc_port"] = json!(5571); }
        m["provider"] = json!(conn::provider(m));
        m["caps"] = conn::caps(m);
        m["service"] = json!(conn::service_name(conn::provider(m)));
    }
    list
}
fn find(id: &str) -> Option<Value> { load_all().into_iter().find(|m| m["id"] == id) }
fn app_settings() -> Value {
    let mut a = default_app();
    if let Some(o) = read_json(&app_file()).and_then(|v| v.as_object().cloned()) { for (k, v) in o { a[k] = v; } }
    a
}

// ---------- helpers ----------
fn rc(port: u64, cmd: &str) -> Option<Value> { rc_body(port, cmd, json!({}), 5000) }

/// While Finder opens many files rclone can answer vfs/stats slowly (it waits on file locks). That is not a problem,
/// so a failed call keeps the last known stats while the supervisor is alive, and only counts as an error after this long.
const RC_GRACE_SECS: u64 = 15;
static RC_STATE: Mutex<Option<HashMap<String, (Value, Option<Instant>)>>> = Mutex::new(None);
fn rc_state_clear(id: &str) { if let Some(m) = RC_STATE.lock().unwrap().as_mut() { m.remove(id); } }
/// Returns (stats, fresh). fresh = this very call answered. None = sustained failure or supervisor gone.
fn vfs_stats_sticky(id: &str, port: u64, sup: bool) -> (Option<Value>, bool) {
    let fresh = rc(port, "vfs/stats");
    let mut g = RC_STATE.lock().unwrap();
    let m = g.get_or_insert_with(HashMap::new);
    match fresh {
        Some(v) => { m.insert(id.into(), (v.clone(), None)); (Some(v), true) }
        None => {
            let e = m.entry(id.into()).or_insert((json!({}), None));
            let since = *e.1.get_or_insert_with(Instant::now);
            if sup && since.elapsed() < Duration::from_secs(RC_GRACE_SECS) { (Some(e.0.clone()), false) } else { (None, false) }
        }
    }
}
pub(crate) fn rc_body(port: u64, cmd: &str, body: Value, timeout_ms: u64) -> Option<Value> {
    // rc is password-protected (config/rc.secret, see scripts/env.sh)
    let sec = std::fs::read_to_string(data_dir().join("config/rc.secret")).unwrap_or_default();
    let b64 = { const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let i = format!("jm:{}", sec.trim()).into_bytes(); let mut o = String::new();
        for c in i.chunks(3) { let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            for k in 0..4 { if k <= c.len() { o.push(T[(n >> (18 - 6 * k) & 63) as usize] as char) } else { o.push('=') } } } o };
    ureq::post(&format!("http://127.0.0.1:{port}/{cmd}")).set("Authorization", &format!("Basic {b64}"))
        .timeout(Duration::from_millis(timeout_ms)).send_json(body).ok()?.into_json().ok()
}
fn supervisor_running(id: &str) -> bool {
    Command::new("pgrep").args(["-f", &format!("supervise.sh {id}$")]).stdout(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}
fn rclone_cmd(args: &[&str]) -> Result<String, String> { rclone_cmd_env(args, &[]) }
/// Same, with extra environment (for values that must not appear in the argument list).
fn rclone_cmd_env(args: &[&str], env: &[(&str, &str)]) -> Result<String, String> {
    let o = Command::new(rclone()).args(args).env("RCLONE_CONFIG", rconf()).envs(env.iter().copied()).output().map_err(|e| e.to_string())?;
    if o.status.success() { Ok(String::from_utf8_lossy(&o.stdout).to_string()) }
    else { Err(String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("rclone failed").to_string()) }
}
// Native notifications (show J-MOUNT's name + logo, not "Script Editor")
static APP: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();
// macOS holds back the banners of the front app. When J-MOUNT was brought to the front only by a link (no window open),
// hand focus back to the app that was in front before (src/focus.m); returns true when it did.
#[cfg(target_os = "macos")]
extern "C" { fn jm_yield_focus() -> i32; }
static NOTES: std::sync::OnceLock<std::sync::mpsc::Sender<(String, String)>> = std::sync::OnceLock::new();
/// Notes go out one by one, in order, from one thread: giving focus back waits for the main thread, and the caller may be
/// something the main thread waits for.
fn send_note(title: &str, msg: &str) {
    // only with a running app (APP is set): unit tests have no app and no main run loop
    let Some(a) = APP.get() else { return };
    let tx = NOTES.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<(String, String)>();
        let a = a.clone();
        thread::spawn(move || for (title, msg) in rx {
            // a J-MOUNT window that is open or still opening (Share, Upload …) keeps focus; only the panel doesn't count here
            #[cfg(target_os = "macos")]
            if !a.webview_windows().keys().any(|l| l != "popover") && unsafe { jm_yield_focus() } == 1 { thread::sleep(Duration::from_millis(150)); }
            show_note(&a, &title, &msg);
        });
        tx
    });
    let _ = tx.send((title.to_string(), msg.to_string()));
}
fn show_note(a: &AppHandle, title: &str, msg: &str) {
    use tauri_plugin_notification::NotificationExt;
    let _ = a.notification().builder().title(title).body(msg).show();
}
/// At once, on the caller's thread, without giving focus back: for the last note before J-MOUNT quits.
fn send_note_now(title: &str, msg: &str) { if let Some(a) = APP.get() { show_note(a, title, msg); } }
fn notify(title: &str, msg: &str) {
    if !app_settings()["notifications"].as_bool().unwrap_or(true) { return; }
    send_note(title, msg);
}
fn extra_flags(m: &Value) -> String {
    let s = &m["settings"];
    let mut f = format!("--vfs-cache-max-size {}G --vfs-cache-max-age {}h --vfs-cache-min-free-space {}G",
        s["cacheMaxGB"].as_f64().unwrap_or(20.0), s["cacheMaxHours"].as_f64().unwrap_or(2.0), s["minFreeGB"].as_f64().unwrap_or(50.0));
    if s["readOnly"].as_bool().unwrap_or(false) { f.push_str(" --read-only"); }
    let bw = app_settings()["bwLimitMB"].as_f64().unwrap_or(0.0);
    if bw > 0.0 { f.push_str(&format!(" --bwlimit {bw}M")); }
    let extra = s["extraFlags"].as_str().map(str::trim).unwrap_or("");
    if !extra.is_empty() { f.push(' '); f.push_str(extra); }
    // a service that does not report changes by itself: look at a folder again after a minute (unless the user chose a time)
    if !conn::caps(m)["poll"].as_bool().unwrap_or(false) && !extra.contains("--dir-cache-time") { f.push_str(" --dir-cache-time 1m"); }
    f
}

// ---------- VPN gate ----------
/// A full-tunnel VPN is active when the default route goes through a tunnel interface
/// (utun = WireGuard/Tailscale/most VPN apps/IKEv2, ipsec, ppp) or a macOS-configured VPN reports Connected.
fn vpn_active() -> bool {
    let r = Command::new("route").args(["-n", "get", "default"]).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    if r.lines().any(|l| { let l = l.trim(); l.starts_with("interface:") && ["utun", "ipsec", "ppp", "tun", "wg"].iter().any(|k| l.contains(k)) }) { return true; }
    Command::new("scutil").args(["--nc", "list"]).output().map(|o| String::from_utf8_lossy(&o.stdout).contains("(Connected)")).unwrap_or(false)
}
fn needs_vpn(m: &Value) -> bool { app_settings()["vpnOnlyAll"].as_bool().unwrap_or(false) || m["settings"]["requireVpn"].as_bool().unwrap_or(false) }
/// Mounts the user wants connected (switch on / connect at login). The loop starts/stops them per VPN state.
static WANT: Mutex<Option<HashSet<String>>> = Mutex::new(None);
fn want(id: &str, on: bool) { let mut g = WANT.lock().unwrap(); let s = g.get_or_insert_with(HashSet::new); if on { s.insert(id.into()); } else { s.remove(id); } }
/// Drives whose supervisor THIS app process started (not one left running by an older copy of the app).
static STARTED_HERE: Mutex<Option<HashSet<String>>> = Mutex::new(None);
fn started_here(id: &str) -> bool { STARTED_HERE.lock().unwrap().as_ref().map(|s| s.contains(id)).unwrap_or(false) }
#[derive(Debug, PartialEq)]
enum LanAction { Reconnect, Wait, TellUser }
/// What to do when a supervisor reports that macOS blocks rclone from the local network (run/<id>.lanblock).
/// Rules: never disconnect with files waiting to upload; if this app copy started the supervisor, reconnecting cannot
/// help (the permission itself is off), so tell the user; at most one reconnect per 15 min.
fn lan_block_action(started_here: bool, dirty: u64, last_try_secs_ago: Option<i64>) -> LanAction {
    if dirty > 0 { LanAction::Wait }
    else if started_here { LanAction::TellUser }
    else if last_try_secs_ago.map(|s| s < 900).unwrap_or(false) { LanAction::Wait }
    else { LanAction::Reconnect }
}
fn wanted(id: &str) -> bool { WANT.lock().unwrap().as_ref().map(|s| s.contains(id)).unwrap_or(false) }

// ---------- junk blocker ----------
/// OS clutter that must never reach the cloud. rclone filters can't stop writes through a mount, so J-MOUNT removes
/// these from the mount while they wait in the upload queue (write-back delay), i.e. before they are uploaded.
fn is_junk(path: &str) -> bool {
    let n = path.rsplit('/').next().unwrap_or(path);
    n == ".DS_Store" || n.starts_with("._") || n.eq_ignore_ascii_case("Thumbs.db") || n.eq_ignore_ascii_case("desktop.ini") || n == "Icon\r"
}
static JUNK_BLOCKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

// ---------- cache ----------
/// Seconds since 1970 for an rclone time stamp such as "2026-12-12T21:52:58.850776+09:00" (or ending in "Z").
fn parse_rfc3339(s: &str) -> Option<i64> {
    let n = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (n(0, 4)?, n(5, 7)?, n(8, 10)?, n(11, 13)?, n(14, 16)?, n(17, 19)?);
    let tz = s.get(19..)?.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let off = if tz == "Z" || tz.is_empty() { 0 } else {
        let sign = if tz.starts_with('-') { -1 } else { 1 };
        sign * (tz.get(1..3)?.parse::<i64>().ok()? * 3600 + tz.get(4..6)?.parse::<i64>().ok()? * 60) };
    let (y2, m2) = if mo <= 2 { (y - 1, mo + 9) } else { (y, mo - 3) };            // days since 1970 (civil calendar)
    let era = y2.div_euclid(400); let yoe = y2 - era * 400;
    let days = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * m2 + 2) / 5 + d - 1 - 719468;
    Some(days * 86400 + h * 3600 + mi * 60 + se - off)
}
/// One look at a mount's cache folder: (files that have NOT reached Google Drive yet, last time any uploaded file was used).
fn cache_meta(dir: &std::path::Path) -> (u64, i64) {
    let (mut dirty, mut newest) = (0u64, 0i64);
    let mut todo = vec![dir.join("vfsMeta")];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() { todo.push(p); continue; }
            let Some(v) = std::fs::read_to_string(&p).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { continue };
            if v["Dirty"] == true { dirty += 1; }
            else if let Some(t) = v["ATime"].as_str().and_then(parse_rfc3339) { newest = newest.max(t); }
        }
    }
    (dirty, newest)
}
/// Cached files that have NOT reached the mount yet, as paths inside the mount. Read here, not with `grep`: a grep that
/// cannot run, or a change in how rclone spaces its JSON, would look like "nothing is waiting" and let the cache be deleted.
/// A file that cannot be read as JSON but says it is waiting counts as waiting.
fn dirty_files(dir: &std::path::Path) -> Vec<String> {
    let meta = dir.join("vfsMeta");
    let (mut out, mut todo) = (vec![], vec![meta.clone()]);
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() { todo.push(p); continue; }
            let Ok(t) = std::fs::read_to_string(&p) else { continue };
            let waiting = match serde_json::from_str::<Value>(&t) { Ok(v) => v["Dirty"] == true, Err(_) => t.replace(' ', "").contains("\"Dirty\":true") };
            if waiting { out.push(p.strip_prefix(&meta).unwrap_or(&p).to_string_lossy().to_string()); }
        }
    }
    out.sort();
    out
}
static CACHE_INFO: Mutex<Option<HashMap<String, (Instant, (u64, u64, i64))>>> = Mutex::new(None);
/// (bytes on disk, files not uploaded yet, last use of an uploaded file). Looked up at most every 30 s per mount.
fn cache_info(id: &str) -> (u64, u64, i64) {
    if let Some((at, v)) = CACHE_INFO.lock().unwrap().get_or_insert_with(HashMap::new).get(id) { if at.elapsed() < Duration::from_secs(30) { return *v; } }
    let dir = data_dir().join(format!("cache/{id}"));
    let bytes = Command::new("du").args(["-sk", &dir.join("vfs").to_string_lossy()]).output().ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().next().and_then(|n| n.parse::<u64>().ok())).unwrap_or(0) * 1024;
    let (dirty, newest) = cache_meta(&dir);
    let v = (bytes, dirty, newest);
    CACHE_INFO.lock().unwrap().get_or_insert_with(HashMap::new).insert(id.to_string(), (Instant::now(), v));
    v
}
fn cache_forget(id: &str) { if let Some(m) = CACHE_INFO.lock().unwrap().as_mut() { m.remove(id); } }
/// Empty a mount's cache by hand. Refuses while any file has not reached Google Drive. A connected mount is disconnected
/// cleanly first and connected again afterwards: rclone cannot empty the cache of a mount that is in use.
#[tauri::command(async)]
fn clear_cache(id: String, notify: bool) -> Result<u64, String> {
    let r = clear_cache_now(&id);
    if notify { match &r {
        Ok(b) => notify_always("J-MOUNT", &format!("Cache cleared, {:.1} GB freed", *b as f64 / 1e9)),
        Err(e) => notify_always("J-MOUNT", e) } }
    r
}
/// Disconnect a mount if it is on and wait until its folder is free. Ok(true) when it was on.
fn stop_and_wait(id: &str, mdir: &str, then: &str) -> Result<bool, String> {
    let was_on = supervisor_running(id) || is_mounted(mdir);
    if was_on {
        disconnect_wait(id.to_string())?;
        for _ in 0..15 { if !is_mounted(mdir) { break; } thread::sleep(Duration::from_secs(1)); }
        if is_mounted(mdir) || supervisor_running(id) { return Err(format!("The mount did not disconnect. {then}")); }
    }
    Ok(was_on)
}
fn clear_cache_now(id: &str) -> Result<u64, String> {
    let m = find(id).ok_or("Unknown mount")?;
    let dir = data_dir().join(format!("cache/{id}"));
    let mdir = m["dir"].as_str().unwrap_or("").to_string();
    let service = m["service"].as_str().unwrap_or("Google Drive").to_string();
    let waiting = |n: u64| format!("{n} file(s) have not reached {service} yet. Let them finish uploading, then clear the cache.");
    let (dirty, _) = cache_meta(&dir);
    if dirty > 0 { return Err(waiting(dirty)); }
    let was_on = match stop_and_wait(id, &mdir, "The cache was not cleared.") {
        Ok(b) => b,
        // never leave the mount off because clearing failed (issue #8): connect it again once its supervisor has ended
        Err(e) => { reconnect_when_free(id); return Err(e); }
    };
    // look again: something may have been saved while the mount was disconnecting
    let (dirty, _) = cache_meta(&dir);
    let r = if dirty > 0 { Err(waiting(dirty)) } else {
        cache_forget(id);
        let bytes = cache_info(id).0;
        let _ = std::fs::remove_dir_all(dir.join("vfs")); let _ = std::fs::remove_dir_all(dir.join("vfsMeta"));
        cache_forget(id);
        Ok(bytes) };
    if was_on { toggle_mount(id.to_string(), true)?; }
    r
}

// ---------- status ----------
fn snapshot() -> Value {
    let table = Command::new("mount").output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let (mut ms, mut transfers, mut queued, mut finished) = (vec![], vec![], vec![], vec![]);
    let (mut t_up, mut t_q, mut t_err) = (0u64, 0u64, 0u64);
    for m in load_all() {
        let (id, name, dir) = (m["id"].as_str().unwrap_or(""), m["name"].as_str().unwrap_or(""), m["dir"].as_str().unwrap_or(""));
        let port = m["rc_port"].as_u64().unwrap_or(0);
        let mounted = in_mount_table(&table, dir);
        let sup = supervisor_running(id);
        if !mounted { rc_state_clear(id); }
        let (vfs, fresh) = if mounted { vfs_stats_sticky(id, port, sup) } else { (None, false) };
        let dc = vfs.as_ref().map(|v| v["diskCache"].clone()).unwrap_or(json!({}));
        let (up, q, err) = (dc["uploadsInProgress"].as_u64().unwrap_or(0), dc["uploadsQueued"].as_u64().unwrap_or(0), dc["erroredFiles"].as_u64().unwrap_or(0));
        let mut last_error = String::new();
        if let Some(cs) = if mounted && fresh { rc(port, "core/stats") } else { None } {
            last_error = cs["lastError"].as_str().unwrap_or("").to_string();
            for t in cs["transferring"].as_array().cloned().unwrap_or_default() {
                let d = if t["dstFs"].is_string() { "up" } else { "down" };
                SHOWN.lock().unwrap().get_or_insert_with(HashSet::new).insert(format!("{id}|{}", t["name"].as_str().unwrap_or("")));
                transfers.push(json!({"mountId": id, "mount": name, "name": t["name"], "pct": t["percentage"], "speed": t["speedAvg"],
                                      "eta": t["eta"], "size": t["size"], "bytes": t["bytes"], "dir": d}));
            }
        }
        if mounted && fresh { record_deletions(id, name, dir); }
        // after core/stats: whatever stopped moving since then is in this list
        if let Some(ct) = if mounted && fresh { rc(port, "core/transferred") } else { None } {
            finished.extend(record_finished(id, name, ct["transferred"].as_array().map(Vec::as_slice).unwrap_or(&[])));
        }
        if let Some(vq) = if mounted && fresh && (q + up) > 0 { rc(port, "vfs/queue") } else { None } {
            let block = app_settings()["blockJunk"].as_bool().unwrap_or(true);
            for it in vq["queue"].as_array().cloned().unwrap_or_default() {
                let n = it["name"].as_str().unwrap_or("");
                if block && is_junk(n) {
                    if std::fs::remove_file(PathBuf::from(dir).join(n)).is_ok() { JUNK_BLOCKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
                    continue;
                }
                if queued.len() >= 50 { continue; }
                if !it["uploading"].as_bool().unwrap_or(false) { queued.push(json!({"mount": name, "name": it["name"], "size": it["size"]})); }
            }
        }
        let offline = ["dial tcp", "no such host", "proxyconnect", "network is unreachable", "connection refused"].iter().any(|k| last_error.contains(k));
        // switched off and not gone yet: "disconnecting" until the supervisor has ended. Without it the panel showed the drive
        // as on ("connected", then "connecting" while rclone ended) for the seconds a disconnect takes.
        let stopping = (mounted || sup) && (data_dir().join(format!("run/{id}.stop")).exists() || ejected(id));
        let status = if stopping { "disconnecting" } else { match (mounted, vfs.is_some(), sup) {
            (true, true, _) if offline && (up + q) > 0 => "offline",
            (true, true, _) => "connected",
            (true, false, _) => "error",
            (false, _, true) => "connecting",
            _ if wanted(id) && needs_vpn(&m) => "vpn",
            _ => "disconnected",
        } };
        t_up += up; t_q += q; t_err += err;
        // cache: size always (also for a mount that is off); the timer only while rclone runs, because only then it cleans up
        let (c_bytes, c_dirty, c_used) = cache_info(id);
        let bytes = dc["bytesUsed"].as_u64().unwrap_or(c_bytes);
        let frees = if mounted && c_used > 0 { c_used + (m["settings"]["cacheMaxHours"].as_f64().unwrap_or(2.0) * 3600.0) as i64 + 60 } else { 0 };
        let compat = status == "connected" && compat_mode(&table, dir);
        ms.push(json!({"id": id, "name": name, "provider": m["provider"], "caps": m["caps"], "service": m["service"], "dir": dir, "status": status, "compat": compat,
                       "uploading": up, "queued": q, "errored": err, "cacheBytes": bytes, "cacheWaiting": c_dirty, "cacheFreesAt": frees, "lastError": last_error}));
    }
    json!({"junkBlocked": JUNK_BLOCKED.load(std::sync::atomic::Ordering::Relaxed), "vpn": vpn_active(), "mounts": ms, "transfers": transfers, "finished": finished, "queued": queued, "totals": {"uploading": t_up, "queued": t_q, "errored": t_err}})
}

// ---------- history ----------
fn history_file() -> PathBuf { data_dir().join("config/history.jsonl") }
fn append_history(e: &Value) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(history_file()) { let _ = writeln!(f, "{e}"); }
}
fn now_secs() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) }

// A drive's history comes from rclone's own list of finished transfers (core/transferred, the last 100), not from what
// we happen to see moving: we look every 2 s and most saves are done sooner than that.
static SEEN: Mutex<Option<HashSet<String>>> = Mutex::new(None); // written already
static SHOWN: Mutex<Option<HashSet<String>>> = Mutex::new(None); // seen moving, "id|name"

/// The lines already in the history file, so that a restart of the app writes none twice. Lines without rclone's
/// finishing time ("end", written by older versions) are known by the second they were written.
fn seen_from(history: &str) -> HashSet<String> {
    history.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|e| e["dir"] != "del").map(|e| {
        let (id, name) = (e["mountId"].as_str().unwrap_or(""), e["name"].as_str().unwrap_or(""));
        match e["end"].as_str() { Some(end) => format!("{id}|{name}|{end}"), None => format!("{id}|{name}|@{}", e["ts"]) }
    }).collect()
}
// ---------- history: deletions ----------
// rclone keeps no list of deletions. Ours notes each one in run/<id>.deleted (patches/rclone-new), we move them over.

/// Files apps make and remove again while saving: nobody deleted anything.
fn is_temp(path: &str) -> bool {
    path.split('/').any(|n| n == "TemporaryItems" || n == ".TemporaryItems" || n.starts_with("(A Document Being Saved") || n.starts_with(".dat.nosync")
        || n.starts_with("~$") || n.starts_with(".nfs.") || n.contains(".sb-") || n.ends_with(".tmp")
        // Photoshop: "<name>_tmp1374619496"
        || n.rsplit_once("_tmp").is_some_and(|(_, d)| d.len() >= 6 && d.bytes().all(|b| b.is_ascii_digit())))
}
/// The history lines for what was noted. A deleted folder is one line with the number of files that were in it.
/// `still_there` says whether something exists on the mount again: then it was replaced, not deleted.
fn deletion_lines(id: &str, mount: &str, noted: &str, still_there: impl Fn(&str) -> bool) -> Vec<Value> {
    let all: Vec<Value> = noted.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|e| e["name"].as_str().is_some_and(|n| !n.is_empty() && !is_temp(n) && !is_junk(n))).collect();
    let name = |e: &Value| e["name"].as_str().unwrap_or("").to_string();
    let folders: HashSet<String> = all.iter().filter(|e| e["dir"] == true).map(name).collect();
    // the outermost deleted folder something was in, if any
    let folder_of = |n: &str| n.match_indices('/').map(|(i, _)| &n[..i]).find(|p| folders.contains(*p)).map(String::from);
    let mut inside: HashMap<String, (u64, u64)> = HashMap::new();
    for e in &all {
        let Some(f) = folder_of(&name(e)) else { continue };
        let sum = inside.entry(f).or_default();
        if e["dir"] != true { sum.0 += 1; sum.1 += e["size"].as_u64().unwrap_or(0); }
    }
    all.iter().filter(|e| folder_of(&name(e)).is_none() && !still_there(&name(e))).map(|e| {
        let mut line = json!({"ts": e["ts"], "mountId": id, "mount": mount, "name": e["name"], "size": e["size"], "dir": "del"});
        if e["dir"] == true {
            let (files, size) = inside.get(&name(e)).copied().unwrap_or_default();
            line["folder"] = json!(true); line["files"] = json!(files); line["size"] = json!(size);
        }
        line
    }).collect()
}
fn deletion_files(id: &str) -> [PathBuf; 2] { [data_dir().join(format!("run/{id}.deleted")), data_dir().join(format!("run/{id}.deleted-reading"))] }
/// Move what was noted into the history once nothing more has been deleted for a few seconds, so that a folder that is
/// being deleted arrives whole.
fn record_deletions(id: &str, mount: &str, dir: &str) {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap();
    let [noted, taken] = deletion_files(id);
    if !taken.exists() {
        let quiet = std::fs::metadata(&noted).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e >= Duration::from_secs(5));
        if !quiet || std::fs::rename(&noted, &taken).is_err() { return; }
    }
    let text = std::fs::read_to_string(&taken).unwrap_or_default();
    for e in deletion_lines(id, mount, &text, |n| PathBuf::from(dir).join(n).symlink_metadata().is_ok()) { append_history(&e); }
    let _ = std::fs::remove_file(&taken);
}

/// Which of one mount's finished transfers are new history lines, oldest first.
fn newly_finished(id: &str, mount: &str, done: &[Value], shown: &HashSet<String>, seen: &mut HashSet<String>) -> Vec<Value> {
    let mut out = vec![];
    for t in done {
        let (name, end) = (t["name"].as_str().unwrap_or(""), t["completed_at"].as_str().unwrap_or(""));
        let Some(ts) = parse_rfc3339(end) else { continue };
        let failed = t["error"].as_str().is_some_and(|e| !e.is_empty());
        let other = t["checked"] == true || t["what"].as_str().is_some_and(|w| w != "transferring");
        if name.is_empty() || is_junk(name) || failed || other { continue; }
        let up = t["dstFs"].is_string();
        // a look at the start of a file (Finder drawing its icon) is not a download, unless it took long enough to be seen
        if !up && t["bytes"].as_u64() < t["size"].as_u64() && !shown.contains(&format!("{id}|{name}")) { continue; }
        let written_before = (0..=5).any(|d| seen.contains(&format!("{id}|{name}|@{}", ts + d)));
        if written_before || !seen.insert(format!("{id}|{name}|{end}")) { continue; }
        out.push(json!({"ts": ts, "end": end, "mountId": id, "mount": mount, "name": name, "size": t["size"], "dir": if up { "up" } else { "down" }}));
    }
    out.sort_by_key(|e| (e["ts"].as_i64(), e["end"].as_str().map(String::from)));
    out
}
/// Write what is new to the history and hand it back for the "done" rows.
fn record_finished(id: &str, mount: &str, done: &[Value]) -> Vec<Value> {
    let mut seen = SEEN.lock().unwrap();
    let seen = seen.get_or_insert_with(|| seen_from(&std::fs::read_to_string(history_file()).unwrap_or_default()));
    let shown = SHOWN.lock().unwrap();
    let new = newly_finished(id, mount, done, shown.as_ref().unwrap_or(&HashSet::new()), seen);
    for e in &new { append_history(e); }
    new
}
#[tauri::command]
fn get_history(limit: usize) -> Value {
    let txt = std::fs::read_to_string(history_file()).unwrap_or_default();
    let mut v: Vec<Value> = txt.lines().rev().take(limit.max(1)).filter_map(|l| serde_json::from_str(l).ok()).collect();
    v.sort_by_key(|e| std::cmp::Reverse(e["ts"].as_i64()));
    let mounts = load_all();
    for e in v.iter_mut() {
        let m = mounts.iter().find(|m| m["id"] == e["mountId"]);
        e["mountDir"] = m.map(|m| m["dir"].clone()).unwrap_or(Value::Null);
    }
    json!(v)
}
/// Reveal a synced file in Finder; if it no longer exists, open the nearest existing parent folder.
#[tauri::command]
fn reveal(mount_dir: String, name: String) -> Result<String, String> {
    let table = Command::new("mount").output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    if !in_mount_table(&table, &mount_dir) { return Err("This mount is disconnected. Connect it to open the file.".into()); }
    let full = PathBuf::from(&mount_dir).join(&name);
    if full.exists() { let _ = Command::new("open").arg("-R").arg(&full).spawn(); return Ok("file".into()); }
    let mut p = full.parent().map(|p| p.to_path_buf());
    while let Some(d) = p { if d.exists() { let _ = Command::new("open").arg(&d).spawn(); return Ok("folder".into()); } p = d.parent().map(|x| x.to_path_buf()); }
    Err("Location not found".into())
}
#[tauri::command]
fn clear_history() -> Result<(), String> {
    for m in load_all() {
        let _ = rc(m["rc_port"].as_u64().unwrap_or(0), "core/stats-reset"); // or a restart would bring them back
        for f in deletion_files(m["id"].as_str().unwrap_or("")) { let _ = std::fs::remove_file(f); }
    }
    std::fs::write(history_file(), b"").map_err(|e| e.to_string())
}

// finished transfers stay visible at 100% for a few seconds
static RECENT: Mutex<Vec<(Instant, Value)>> = Mutex::new(Vec::new());
fn with_recent(mut s: Value) -> Value {
    let mut recent = RECENT.lock().unwrap();
    // (what finished while the app was closed goes into the history only, not up as "just done")
    for t in s["finished"].as_array().cloned().unwrap_or_default().into_iter().filter(|t| now_secs() - t["ts"].as_i64().unwrap_or(0) < 10) {
        let mut d = t; d["pct"] = json!(100); d["done"] = json!(true);
        recent.push((Instant::now(), d));
    }
    recent.retain(|(t, _)| t.elapsed() < Duration::from_secs(4));
    s["recent"] = json!(recent.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>());
    s["keepOnQuit"] = json!(keep_mounts_on_quit());
    s
}

// ---------- commands: mounts ----------
#[tauri::command] fn get_state() -> Value { with_recent(snapshot()) }

#[tauri::command]
fn toggle_mount(id: String, on: bool) -> Result<(), String> {
    let stop = data_dir().join(format!("run/{id}.stop"));
    want(&id, on);
    fav::kick(); // the drive's sidebar favourite is hidden while it is off (fav.rs)
    if !on {
        std::fs::write(&stop, b"").map_err(|e| e.to_string())?; // graceful; pending uploads stay safe in cache
        // No supervisor to read the stop file (it ended or was killed while rclone kept the mount mounted): without this
        // the switch did nothing. The script disconnects what is left (supervise.sh <id> stop).
        if !supervisor_running(&id) { if let Some(m) = find(&id) { let _ = supervisor_cmd(&id, &m, true).spawn().map(|mut ch| { thread::spawn(move || { let _ = ch.wait(); }); }); } }
        return Ok(());
    }
    let m = find(&id).ok_or("Unknown mount")?;
    // switched on again while it is still disconnecting: let the disconnect finish, then connect (removing the stop file
    // now would leave the old supervisor ending anyway, and the mount off)
    if stop.exists() && supervisor_running(&id) { reconnect_when_free(&id); return Ok(()); }
    if needs_vpn(&m) && !vpn_active() { return Ok(()); } // the loop connects it when the VPN comes up
    start_mount(&id, &m)
}

/// Give the child its own session, so it is not taken down together with J-MOUNT when the app is killed,
/// crashes or is replaced by an update. Drives are only disconnected on purpose (stop file).
fn detach(c: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // setsid is async-signal-safe: allowed between fork and exec
        unsafe { c.pre_exec(|| { libc::setsid(); Ok(()) }); }
    }
    #[cfg(not(unix))]
    let _ = c;
}
/// When this Mac started, in seconds since 1970 ("" if unknown).
fn boot_time() -> String {
    let mut tv = libc::timeval { tv_sec: 0, tv_usec: 0 };
    let mut len = std::mem::size_of::<libc::timeval>();
    let ok = unsafe { libc::sysctlbyname(c"kern.boottime".as_ptr(), &mut tv as *mut _ as *mut libc::c_void, &mut len, std::ptr::null_mut(), 0) } == 0;
    if ok && tv.tv_sec > 0 { tv.tv_sec.to_string() } else { String::new() }
}
/// Was drive `id` ejected in Finder (= switched off by the user) during this boot? supervise.sh writes the boot time
/// into run/<id>.ejected. A mark from an earlier boot is no eject (macOS unmounts the mounts at logout or restart before
/// their supervisors end): it is removed, so the mount connects at login as before.
fn ejected_in(run: &std::path::Path, id: &str, boot: &str) -> bool {
    let p = run.join(format!("{id}.ejected"));
    match std::fs::read_to_string(&p) {
        Ok(c) if !boot.is_empty() && c.trim() == boot => true,
        Ok(_) => { let _ = std::fs::remove_file(&p); false }
        Err(_) => false,
    }
}
pub(crate) fn ejected(id: &str) -> bool { ejected_in(&data_dir().join("run"), id, &boot_time()) }
fn keep_mounts_on_quit() -> bool { app_settings()["keepMountsOnQuit"].as_bool().unwrap_or(true) }
/// Ask every connected mount to disconnect cleanly and wait until they are gone (pending uploads stay in the cache).
fn disconnect_all(max_secs: u64) -> bool {
    let ids: Vec<String> = load_all().iter().filter_map(|m| m["id"].as_str().map(String::from)).filter(|id| supervisor_running(id)).collect();
    for id in &ids { want(id, false); let _ = std::fs::write(data_dir().join(format!("run/{id}.stop")), b""); }
    for _ in 0..max_secs * 2 {
        if !ids.iter().any(|id| supervisor_running(id)) { return true; }
        thread::sleep(Duration::from_millis(500));
    }
    false
}

fn start_mount(id: &str, m: &Value) -> Result<(), String> {
    // folder should carry the mount's name (Finder shows it); rename an old/renamed one while it is not mounted
    let mut m = m.clone();
    if id != "A" {
        let old = PathBuf::from(m["dir"].as_str().unwrap_or(""));
        let name = safe_name(m["name"].as_str().unwrap_or("Mount"));
        let new = old.with_file_name(&name);
        let mounted = Command::new("mount").output().map(|o| in_mount_table(&String::from_utf8_lossy(&o.stdout), &old.to_string_lossy())).unwrap_or(true);
        let empty = std::fs::read_dir(&old).map(|mut d| d.next().is_none()).unwrap_or(false);
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)); // mount-point lock blocks rename
        if old != new && !mounted && empty && !new.exists() && std::fs::rename(&old, &new).is_ok() {
            let mut all = load_all();
            for x in all.iter_mut() { if x["id"] == id { x["dir"] = json!(new.to_string_lossy()); } }
            let _ = write_json(&mounts_file(), &json!(all));
            m["dir"] = json!(new.to_string_lossy());
        }
    }
    let m = &m;
    let _ = std::fs::remove_file(data_dir().join(format!("run/{id}.stop")));
    let _ = std::fs::remove_file(data_dir().join(format!("run/{id}.ejected"))); // switched on again after an eject
    if supervisor_running(id) { return Ok(()); }
    if safe::state() == "locked" { return Err("The Keychain entry is missing, so the saved sign-ins cannot be opened.".into()); }
    supervisor_cmd(id, m, false).spawn().map(|mut ch| { STARTED_HERE.lock().unwrap().get_or_insert_with(HashSet::new).insert(id.to_string()); thread::spawn(move || { let _ = ch.wait(); }); }).map_err(|e| e.to_string())
}

/// The supervisor for mount `id`, detached from the app. `stop`: only disconnect what is left of the mount, then end.
fn supervisor_cmd(id: &str, m: &Value, stop: bool) -> Command {
    let mut c = Command::new("bash");
    c.arg(res("scripts/supervise.sh")).arg(id).current_dir(data_dir()).env("EXTRA_FLAGS", extra_flags(m))
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if stop { c.arg("stop"); }
    detach(&mut c);
    if id != "A" {
        c.env("MOUNT_DIR", m["dir"].as_str().unwrap_or("")).env("RC_PORT", m["rc_port"].to_string())
         .env("REMOTE_NAME", m["remote"].as_str().unwrap_or("")).env("MOUNT_TYPE", "nfs")
         .env("EXPECTED_ROOT_FOLDER_ID", m["rootFolderId"].as_str().unwrap_or("")).env("PROVIDER", conn::provider(m));
        // other services: the mount's own name on the desktop, and no warm-up (a big server tree can take very long)
        if conn::provider(m) != "drive" { c.env("VOLNAME", safe_name(m["name"].as_str().unwrap_or("Drive"))).env("PREWARM", "0"); }
    }
    c
}

#[tauri::command] fn get_mount(id: String) -> Value { find(&id).unwrap_or(Value::Null) }

#[tauri::command]
fn save_mount(id: String, name: String, settings: Value) -> Result<(), String> {
    let mut all = load_all();
    for m in all.iter_mut() { if m["id"] == id.as_str() { m["name"] = json!(name); m["settings"] = settings.clone(); } }
    write_json(&mounts_file(), &json!(all))
}

/// The order the user dragged the mounts into. Only the order changes: every entry is kept as it is, an id that is not
/// in `ids` (a mount added meanwhile) keeps its place after the ones that are, an unknown id is ignored.
#[tauri::command]
fn order_mounts(ids: Vec<String>) -> Result<(), String> {
    let all = load_all();
    let pos = |m: &Value| ids.iter().position(|i| m["id"] == i.as_str()).unwrap_or(usize::MAX);
    let mut keyed: Vec<(usize, usize, Value)> = all.into_iter().enumerate().map(|(n, m)| (pos(&m), n, m)).collect();
    keyed.sort_by_key(|(p, n, _)| (*p, *n));
    write_json(&mounts_file(), &json!(keyed.into_iter().map(|(_, _, m)| m).collect::<Vec<_>>()))
}

/// Everything that decides whether removing a mount is safe. Removal NEVER touches the cloud:
/// it only edits J-MOUNT's list, removes the EMPTY local mount folder, the local cache and the saved login.
fn remove_check_inner(id: &str) -> Result<Value, String> {
    let m = find(id).ok_or("Unknown mount")?;
    let dir = m["dir"].as_str().unwrap_or("").to_string();
    let table = Command::new("mount").output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let mounted = in_mount_table(&table, &dir);
    let running = supervisor_running(id);
    let (mut up, mut q) = (0u64, 0u64);
    if mounted { if let Some(v) = rc(m["rc_port"].as_u64().unwrap_or(0), "vfs/stats") { up = v["diskCache"]["uploadsInProgress"].as_u64().unwrap_or(0); q = v["diskCache"]["uploadsQueued"].as_u64().unwrap_or(0); } }
    // files never uploaded (dirty) in the local cache
    let dirty = dirty_files(&data_dir().join(format!("cache/{id}")));
    // files written into the folder while it was NOT mounted (exist only on this Mac)
    let orphans = if mounted { 0 } else { std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0) };
    let cache_bytes = Command::new("du").args(["-sk", &data_dir().join(format!("cache/{id}")).to_string_lossy()]).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().next().unwrap_or("0").parse::<u64>().unwrap_or(0) * 1024).unwrap_or(0);
    let remote = m["remote"].as_str().unwrap_or("").to_string();
    let shared_login = load_all().iter().filter(|x| x["remote"] == remote.as_str()).count() > 1;
    Ok(json!({"id": id, "name": m["name"], "dir": dir, "connected": mounted || running, "uploading": up, "queued": q,
              "dirty": dirty.len(), "dirtyFiles": dirty.into_iter().take(10).collect::<Vec<_>>(), "orphans": orphans,
              "cacheBytes": cache_bytes, "sharedLogin": shared_login, "isTest": id == "A"}))
}
#[tauri::command] fn remove_check(id: String) -> Result<Value, String> { remove_check_inner(&id) }

#[tauri::command]
fn remove_mount(id: String, confirm: String) -> Result<(), String> {
    if confirm != "DELETE" { return Err("Type DELETE to confirm.".into()); }
    if id == "A" { return Err("The test mount can't be removed.".into()); }
    // re-check everything here (never trust the window's last state)
    let c = remove_check_inner(&id)?;
    if c["connected"].as_bool().unwrap_or(true) { return Err("Disconnect the mount first.".into()); }
    if c["uploading"].as_u64().unwrap_or(0) + c["queued"].as_u64().unwrap_or(0) > 0 || c["dirty"].as_u64().unwrap_or(0) > 0 {
        return Err("Some files haven't been uploaded yet. Connect the mount and let them finish first.".into());
    }
    if c["orphans"].as_u64().unwrap_or(0) > 0 { return Err("The mount's folder contains files that exist only on this Mac. Move them somewhere safe first.".into()); }
    let m = find(&id).ok_or("Unknown mount")?;
    let dir = PathBuf::from(m["dir"].as_str().unwrap_or(""));
    // 1) forget the mount in J-MOUNT
    let all: Vec<Value> = load_all().into_iter().filter(|x| x["id"] != id.as_str()).collect();
    write_json(&mounts_file(), &json!(all))?;
    // 2) remove the EMPTY local mount folder (remove_dir refuses non-empty folders — never recursive)
    { use std::os::unix::fs::PermissionsExt; let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)); }
    let _ = std::fs::remove_dir(&dir);
    // 3) delete the LOCAL cache (only reached when nothing is pending upload)
    let _ = std::fs::remove_dir_all(data_dir().join(format!("cache/{id}")));
    for f in deletion_files(&id) { let _ = std::fs::remove_file(f); } // a later drive may get the same id
    // 4) remove the saved login unless another mount still uses it (local config only — not the Google account)
    if let Some(r) = m["remote"].as_str() { if r.starts_with("jm-") && !all.iter().any(|x| x["remote"] == r) { conn::forget_remote(r); } }
    fav::kick(); // forgets its sidebar favourite
    Ok(())
}

/// Connect mount `id` again as soon as its old supervisor has ended (at most 5 min), unless the user switched it off.
fn reconnect_when_free(id: &str) {
    let id = id.to_string();
    want(&id, true);
    thread::spawn(move || {
        for _ in 0..300 { if !supervisor_running(&id) { break; } thread::sleep(Duration::from_secs(1)); }
        if wanted(&id) { if let Some(m) = find(&id) { let _ = start_mount(&id, &m); } }
    });
}
#[tauri::command]
fn disconnect_wait(id: String) -> Result<(), String> {
    toggle_mount(id.clone(), false)?;
    // A disconnect always ends now (supervise.sh: every step has a time limit, worst case about 2 min for a frozen drive)
    for _ in 0..150 { if !supervisor_running(&id) { return Ok(()); } thread::sleep(Duration::from_secs(1)); }
    Err("Still disconnecting — uploads may still be finishing.".into())
}

// ---------- commands: app settings ----------
#[tauri::command]
fn get_app(app: AppHandle) -> Value {
    let mut a = app_settings();
    a["launchAtLogin"] = json!(app.autolaunch().is_enabled().unwrap_or(false));
    a["rcloneVersion"] = json!(rclone_cmd(&["version"]).ok().and_then(|s| s.lines().next().map(|l| l.to_string())).unwrap_or_default());
    a["cacheDir"] = json!(data_dir().join("cache").to_string_lossy());
    a["cacheSize"] = json!(Command::new("du").args(["-sh", &data_dir().join("cache").to_string_lossy()]).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().next().unwrap_or("").to_string()).unwrap_or_default());
    a["logsDir"] = json!(data_dir().join("logs").to_string_lossy());
    a["aiAccess"] = json!(aichan::level_of(&a["aiAccess"]).name());
    a["junkProtection"] = json!(Command::new("defaults").args(["read", "com.apple.desktopservices", "DSDontWriteNetworkStores"]).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "1").unwrap_or(false));
    a
}

#[tauri::command]
fn save_app(app: AppHandle, settings: Value) -> Result<(), String> {
    let al = app.autolaunch();
    if settings["launchAtLogin"].as_bool().unwrap_or(false) { al.enable().map_err(|e| e.to_string())?; } else { let _ = al.disable(); }
    write_json(&app_file(), &merge_app(app_settings(), &settings))?;
    aichan::apply(); // AI access follows its switch at once (socket made or removed)
    Ok(())
}
/// Settings saved from a window only carry that window's fields: lay them over what is stored, so state the
/// window does not know about (setupDone, setupRev, wantFinderExt…) survives. Display-only fields are never stored.
fn merge_app(mut stored: Value, incoming: &Value) -> Value {
    if let Some(o) = incoming.as_object() {
        for (k, v) in o { if !["rcloneVersion", "cacheDir", "cacheSize", "logsDir", "junkProtection"].contains(&k.as_str()) { stored[k] = v.clone(); } }
    }
    stored
}

// ---------- commands: add-mount wizard (Google Drive) ----------
fn oauth_file() -> PathBuf { data_dir().join("config/oauth.json") }
/// Google sign-in key (OAuth client) typed in at setup on this Mac. Stored mode 600, never sent to the UI.
#[tauri::command]
fn save_google_key(client_id: String, client_secret: String) -> Result<(), String> {
    let (id, sec) = (google_client_id(&client_id)?, client_secret.trim().to_string());
    if sec.is_empty() { return Err("Enter the client secret too.".into()); }
    // private from the first byte: write_json keeps the mode of the file it replaces
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::create_dir_all(data_dir().join("config"));
    let _ = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(oauth_file());
    write_json(&oauth_file(), &json!({"clientId": id, "clientSecret": sec}))?;
    let _ = Command::new("chmod").arg("600").arg(oauth_file()).status();
    Ok(())
}
/// The client ID as it is kept, or why it is not one.
fn google_client_id(client_id: &str) -> Result<String, String> {
    let id = client_id.trim();
    if !id.ends_with(".apps.googleusercontent.com") { return Err("The client ID should end with .apps.googleusercontent.com".into()); }
    Ok(id.to_string())
}
fn client_creds() -> Result<(String, String), String> {
    if let Some(v) = read_json(&oauth_file()) {
        let (id, sec) = (v["clientId"].as_str().unwrap_or("").to_string(), v["clientSecret"].as_str().unwrap_or("").to_string());
        if !id.is_empty() { return Ok((id, sec)); }
    }
    // older installs: reuse the OAuth client of the first remote that was set up by hand
    let out = rclone_cmd(&["config", "show", "gdrive-test"])?;
    let get = |k: &str| out.lines().find_map(|l| l.strip_prefix(&format!("{k} = ")).map(|v| v.trim().to_string())).unwrap_or_default();
    let (id, sec) = (get("client_id"), get("client_secret"));
    if id.is_empty() { Err("No Google OAuth client configured".into()) } else { Ok((id, sec)) }
}

#[tauri::command]
async fn wizard_signin() -> Result<String, String> { google_signin_run(None) }

/// The sign-in that is waiting for the browser: (pid of its `rclone authorize`, asked to cancel). One at a time.
static SIGNIN: Mutex<(Option<u32>, bool)> = Mutex::new((None, false));
pub(crate) const SIGNIN_CANCELLED: &str = "The sign-in was cancelled.";
/// Run Google's sign-in (opens the browser; the user picks the account) and keep it as a new remote `jm-driveN`.
/// `timeout` None = wait for as long as the user takes. Can be ended by `signin_abort`. Nothing is made unless it succeeds.
pub(crate) fn google_signin_run(timeout: Option<Duration>) -> Result<String, String> {
    let (cid, sec) = client_creds()?;
    // the client key goes in the environment: arguments are visible to every program on the Mac
    let mut args = vec!["authorize", "drive"];
    #[cfg(debug_assertions)]
    if std::env::var("JM_SIGNIN_NO_BROWSER").is_ok() { args.push("--auth-no-open-browser"); } // tests: no browser window
    {
        let mut g = SIGNIN.lock().unwrap();
        if g.0.is_some() { return Err("A Google sign-in is already open. Finish it or cancel it first.".into()); }
        *g = (Some(0), false); // claimed before the program starts
    }
    let child = Command::new(rclone()).args(&args).env("RCLONE_CONFIG", rconf())
        .env("RCLONE_DRIVE_CLIENT_ID", &cid).env("RCLONE_DRIVE_CLIENT_SECRET", &sec)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let child = match child { Ok(c) => c, Err(e) => { *SIGNIN.lock().unwrap() = (None, false); return Err(e.to_string()); } };
    let pid = child.id();
    SIGNIN.lock().unwrap().0 = Some(pid);
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || { let _ = tx.send(child.wait_with_output()); });
    let end = timeout.map(|t| Instant::now() + t);
    let mut why: Option<String> = None;
    let out = loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(o) => break o,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if why.is_none() {
                    if SIGNIN.lock().unwrap().1 { why = Some(SIGNIN_CANCELLED.into()); }
                    else if end.is_some_and(|e| Instant::now() >= e) { why = Some("The sign-in took too long and was stopped. Start it again.".into()); }
                    if why.is_some() { let _ = Command::new("kill").arg(pid.to_string()).status(); }
                }
            }
            Err(_) => { *SIGNIN.lock().unwrap() = (None, false); return Err("Sign-in did not complete".into()); }
        }
    };
    *SIGNIN.lock().unwrap() = (None, false);
    if let Some(w) = why { return Err(w); }
    let out = out.map_err(|e| e.to_string())?;
    if !out.status.success() { return Err(String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("rclone failed").to_string()); }
    let out = String::from_utf8_lossy(&out.stdout).to_string();
    let token = out.split("--->").nth(1).and_then(|s| s.split("<---").next()).map(|s| s.trim().to_string()).ok_or("Sign-in did not complete")?;
    let existing = rclone_cmd(&["listremotes"]).unwrap_or_default();
    let n = (1..1000).find(|i| !existing.contains(&format!("jm-drive{i}:"))).unwrap_or(999);
    let remote = format!("jm-drive{n}");
    if let Err(e) = conn::create_remote(&remote, "drive", &json!({"client_id": cid, "client_secret": sec, "scope": "drive", "token": token})) {
        conn::forget_remote(&remote); // never a half-made sign-in
        return Err(e);
    }
    Ok(remote)
}
/// End the sign-in that waits for the browser. True if there was one.
pub(crate) fn signin_abort() -> bool {
    let mut g = SIGNIN.lock().unwrap();
    if g.0.is_some() { g.1 = true; true } else { false }
}

#[tauri::command]
async fn wizard_drives(remote: String) -> Result<Value, String> {
    let out = rclone_cmd(&["backend", "drives", &format!("{remote}:")]).unwrap_or_else(|_| "[]".into());
    let drives: Value = serde_json::from_str(&out).unwrap_or(json!([]));
    let mut list = vec![json!({"id": "", "name": "My Drive"})];
    for d in drives.as_array().cloned().unwrap_or_default() { list.push(json!({"id": d["id"], "name": d["name"]})); }
    Ok(json!(list))
}

#[tauri::command]
async fn wizard_folders(remote: String, drive: String, folder: String) -> Result<Value, String> {
    let mut args = vec!["lsjson".to_string(), format!("{remote}:"), "--dirs-only".into(), "--no-modtime".into(), "--no-mimetype".into()];
    if !drive.is_empty() { args.push("--drive-team-drive".into()); args.push(drive); }
    if !folder.is_empty() { args.push("--drive-root-folder-id".into()); args.push(folder); }
    let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let v: Value = serde_json::from_str(&rclone_cmd(&a)?).unwrap_or(json!([]));
    let mut dirs: Vec<Value> = v.as_array().cloned().unwrap_or_default().into_iter().map(|d| json!({"id": d["ID"], "name": d["Name"]})).collect();
    dirs.sort_by_key(|d| d["name"].as_str().unwrap_or("").to_lowercase());
    Ok(json!(dirs))
}

/// Identity of what a mount points at: account (for My Drive) or shared drive + folder.
fn target_key(remote: &str, drive: &str, folder: &str) -> String {
    let who = if drive.is_empty() {
        access_token(remote).ok().and_then(|t| gapi("GET", "https://www.googleapis.com/drive/v3/about?fields=user(emailAddress)", &t, None).ok())
            .and_then(|a| a["user"]["emailAddress"].as_str().map(|s| s.to_lowercase())).unwrap_or_else(|| remote.to_string())
    } else { format!("drive:{drive}") };
    format!("{who}|{folder}")
}

/// Never mount the same place twice without an explicit OK (two caches → conflicting writes, duplicates).
fn dup_check(key: &str, force: Option<bool>) -> Result<(), String> {
    match load_all().iter().find(|m| m["targetKey"] == key) {
        Some(other) if !force.unwrap_or(false) => Err(format!("DUPLICATE:{}", other["name"].as_str().unwrap_or("another mount"))),
        _ => Ok(()),
    }
}

/// Put a new mount in mounts.json: id, local folder (named as the user typed it) and rc port are chosen here; `extra` carries the rest of the entry.
fn add_mount(name: &str, extra: Value) -> Result<String, String> {
    let mut all = load_all();
    let n = (2..1000).find(|i| !all.iter().any(|m| m["id"] == format!("m{i}").as_str())).unwrap_or(999);
    let id = format!("m{n}");
    // folder name = the name the user typed (Finder shows it); only "/" and ":" are not allowed in names
    let base = safe_name(name.trim());
    let base = if base.is_empty() { "Drive".to_string() } else { base };
    let mut dir = mounts_dir().join(format!("{base}"));
    let mut k = 2; while dir.exists() { dir = mounts_dir().join(format!("{base} {k}")); k += 1; }
    let _ = std::fs::create_dir_all(&dir);
    let port = (5580u64..5700).find(|p| !all.iter().any(|m| m["rc_port"].as_u64() == Some(*p))).unwrap_or(5699);
    let mut m = json!({"id": id, "name": name, "dir": dir.to_string_lossy(), "rc_port": port, "settings": default_settings()});
    for (k, v) in extra.as_object().into_iter().flatten() { m[k] = v.clone(); }
    all.push(m);
    write_json(&mounts_file(), &json!(all))?;
    Ok(id)
}

#[tauri::command]
fn wizard_create(name: String, remote: String, drive: String, folder: String, force: Option<bool>) -> Result<String, String> {
    let key = target_key(&remote, &drive, &folder);
    dup_check(&key, force)?;
    if !drive.is_empty() { rclone_cmd(&["config", "update", &remote, "team_drive", &drive, "--non-interactive"])?; }
    if !folder.is_empty() { rclone_cmd(&["config", "update", &remote, "root_folder_id", &folder, "--non-interactive"])?; }
    let id = add_mount(&name, json!({"provider": "drive", "remote": remote, "teamDrive": drive, "rootFolderId": folder, "targetKey": key}))?;
    { let id = id.clone(); thread::spawn(move || conn::fill_caps(&id)); }
    Ok(id)
}

#[tauri::command]
fn wizard_cancel(remote: String) {
    if remote.starts_with("jm-") && !load_all().iter().any(|m| m["remote"] == remote.as_str()) { conn::forget_remote(&remote); }
}

/// Connect a mount and open it in Finder as soon as it is mounted (used after "Add mount").
#[tauri::command]
fn connect_and_open(id: String) -> Result<(), String> {
    toggle_mount(id.clone(), true)?;
    let dir = find(&id).and_then(|m| m["dir"].as_str().map(|s| s.to_string())).unwrap_or_default();
    thread::spawn(move || {
        for _ in 0..90 {
            let t = Command::new("mount").output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
            if in_mount_table(&t, &dir) { let _ = Command::new("open").arg(&dir).spawn(); return; }
            thread::sleep(Duration::from_secs(1));
        }
    });
    Ok(())
}

// ---------- sharing (Google Drive permissions API, using the mount's own login) ----------
/// Map a local path inside a mount to (remote name, path inside the remote, mount).
fn locate(path: &str) -> Result<(String, String, Value), String> {
    let m = load_all().into_iter()
        .filter(|m| { let d = m["dir"].as_str().unwrap_or(""); !d.is_empty() && (path == d || path.starts_with(&format!("{d}/"))) })
        .max_by_key(|m| m["dir"].as_str().unwrap_or("").len())
        .ok_or("This item is not inside a J-MOUNT mount.")?;
    let remote = m["remote"].as_str().map(|s| s.to_string()).filter(|s| !s.is_empty())
        .unwrap_or_else(|| if m["id"] == "A" { "gdrive-test".into() } else { String::new() });
    if remote.is_empty() { return Err("No sign-in is stored for this mount".into()); }
    let d = m["dir"].as_str().unwrap_or("");
    let rel = path.strip_prefix(d).unwrap_or("").trim_start_matches('/').to_string();
    Ok((remote, rel, m))
}
/// Drive ID of the top of a mount + whether that top is a whole shared drive (members are managed in Google Drive).
fn root_id(m: &Value) -> (String, bool) {
    let get = |k: &str| m[k].as_str().filter(|s| !s.is_empty()).map(|s| s.to_string());
    if let Some(r) = get("rootFolderId") { return (r, false); }
    if let Some(d) = get("teamDrive") { return (d, true); }
    ("root".into(), false) // My Drive
}
const DRIVE_TOP: &str = "This is the top of this Google Drive. Share a folder inside it, or manage its members in Google Drive.";
/// Drive file ID of the item; also refreshes the OAuth token in the config as a side effect.
fn file_id(remote: &str, rel: &str, m: &Value) -> Result<String, String> {
    if rel.is_empty() {
        let _ = rclone_cmd(&["about", &format!("{remote}:")]); // refreshes the OAuth token
        return Ok(root_id(m).0);
    }
    // `lsjson --stat` returns no ID for folders, so list the parent folder and pick the item by name
    let (parent, leaf) = match rel.rsplit_once('/') { Some((p, l)) => (p.to_string(), l.to_string()), None => (String::new(), rel.to_string()) };
    let out = rclone_cmd(&["lsjson", "--no-modtime", "--no-mimetype", &format!("{remote}:{parent}")])?;
    let v: Value = serde_json::from_str(&out).map_err(|e| e.to_string())?;
    v.as_array().and_then(|a| a.iter().find(|x| x["Name"] == leaf.as_str())).and_then(|x| x["ID"].as_str()).map(|s| s.to_string())
        .ok_or("Could not find this item on Google Drive (still uploading?)".into())
}
fn access_token(remote: &str) -> Result<String, String> {
    let dump: Value = serde_json::from_str(&rclone_cmd(&["config", "dump"])?).map_err(|e| e.to_string())?;
    let tok: Value = serde_json::from_str(dump[remote]["token"].as_str().unwrap_or("{}")).unwrap_or(json!({}));
    tok["access_token"].as_str().map(|s| s.to_string()).ok_or("No sign-in is stored for this mount".into())
}
fn gapi(method: &str, url: &str, token: &str, body: Option<Value>) -> Result<Value, String> {
    let req = ureq::request(method, url).set("Authorization", &format!("Bearer {token}")).timeout(Duration::from_secs(20));
    let res = match body { Some(b) => req.send_json(b), None => req.call() };
    match res {
        Ok(r) => Ok(r.into_json().unwrap_or(json!({}))),
        Err(ureq::Error::Status(_, r)) => {
            let v: Value = r.into_json().unwrap_or(json!({}));
            Err(v["error"]["message"].as_str().unwrap_or("Google Drive refused the request").to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}
const DRIVE: &str = "https://www.googleapis.com/drive/v3/files";

#[tauri::command]
async fn share_info(path: String) -> Result<Value, String> {
    let (remote, rel, m) = locate(&path)?;
    conn::need_people(&m)?;
    if rel.is_empty() && m["rootFolderId"].as_str().unwrap_or("").is_empty() { return Err(DRIVE_TOP.into()); }
    let id = file_id(&remote, &rel, &m)?;
    let tok = access_token(&remote)?;
    let f = gapi("GET", &format!("{DRIVE}/{id}?supportsAllDrives=true&fields=name,mimeType,webViewLink,driveId,inheritedPermissionsDisabled,capabilities(canShare,canDisableInheritedPermissions,canEnableInheritedPermissions)"), &tok, None)?;
    let p = gapi("GET", &format!("{DRIVE}/{id}/permissions?supportsAllDrives=true&fields=permissions(id,type,role,emailAddress,displayName,domain,permissionDetails(inherited,inheritedFrom,permissionType))"), &tok, None)?;
    let me = gapi("GET", "https://www.googleapis.com/drive/v3/about?fields=user(emailAddress)", &tok, None).ok()
        .and_then(|a| a["user"]["emailAddress"].as_str().map(|s| s.to_lowercase())).unwrap_or_default();
    Ok(json!({"id": id, "me": me, "name": f["name"], "isFolder": f["mimeType"] == "application/vnd.google-apps.folder", "link": f["webViewLink"],
              "canShare": f["capabilities"]["canShare"], "sharedDrive": f["driveId"].is_string(), "driveId": f["driveId"],
              "limited": f["inheritedPermissionsDisabled"], "canLimit": f["capabilities"]["canDisableInheritedPermissions"],
              "canUnlimit": f["capabilities"]["canEnableInheritedPermissions"], "mount": m["name"], "permissions": p["permissions"]}))
}

#[tauri::command]
async fn share_change(path: String, action: String, email: String, role: String, perm_id: String, notify: bool,
                      message: Option<String>, target: Option<String>) -> Result<(), String> {
    let (remote, rel, m) = locate(&path)?;
    conn::need_people(&m)?;
    if rel.is_empty() && m["rootFolderId"].as_str().unwrap_or("").is_empty() { return Err(DRIVE_TOP.into()); }
    let own = file_id(&remote, &rel, &m)?;
    // target = where the permission lives (a parent folder or the shared drive) when it is inherited
    let id = target.filter(|t| !t.is_empty()).unwrap_or(own);
    let tok = access_token(&remote)?;
    let msg: String = message.unwrap_or_default().bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let base = format!("{DRIVE}/{id}/permissions");
    match action.as_str() {
        "public" => { gapi("POST", &format!("{base}?supportsAllDrives=true"), &tok, Some(json!({"type": "anyone", "role": role})))?; }
        "add" => {
            let em = if notify && !msg.is_empty() { format!("&emailMessage={msg}") } else { String::new() };
            gapi("POST", &format!("{base}?supportsAllDrives=true&sendNotificationEmail={notify}{em}"), &tok, Some(json!({"type": "user", "role": role, "emailAddress": email})))?;
        }
        "role" => { gapi("PATCH", &format!("{base}/{perm_id}?supportsAllDrives=true"), &tok, Some(json!({"role": role})))?; }
        "remove" => { gapi("DELETE", &format!("{base}/{perm_id}?supportsAllDrives=true"), &tok, None)?; }
        // "limited access": stop inheriting access from parent folders (folders only)
        "limit" => { gapi("PATCH", &format!("{DRIVE}/{id}?supportsAllDrives=true"), &tok, Some(json!({"inheritedPermissionsDisabled": true})))?; }
        "unlimit" => { gapi("PATCH", &format!("{DRIVE}/{id}?supportsAllDrives=true"), &tok, Some(json!({"inheritedPermissionsDisabled": false})))?; }
        _ => return Err("unknown action".into()),
    }
    Ok(())
}

/// Link + Drive-relative path for a local item (blocking helper for Finder menu actions).
fn link_for(path: &str) -> Result<(String, String), String> {
    let (remote, rel, m) = locate(path)?;
    if conn::provider(&m) != "drive" {
        if !conn::caps(&m)["link"].as_bool().unwrap_or(false) { return Err("This service can't make links.".into()); }
        return rclone_cmd(&["link", &format!("{remote}:{rel}")]).map(|l| (l.trim().to_string(), rel));
    }
    let id = file_id(&remote, &rel, &m)?;
    let tok = access_token(&remote)?;
    // the top of a shared drive is not a file: its link is built from the mount ID below
    let f = if rel.is_empty() && root_id(&m).1 { json!({}) } else { gapi("GET", &format!("{DRIVE}/{id}?supportsAllDrives=true&fields=webViewLink"), &tok, None)? };
    let mut link = f["webViewLink"].as_str().unwrap_or("").split("?usp=").next().unwrap_or("").to_string();
    if link.is_empty() { link = if id == "root" { "https://drive.google.com/drive/my-drive".into() } else { format!("https://drive.google.com/drive/folders/{id}") }; }
    Ok((link, rel))
}
/// Value of one query parameter, percent-decoded. A literal '+' stays a '+': the Finder extension builds the URL
/// with URLComponents, which leaves '+' as it is, and folder names like "+2025-04-06 - Client" are common here.
fn query_param(query: &str, key: &str) -> String {
    let enc = query.split('&').find_map(|kv| kv.strip_prefix(&format!("{key}="))).unwrap_or("");
    let b = enc.as_bytes(); let mut bytes = Vec::with_capacity(b.len()); let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 3 <= b.len() {
            if let Some(v) = enc.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) { bytes.push(v); i += 3; continue; }
        }
        bytes.push(b[i]); i += 1;
    }
    String::from_utf8_lossy(&bytes).to_string()
}
/// Handle jmount://<action>?path=<percent-encoded local path> from the Finder extension.
fn handle_url(app: &AppHandle, url: &str) {
    let Some(rest) = url.strip_prefix("jmount://") else { return };
    let (action, query) = rest.split_once('?').unwrap_or((rest, ""));
    let action = action.trim_end_matches('/');
    let param = |key: &str| query_param(query, key);
    let path = param("path");
    let template = param("template");
    let items = param("items");
    match action {
        // never open windows inside the event callback (deadlocks the main thread) — do it right after
        "share" => { let h = app.clone(); thread::spawn(move || { thread::sleep(Duration::from_millis(50)); open_share(&h, &path); }); }
        // Finder right-click "J-MOUNT > <template>" or "Choose template…" (template may be empty)
        "upload" => { let h = app.clone(); thread::spawn(move || { thread::sleep(Duration::from_millis(50)); uploads::open_upload(&h, &path, &template, &items); }); }
        "refresh" => {
            thread::spawn(move || {
                let r = locate(&path).and_then(|(_, rel, m)| {
                    // a file → refresh its folder
                    let is_dir = std::path::Path::new(&path).is_dir();
                    let dir = if is_dir { rel.clone() } else { rel.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default() };
                    refresh_dir(&m, &dir).map(|_| dir)
                });
                match r { Ok(d) => notify_always("J-MOUNT", &format!("Reloaded {}", if d.is_empty() { "the mount".to_string() } else { d })), Err(e) => notify_always("J-MOUNT", &e) }
            });
        }
        "open" => { let (id, rel) = (param("id"), param("rel")); thread::spawn(move || open_shortcut(&id, &rel)); }
        "shortcut" => { thread::spawn(move || match make_shortcut(&path) {
            Ok(n) => notify_always("J-MOUNT", &format!("Shortcut “{n}” is on the Desktop. Move it anywhere you like.")),
            Err(e) => notify_always("J-MOUNT", &e) }); }
        "copylink" | "web" | "copypath" => {
            let action = action.to_string();
            thread::spawn(move || match link_for(&path) {
                Ok((link, rel)) => match action.as_str() {
                    "copylink" => { copy_text(link); notify_always("J-MOUNT", "Link copied"); }
                    "web" => open_url(link),
                    _ => { copy_text(rel); notify_always("J-MOUNT", "Path copied"); }
                },
                Err(e) => notify_always("J-MOUNT", &e),
            });
        }
        _ => {}
    }
}
fn notify_always(title: &str, msg: &str) { send_note(title, msg); }

fn pct(v: &str) -> String { v.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect() }
/// Is `dir` a mount point in the output of `mount`? The whole path must match: " on /…/Drive " is also how the line of
/// "/…/Drive 2 (nfs, …)" starts, so a plain search calls "Drive" connected while only "Drive 2" is.
fn in_mount_table(table: &str, dir: &str) -> bool {
    if dir.is_empty() { return false; }
    let want = format!(" on {dir}");
    // a line is "<source> on <folder> (<options>)"; the options never hold " (", a folder name may
    table.lines().any(|l| l.rfind(" (").map_or(l, |i| &l[..i]).ends_with(&want))
}
/// Where the mount at `dir` is mounted from, as `mount` lists it ("J-MOUNT:/Photos", "localhost:/"); None: not mounted.
fn mount_source<'a>(table: &'a str, dir: &str) -> Option<&'a str> {
    if dir.is_empty() { return None; }
    let want = format!(" on {dir}");
    table.lines().find_map(|l| l.rfind(" (").map_or(l, |i| &l[..i]).strip_suffix(want.as_str()))
}
/// Connected in compatibility mode: our rclone mounts every mount under its own name ("J-MOUNT:/<name>"); when that
/// fails it logs "J-MOUNT: named NFS mount failed" and uses the plain mount command ("localhost:/"), and so does a
/// drive connected by an older J-MOUNT. Finder may then mix drives up in its sidebar again (docs/plans/2026-12-16-named-nfs-mounts.md).
fn compat_mode(table: &str, dir: &str) -> bool { mount_source(table, dir).is_some_and(|s| !s.starts_with("J-MOUNT:/")) }
fn compat_note(name: &str) -> String { format!("{name} connected in compatibility mode. Finder favourites may not work right. Switch it off and on to try again.") }
fn is_mounted(dir: &str) -> bool {
    Command::new("mount").output().map(|o| in_mount_table(&String::from_utf8_lossy(&o.stdout), dir)).unwrap_or(false)
}
/// Content of a J-MOUNT shortcut (.inetloc): a jmount://open link by mount ID + path inside the mount.
/// Unlike a Finder alias it stores nothing about the volume, so opening it while the mount is off cannot hang Finder.
pub(crate) fn shortcut_plist(id: &str, rel: &str) -> String {
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>URL</key><string>jmount://open?id={}&amp;rel={}</string></dict></plist>\n", pct(id), pct(rel))
}
/// Give a shortcut file a folder icon with the J-MOUNT logo in the corner, so it reads as "folder on the mount".
/// Best effort: without it the shortcut works the same and just keeps the plain link icon.
pub(crate) fn shortcut_icon(file: &std::path::Path) {
    const JS: &str = r#"ObjC.import('AppKit');
function run(argv){
  const ws=$.NSWorkspace.sharedWorkspace;
  const folder=ws.iconForFileType('public.folder'), badge=ws.iconForFile(argv[1]);
  const img=$.NSImage.alloc.initWithSize($.NSMakeSize(512,512));
  img.lockFocus;
  folder.drawInRectFromRectOperationFraction($.NSMakeRect(0,0,512,512),$.NSZeroRect,$.NSCompositingOperationSourceOver,1.0);
  badge.drawInRectFromRectOperationFraction($.NSMakeRect(268,28,224,224),$.NSZeroRect,$.NSCompositingOperationSourceOver,1.0);
  img.unlockFocus;
  return ws.setIconForFileOptions(img,argv[0],0);
}"#;
    let app = std::env::current_exe().ok().and_then(|e| e.ancestors().find(|p| p.extension().map(|x| x == "app").unwrap_or(false)).map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("/Applications/J-MOUNT.app"));
    let _ = Command::new("osascript").args(["-l", "JavaScript", "-e", JS]).arg(file).arg(app).output();
}
/// Right-click > J-MOUNT > "Create shortcut on Desktop".
fn make_shortcut(path: &str) -> Result<String, String> {
    let (_, rel, m) = locate(path)?;
    let id = m["id"].as_str().unwrap_or("");
    let name = rel.rsplit('/').next().filter(|n| !n.is_empty()).or(m["name"].as_str()).unwrap_or("Drive").replace(':', "-");
    let desk = home_dir().join("Desktop");
    let mut file = desk.join(format!("{name}.inetloc"));
    let mut n = 2;
    while file.exists() { file = desk.join(format!("{name} {n}.inetloc")); n += 1; }
    std::fs::write(&file, shortcut_plist(id, &rel)).map_err(|e| e.to_string())?;
    shortcut_icon(&file);
    let _ = Command::new("open").arg("-R").arg(&file).spawn();
    Ok(name)
}
/// The folder a shortcut opens: always inside the mount. None for "..". A leading "/" is dropped: joining an absolute
/// path would replace the mount's folder, and any page or file can send a jmount://open link.
fn shortcut_target(dir: &str, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim_start_matches('/');
    if dir.is_empty() || rel.split('/').any(|p| p == "..") { return None; }
    Some(if rel.is_empty() { PathBuf::from(dir) } else { PathBuf::from(dir).join(rel) })
}
/// A folder that `open` shows in Finder and never runs: not a file, not a bundle (an app, installer, Automator workflow …
/// has a Contents folder or one of these endings). `open -a Finder` does not help: it starts an app too.
fn opens_as_folder(p: &std::path::Path) -> bool {
    const RUNS: [&str; 12] = ["app", "pkg", "mpkg", "workflow", "action", "prefpane", "saver", "bundle", "plugin", "appex", "xpc", "kext"];
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    p.is_dir() && !p.join("Contents").is_dir() && !RUNS.contains(&ext.as_str())
}
/// A J-MOUNT shortcut was opened: show the folder, or offer to connect the mount first when it is off.
fn open_shortcut(id: &str, rel: &str) {
    let Some(m) = find(id) else { notify_always("J-MOUNT", "This shortcut points to a mount that is no longer in J-MOUNT."); return };
    let dir = m["dir"].as_str().unwrap_or("").to_string();
    let name = m["name"].as_str().unwrap_or(id).to_string();
    let Some(target) = shortcut_target(&dir, rel) else { return };
    if !is_mounted(&dir) {
        let yes = ask::ask(&format!("“{name}” is not connected"), "Connect it and open this folder?", "Connect", Duration::from_secs(120));
        if !yes { return; }
        if needs_vpn(&m) && !vpn_active() { notify_always("J-MOUNT", &format!("“{name}” only connects on VPN. Turn the VPN on first.")); return; }
        if let Err(e) = toggle_mount(id.to_string(), true) { notify_always("J-MOUNT", &e); return; }
        let mut up = false;
        for _ in 0..90 { if is_mounted(&dir) { up = true; break; } thread::sleep(Duration::from_secs(1)); }
        if !up { notify_always("J-MOUNT", &format!("Could not connect “{name}”.")); return; }
    }
    // a link (made by anyone on a shared drive) must not lead out of the mount either
    let inside = match (target.canonicalize(), PathBuf::from(&dir).canonicalize()) { (Ok(t), Ok(d)) => t.starts_with(&d), _ => false };
    if target.exists() && inside {
        // `open` on a file or an app bundle runs it, and anyone with a shared drive can put one there:
        // a plain folder opens, anything else is only shown, selected, in Finder
        if opens_as_folder(&target) { let _ = Command::new("open").arg(&target).spawn(); }
        else { let _ = Command::new("open").arg("-R").arg(&target).spawn(); }
    } else { let _ = Command::new("open").arg(&dir).spawn(); notify_always("J-MOUNT", &format!("“{rel}” was not found in {name} (moved or renamed?).")); }
}
fn open_share(app: &AppHandle, path: &str) {
    // a folder that is not on a mount yet: "Share" starts with getting it there
    if locate(path).is_err() && std::path::Path::new(path).is_dir() { uploads::open_upload(app, path, "", ""); return; }
    let q: String = path.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let _ = open_named(app, "share", &format!("path={q}"));
}

// ---------- refresh (pull changes from the cloud now) ----------
/// Re-read a folder (or the whole mount when rel is empty) from the cloud immediately.
fn refresh_dir(m: &Value, rel: &str) -> Result<(), String> {
    let port = m["rc_port"].as_u64().unwrap_or(0);
    // The whole drive: Google lists a whole tree in a few calls, so it is read ahead. A server (SMB, SFTP, FTP, WebDAV …)
    // is read folder by folder: reading a whole NAS ahead took hours and 2.4 GB (issue #7). There, forget what is known
    // and re-read only the top; every other folder is read afresh when it is opened.
    let whole_tree = conn::provider(m) == "drive";
    if rel.is_empty() && !whole_tree { rc_body(port, "vfs/forget", json!({}), 30_000).ok_or("Couldn't reload. Is the mount connected?")?; }
    let body = if rel.is_empty() && whole_tree { json!({"recursive": "true", "_async": "true"}) } else if rel.is_empty() { json!({}) } else { json!({"dir": rel}) };
    rc_body(port, "vfs/refresh", body, 60_000).map(|_| ()).ok_or("Couldn't reload. Is the mount connected?".into())
}
#[tauri::command]
fn refresh_mount(id: String) -> Result<(), String> {
    let m = find(&id).ok_or("Unknown mount")?;
    thread::spawn(move || { if refresh_dir(&m, "").is_ok() { notify_always("J-MOUNT", &format!("{}: refreshing from the cloud", m["name"].as_str().unwrap_or(""))); } });
    Ok(())
}

// ---------- setup guide & uninstall ----------
const EXT_ID: &str = "com.jmount.app.finder";
/// The same Finder extension a second time, for external disks. It sits in a tiny helper app that names the standard
/// disk symbol, so Finder does not draw J-MOUNT's symbol on a USB disk (docs/finder.md rule 9). It follows EXT_ID.
const DISKS_EXT_ID: &str = "com.jmount.app.disks";
const DISKS_HELPER: &str = "Helpers/J-MOUNT Disks.app";
const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
/// Both extensions inside the app at `contents` (…/J-MOUNT.app/Contents): (id, appex, helper app to register first).
fn finder_exts(contents: &std::path::Path) -> [(&'static str, PathBuf, Option<PathBuf>); 2] {
    let helper = contents.join(DISKS_HELPER);
    [(EXT_ID, contents.join("PlugIns/JMountFinder.appex"), None),
     (DISKS_EXT_ID, helper.join("Contents/PlugIns/JMountDisks.appex"), Some(helper))]
}
fn ext_state(id: &str) -> &'static str {
    let o = Command::new("pluginkit").args(["-m", "-i", id]).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    if o.trim().is_empty() { "missing" } else if o.trim_start().starts_with('+') { "on" } else { "off" }
}
fn home() -> PathBuf { PathBuf::from(std::env::var("HOME").unwrap_or_default()) }
fn qa_path() -> PathBuf { home().join("Library/Services/J-MOUNT Share.workflow") }
fn qa_upload_path() -> PathBuf { home().join("Library/Services/Upload with J-MOUNT.workflow") }
/// The two Quick Actions were dropped 2026-12-12 (the Finder menu covers them): remove copies an older version installed.
fn qa_remove() {
    let mut any = false;
    for p in [qa_path(), qa_upload_path()] { if p.exists() { any = true; let _ = std::fs::remove_dir_all(p); } }
    if any { let _ = Command::new("/System/Library/CoreServices/pbs").arg("-flush").status(); }
}
fn finder_ext_state() -> &'static str { ext_state(EXT_ID) }

/// Can J-MOUNT actually read a connected mount? ("ok" / "denied" = stale or missing macOS permission / "none" = nothing connected)
fn volume_access() -> &'static str {
    let table = Command::new("mount").output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    for m in load_all() {
        let d = m["dir"].as_str().unwrap_or("");
        if in_mount_table(&table, d) {
            return match std::fs::read_dir(d) { Ok(_) => "ok", Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => "denied", Err(_) => "ok" };
        }
    }
    "none"
}
fn restart_app(app: &AppHandle) {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(app_dir) = exe.ancestors().find(|p| p.extension().map(|e| e == "app").unwrap_or(false)) {
            let _ = Command::new("sh").arg("-c").arg(format!("sleep 1.5; open {:?}", app_dir)).spawn();
        }
    }
    app.exit(0);
}

#[tauri::command]
fn setup_status(app: AppHandle) -> Value { setup_status_inner(app.autolaunch().is_enabled().unwrap_or(false)) }
/// What is still missing on this Mac (also answers the AI door, which has no window handle: it passes the stored value).
fn setup_status_inner(launch_at_login: bool) -> Value {
    json!({
        "google": !load_all().is_empty(), // the "connect a mount" step: a mount of any type counts
        "googleKey": client_creds().is_ok(),
        "finderExt": finder_ext_state(),
        "launchAtLogin": launch_at_login,
        "blockJunk": app_settings()["blockJunk"].as_bool().unwrap_or(true),
        "mounts": load_all().len(),
        "volumeAccess": volume_access(),
    })
}

#[tauri::command] fn google_key_set() -> bool { client_creds().is_ok() }

/// Native file chooser for a key file; "" when cancelled. `start` "" opens in ~/.ssh.
#[tauri::command]
async fn choose_file(app: AppHandle, start: String) -> Result<String, String> {
    use tauri_plugin_dialog::DialogExt;
    let dir = if start.is_empty() { home_dir().join(".ssh") } else { PathBuf::from(start) };
    let mut d = app.dialog().file();
    if dir.is_dir() { d = d.set_directory(dir); }
    Ok(d.blocking_pick_file().and_then(|p| p.into_path().ok()).map(|p| p.to_string_lossy().to_string()).unwrap_or_default())
}

#[tauri::command]
fn setup_action(app: AppHandle, what: String) -> Result<(), String> {
    match what.as_str() {
        "finderExt" => {
            let _ = Command::new("pluginkit").args(["-e", "use", "-i", EXT_ID]).status();
            let _ = Command::new("pluginkit").args(["-e", "use", "-i", DISKS_EXT_ID]).status();
            if finder_ext_state() != "on" {
                let _ = Command::new("open").arg("x-apple.systempreferences:com.apple.ExtensionsPreferences").spawn();
            } else { let _ = Command::new("killall").arg("Finder").status(); }
        }
        "launchAtLogin" => { app.autolaunch().enable().map_err(|e| e.to_string())?; let mut a = app_settings(); a["launchAtLogin"] = json!(true); write_json(&app_file(), &a)?; }
        "blockJunk" => { let mut a = app_settings(); a["blockJunk"] = json!(true); write_json(&app_file(), &a)?; }
        "googleKey" => { open_named(&app, "key", "")?; }
        "addMount" => { open_named(&app, "add", "")?; }
        // the proper way to fix a stuck/stale macOS permission: reset J-MOUNT's entry, restart, macOS asks once again
        "fixVolumeAccess" => {
            for svc in ["SystemPolicyNetworkVolumes", "SystemPolicyRemovableVolumes", "SystemPolicyAllFiles"] {
                let _ = Command::new("tccutil").args(["reset", svc, "com.jmount.app"]).status();
            }
            restart_app(&app);
        }
        "restart" => restart_app(&app),
        "extSettings" => { let _ = Command::new("open").arg("x-apple.systempreferences:com.apple.ExtensionsPreferences").spawn(); }
        _ => {}
    }
    Ok(())
}

#[tauri::command]
fn setup_done() -> Result<(), String> {
    let mut a = app_settings();
    a["setupDone"] = json!(true);
    a["setupRev"] = json!(SETUP_REV);
    // pressing Done with the Finder menu still off means "I don't want it": stop asking at every start
    a["wantFinderExt"] = json!(finder_ext_state() == "on");
    write_json(&app_file(), &a)
}
/// Bump when an update adds a setup step every existing user must see once; the guide then reopens in "update" mode.
const SETUP_REV: u64 = 1;
/// Why the setup guide should open now: "first" (never finished), "update" (new required step), "repair" (something
/// that worked is broken, typically a macOS permission after an update), or None.
fn setup_reason(a: &Value, volume: &str, ext: &str) -> Option<&'static str> {
    if !a["setupDone"].as_bool().unwrap_or(false) { return Some("first"); }
    if volume == "denied" { return Some("repair"); }
    if ext != "on" && a["wantFinderExt"].as_bool().unwrap_or(true) { return Some("repair"); }
    if a["setupRev"].as_u64().unwrap_or(SETUP_REV) < SETUP_REV { return Some("update"); }
    None
}
/// After an update macOS can forget the bundled Finder extensions: register and enable them again, silently.
/// The main one at once (the setup check that follows reads its state); then both in the background, a few times:
/// macOS drops the helper's extension again when it re-reads a replaced app.
fn heal_finder_ext() {
    heal_finder_ext_once(true);
    thread::spawn(|| for _ in 0..5 { heal_finder_ext_once(false); thread::sleep(Duration::from_secs(6)); });
}
fn heal_finder_ext_once(main_only: bool) {
    let Some(contents) = std::env::current_exe().ok().and_then(|e| e.parent().and_then(|p| p.parent()).map(|c| c.to_path_buf())) else { return };
    let want = app_settings()["wantFinderExt"].as_bool().unwrap_or(true);
    for (id, appex, helper) in finder_exts(&contents) {
        if (main_only && helper.is_some()) || ext_state(id) == "on" || !appex.exists() { continue; }
        // The extension inside the helper app is only accepted once macOS knows the helper app, and that takes a moment:
        // `pluginkit -a` straight after `lsregister -f` is dropped again, and without lsregister it is never accepted.
        if let Some(h) = helper { let _ = Command::new(LSREGISTER).arg("-f").arg(&h).status(); thread::sleep(Duration::from_secs(3)); }
        let _ = Command::new("pluginkit").arg("-a").arg(&appex).status();
        if want { let _ = Command::new("pluginkit").args(["-e", "use", "-i", id]).status(); }
    }
}
static SETUP_SHOWN: Mutex<bool> = Mutex::new(false);
/// Open the setup guide if it is needed (at most once per run). Safe to call from any thread except inside event callbacks.
fn check_setup(app: &AppHandle) {
    let reason = setup_reason(&app_settings(), volume_access(), finder_ext_state());
    let Some(r) = reason else { return };
    { let mut g = SETUP_SHOWN.lock().unwrap(); if *g { return; } *g = true; }
    let _ = open_named(app, "setup", &format!("mode={r}"));
}

/// Clean uninstall. Never touches cloud data; refuses while uploads are pending.
#[tauri::command]
fn uninstall(app: AppHandle, remove_data: bool) -> Result<(), String> {
    for m in load_all() {
        let id = m["id"].as_str().unwrap_or("").to_string();
        if !dirty_files(&data_dir().join(format!("cache/{id}"))).is_empty() { return Err(format!("“{}” still has files waiting to upload. Let them finish first.", m["name"].as_str().unwrap_or(&id))); }
    }
    for m in load_all() { if let Some(id) = m["id"].as_str() { want(id, false); let _ = std::fs::write(data_dir().join(format!("run/{id}.stop")), b""); } }
    for _ in 0..30 { if !load_all().iter().any(|m| supervisor_running(m["id"].as_str().unwrap_or(""))) { break; } thread::sleep(Duration::from_secs(1)); }
    fav::sync(); // no favourite of a drive that is gone stays behind (the drives are off: every entry is removed)
    if fav::any_shown() { thread::sleep(Duration::from_secs(2)); fav::sync(); }
    let _ = app.autolaunch().disable();
    let _ = Command::new("pluginkit").args(["-e", "ignore", "-i", EXT_ID]).status();
    let _ = Command::new("pluginkit").args(["-e", "ignore", "-i", DISKS_EXT_ID]).status();
    if let Some(contents) = std::env::current_exe().ok().and_then(|e| e.parent().and_then(|p| p.parent()).map(|c| c.to_path_buf())) {
        for (_, appex, _) in finder_exts(&contents) { let _ = Command::new("pluginkit").arg("-r").arg(appex).status(); }
    }
    qa_remove();
    if remove_data {
        for m in load_all() {
            if let (Some(id), Some(r)) = (m["id"].as_str(), m["remote"].as_str()) {
                if id != "A" { let _ = std::fs::remove_dir_all(data_dir().join(format!("cache/{id}"))); if r.starts_with("jm-") { let _ = rclone_cmd(&["config", "delete", r]); } }
            }
        }
        for f in ["mounts.json", "app.json", "history.jsonl", "sidebar.json"] { let _ = std::fs::remove_file(data_dir().join("config").join(f)); }
        safe::forget_key();
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(app_dir) = exe.ancestors().find(|p| p.extension().map(|e| e == "app").unwrap_or(false)) {
            let s = format!("tell application \"Finder\" to delete (POSIX file {:?} as alias)", app_dir.to_string_lossy());
            let _ = Command::new("osascript").args(["-e", &s]).status();
        }
    }
    app.exit(0);
    Ok(())
}

// ---------- commands: misc ----------
#[tauri::command] fn open_url(url: String) { if url.starts_with("https://") { let _ = Command::new("open").arg(url).spawn(); } }
#[tauri::command] fn open_folder(dir: String) { let _ = Command::new("open").arg(dir).spawn(); }
/// For the settings card "AI on this Mac": where the `jmount` program is, why the door could not open, and how many
/// actions AI did today with the last one. Only the action's name and time are read from the log, never its arguments.
#[tauri::command]
fn ai_info() -> Value {
    let bundle = std::env::current_exe().ok().and_then(|e| e.ancestors().find(|p| p.extension().is_some_and(|x| x == "app")).map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("/Applications/J-MOUNT.app"));
    let (mut today, mut last) = (0u64, String::new());
    let mut mid: libc::tm = unsafe { std::mem::zeroed() };
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    unsafe { libc::localtime_r(&now, &mut mid); }
    let start = now as i64 - (mid.tm_hour as i64 * 3600 + mid.tm_min as i64 * 60 + mid.tm_sec as i64);
    if let Ok(text) = std::fs::read_to_string(data_dir().join("config/ai-log.jsonl")) {
        for e in text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
            let ts = e["ts"].as_i64().unwrap_or(0);
            if ts < start { continue; }
            today += 1;
            let (mut t, tt) = (unsafe { std::mem::zeroed::<libc::tm>() }, ts as libc::time_t);
            unsafe { libc::localtime_r(&tt, &mut t); }
            last = format!("{} at {:02}:{:02}", e["action"].as_str().unwrap_or("").replace(['.', '_'], " "), t.tm_hour, t.tm_min);
        }
    }
    json!({"program": bundle.join("Contents/MacOS/jmount").to_string_lossy(), "problem": aichan::problem(), "today": today, "last": last,
           "log": data_dir().join("config/ai-log.jsonl").to_string_lossy()})
}
#[tauri::command]
fn copy_text(text: String) {
    use std::io::Write;
    if let Ok(mut c) = Command::new("pbcopy").stdin(Stdio::piped()).spawn() { if let Some(i) = c.stdin.as_mut() { let _ = i.write_all(text.as_bytes()); } let _ = c.wait(); }
}
/// Every J-MOUNT window: name (also its label), page, title, width, first height. The only place for these.
/// The height is just a start: the page fits itself to its content before it is shown (ui/app.js).
/// To add a window: write ui/<page>.html and add a line here. Pages open one with openWin("name", "query").
const WINDOWS: &[(&str, &str, &str, f64, f64)] = &[
    ("activity",  "history.html",      "Activity",           620.0, 560.0),
    ("add",       "add.html",          "Add mount",          500.0, 520.0),
    ("settings",  "app-settings.html", "Settings",           480.0, 560.0),
    ("mount",     "settings.html",     "Mount settings",     460.0, 520.0),
    ("templates", "templates.html",    "Upload templates",   540.0, 600.0),
    ("remove",    "remove.html",       "Remove mount",       480.0, 560.0),
    ("setup",     "setup.html",        "Setup",              520.0, 560.0),
    ("key",       "key.html",          "Google sign-in key", 480.0, 420.0),
    ("secret",    "secret.html",       "Password",           440.0, 320.0),
    ("ask",       "ask.html",          "J-MOUNT",            440.0, 240.0),
    ("share",     "share.html",        "Share",              480.0, 640.0),
    ("upload",    "upload.html",       "Upload",             540.0, 600.0),
];
/// Open a window from the table. `query` is the part after "?" (already percent-encoded), or empty.
pub(crate) fn open_named(app: &AppHandle, name: &str, query: &str) -> Result<(), String> {
    let (_, page, title, w, h) = WINDOWS.iter().find(|x| x.0 == name).ok_or_else(|| format!("No window named {name}"))?;
    let page = if query.is_empty() { page.to_string() } else { format!("{page}?{query}") };
    open_window(app.clone(), name.into(), page, title.to_string(), *w, *h)
}
#[tauri::command] fn open_win(app: AppHandle, name: String, query: String) -> Result<(), String> { open_named(&app, &name, &query) }
fn open_window(app: AppHandle, label: String, page: String, title: String, w: f64, h: f64) -> Result<(), String> {
    if let Some(win) = app.get_webview_window(&label) { let _ = win.close(); }
    WebviewWindowBuilder::new(&app, &label, WebviewUrl::App(page.into()))
        .title(title).inner_size(w, h).resizable(true).min_inner_size(340.0, 200.0).center().accept_first_mouse(true)
        .visible(false)   // the page sizes + centres itself while hidden, then calls show_me (no visible jump)
        .build().map(|win| {
            // safety net: show it anyway if the page never reports ready
            let w2 = win.clone(); let a2 = app.clone();
            let (a3, me) = (app.clone(), label.clone());
            win.on_window_event(move |e| if let WindowEvent::Destroyed = e { dock(&a3, Some(&me)); });
            thread::spawn(move || { thread::sleep(Duration::from_millis(1500)); if !w2.is_visible().unwrap_or(true) { reveal_window(&a2, &w2); } });
        }).map_err(|e| e.to_string())
}
/// J-MOUNT is in the Dock exactly while one of its windows (anything but the menu-bar panel) is open, so a window
/// that got buried can be found again. `closing`: a window on its way out, which no longer counts.
fn dock(app: &AppHandle, closing: Option<&str>) {
    #[cfg(target_os = "macos")]
    {
        let open = app.webview_windows().keys().any(|l| l != "popover" && Some(l.as_str()) != closing);
        let a = app.clone();
        let _ = app.run_on_main_thread(move || { let _ = a.set_activation_policy(if open { tauri::ActivationPolicy::Regular } else { tauri::ActivationPolicy::Accessory }); });
    }
}
fn reveal_window(app: &AppHandle, win: &tauri::WebviewWindow) {
    dock(app, None);
    // menu-bar apps aren't activated by macOS automatically: bring the app and this window to the front. macOS needs a
    // moment after the app entered the Dock, or the window opens behind everything (seen from Finder's menu, 2026-12-13).
    let (a2, w2) = (app.clone(), win.clone());
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(150));
        #[cfg(target_os = "macos")]
        let _ = a2.show();
        let _ = w2.show(); let _ = w2.set_always_on_top(true); let _ = w2.set_focus();
        thread::sleep(Duration::from_millis(400)); let _ = w2.set_focus(); let _ = w2.set_always_on_top(false);
    });
}
#[tauri::command] fn show_me(app: AppHandle, window: tauri::WebviewWindow) { reveal_window(&app, &window); }
/// Quit from the popover. Setting "keepMountsOnQuit": on → drives stay connected (the supervisors run in their own
/// session); off → every mount is disconnected cleanly first. A crash or an update never disconnects drives.
#[tauri::command]
fn quit(app: AppHandle) {
    thread::spawn(move || {
        if !keep_mounts_on_quit() {
            if !disconnect_all(30) { send_note_now("J-MOUNT", "A mount is still disconnecting. It finishes in the background."); }
            fav::sync(); // their sidebar favourites are hidden before J-MOUNT is gone
        }
        app.exit(0);
    });
}

fn main() {
    #[cfg(debug_assertions)]
    if let [_, flag, cmd] = &std::env::args().collect::<Vec<_>>()[..] { if flag == "--engine" {
        ensure_dirs();
        let a: Value = serde_json::from_reader(std::io::stdin()).unwrap_or(json!({}));
        println!("{}", match uploads::engine(cmd, &a) { Ok(v) => json!({"ok": v}), Err(e) => json!({"err": e}) });
        return;
    } }
    stop_if_translocated();
    safe::init_env();
    safe::tidy();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|_app, _argv, _cwd| {}))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_positioner::init())
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, None))
        .invoke_handler(tauri::generate_handler![get_state, toggle_mount, get_mount, save_mount, order_mounts, remove_mount, get_app, save_app,
            save_google_key, wizard_signin, wizard_drives, wizard_folders, wizard_create, wizard_cancel, conn::conn_test, conn::conn_test_saved, conn::conn_folders, conn::conn_create, conn::conn_info, conn::conn_update, secrets::secret_prompt, secrets::secret_answer, ask::ask_prompt, ask::ask_answer, safe::safe_status, safe::safe_protect, choose_file, google_key_set, connect_and_open, share_info, share_change, open_url, setup_status, setup_action, setup_done, uninstall, show_me, refresh_mount, remove_check, disconnect_wait, clear_cache, get_history, reveal, clear_history, open_folder, copy_text, open_win, quit,
            uploads::tpl_list, uploads::tpl_save, uploads::tpl_delete, uploads::tpl_try, uploads::part_save, uploads::part_delete, uploads::file_facts, uploads::name_examples, uploads::name_learn, uploads::name_read, uploads::pick_path, uploads::upload_targets, uploads::upload_dry_run, uploads::upload_start, uploads::upload_cancel,
            aichan::ai_pending, aichan::ai_decide, ai_info])
        .setup(|app| {
            ensure_dirs();
            ensure_rclone();
            let _ = APP.set(app.handle().clone());
            let _ = uploads::load_templates(); // seeds config/templates.json so the Finder menu can list templates at once
            qa_remove();
            aichan::migrate(); // the old AI switch (true/false) becomes its level (ask/off)
            actions::trash_tidy(); // copies kept for 30 days by template.delete / history.clear
            aichan::apply(); // the AI door exists only while its level is ask or trusted
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            {   // Finder extension → jmount://… URLs
                use tauri_plugin_deep_link::DeepLinkExt;
                let h = app.handle().clone();
                app.deep_link().on_open_url(move |ev| { for u in ev.urls() { handle_url(&h, u.as_str()); } });
            }
            let tray = TrayIconBuilder::with_id("main")
                .icon(Image::from_bytes(include_bytes!("../icons/tray-idle.png"))?).icon_as_template(true).tooltip("J-MOUNT")
                .menu(&Menu::with_items(app, &[
                    &MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?, &MenuItem::with_id(app, "activity", "Activity", true, None::<&str>)?,
                    &PredefinedMenuItem::separator(app)?, &MenuItem::with_id(app, "quit", "Quit J-MOUNT", true, None::<&str>)?])?)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id().as_ref() {
                    "settings" => { let _ = open_named(app, "settings", ""); }
                    "activity" => { let _ = open_named(app, "activity", "tab=now"); }
                    // Quit asks first; the question lives in the panel (it knows what is still uploading)
                    "quit" => if let Some(w) = app.get_webview_window("popover") { let _ = w.move_window(Position::TrayCenter); let _ = w.show(); let _ = w.set_focus(); let _ = w.emit("panel", "quit"); },
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    tauri_plugin_positioner::on_tray_event(tray.app_handle(), &event);
                    // left click: show or hide the panel. Right click is the small menu above, drawn by macOS.
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                        if let Some(w) = tray.app_handle().get_webview_window("popover") {
                            if w.is_visible().unwrap_or(false) { let _ = w.emit("panel", "hide"); let _ = w.hide(); }
                            else { let _ = w.move_window(Position::TrayCenter); let _ = w.show(); let _ = w.set_focus(); }
                        }
                    }
                })
                .build(app)?;
            if let Some(w) = app.get_webview_window("popover") {
                let w2 = w.clone();
                w.on_window_event(move |e| if let WindowEvent::Focused(false) = e { let _ = w2.emit("panel", "hide"); let _ = w2.hide(); });
            }
            // setup guide: first use, or when something important is broken (stale permission, Finder menu off)
            for m in load_all() { if let Some(id) = m["id"].as_str().map(String::from) { thread::spawn(move || conn::fill_caps(&id)); } }
            thread::spawn(|| if safe::state() == "locked" { notify_always("J-MOUNT", "The Keychain entry is missing, so the saved sign-ins cannot be opened. Remove your mounts and add them again."); });
            heal_finder_ext();
            check_setup(app.handle());
            // already-running mounts count as wanted; then connect mounts marked "connect at login"
            for m in load_all() { if let Some(id) = m["id"].as_str() { if supervisor_running(id) { want(id, true); } } }
            for m in load_all() {
                if m["settings"]["connectAtLogin"].as_bool().unwrap_or(false) {
                    // ejected in Finder = switched off by the user: it stays off until they switch it on (supervise.sh)
                    if let Some(id) = m["id"].as_str() { if !ejected(id) { let _ = toggle_mount(id.to_string(), true); } }
                }
            }
            fav::start(); // first pass tidies the sidebar: favourites of drives that are off hidden, of drives that are on back
            let handle = app.handle().clone();
            let mut last_kind = 0u8;
            let mut last_status: HashMap<String, String> = HashMap::new();
            let mut last_err = 0u64;
            let mut last_vpn = vpn_active();
            let mut lan_tried: HashMap<String, Instant> = HashMap::new();
            let mut lan_told: HashSet<String> = HashSet::new();
            let mut compat_told: HashSet<String> = HashSet::new();
            thread::spawn(move || loop {
                // a mount ejected in Finder is off by the user's wish (supervise.sh writes run/<id>.ejected): never reconnect it
                for m in load_all() {
                    let id = m["id"].as_str().unwrap_or("").to_string();
                    if wanted(&id) && ejected(&id) { want(&id, false); fav::kick(); }
                }
                // VPN gate: stop gated mounts when the VPN drops, start wanted ones when it is back
                let vpn = vpn_active();
                for m in load_all() {
                    let id = m["id"].as_str().unwrap_or("").to_string();
                    if !wanted(&id) || !needs_vpn(&m) { continue; }
                    if !vpn && supervisor_running(&id) { let _ = std::fs::write(data_dir().join(format!("run/{id}.stop")), b""); }
                    if vpn && !supervisor_running(&id) { let _ = start_mount(&id, &m); }
                }
                // macOS blocks a server mount's rclone from the local network after an app update (supervise.sh reports it in
                // run/<id>.lanblock): reconnect the mount so its supervisor belongs to this app copy, as the off/on toggle does
                for m in load_all() {
                    let id = m["id"].as_str().unwrap_or("").to_string();
                    let flag = data_dir().join(format!("run/{id}.lanblock"));
                    if !flag.exists() { continue; }
                    if !supervisor_running(&id) { let _ = std::fs::remove_file(&flag); continue; }
                    let name = m["name"].as_str().unwrap_or("").to_string();
                    let (dirty, _) = cache_meta(&data_dir().join(format!("cache/{id}")));
                    match lan_block_action(started_here(&id), dirty, lan_tried.get(&id).map(|t| t.elapsed().as_secs() as i64)) {
                        LanAction::Reconnect => {
                            lan_tried.insert(id.clone(), Instant::now());
                            let _ = std::fs::remove_file(&flag);
                            let mdir = m["dir"].as_str().unwrap_or("").to_string();
                            thread::spawn(move || {
                                // like the user's off/on; a slow disconnect must not leave the mount off
                                let _ = stop_and_wait(&id, &mdir, "");
                                for _ in 0..120 { if !supervisor_running(&id) { break; } thread::sleep(Duration::from_secs(1)); }
                                want(&id, true);
                                if let Some(m) = find(&id) { if !supervisor_running(&id) && start_mount(&id, &m).is_ok() {
                                    notify("J-MOUNT", &format!("{name}: reconnected (needed after a J-MOUNT update)"));
                                } }
                            });
                        }
                        LanAction::TellUser => if lan_told.insert(id.clone()) {
                            notify_always("J-MOUNT", &format!("{name}: macOS blocks J-MOUNT from the local network. Turn on J-MOUNT in System Settings → Privacy & Security → Local Network."));
                        },
                        LanAction::Wait => {}
                    }
                }
                if vpn != last_vpn { notify("J-MOUNT", if vpn { "VPN connected: VPN-only mounts are reconnecting" } else { "VPN disconnected: VPN-only mounts are paused" }); last_vpn = vpn; }
                let s = with_recent(snapshot());
                for m in s["mounts"].as_array().cloned().unwrap_or_default() {
                    let (id, st, name) = (m["id"].as_str().unwrap_or("").to_string(), m["status"].as_str().unwrap_or("").to_string(), m["name"].as_str().unwrap_or(""));
                    if let Some(prev) = last_status.get(&id) {
                        if prev != &st {
                            if st == "connected" || prev == "connected" { fav::kick(); } // favourite back / hidden at once
                            match st.as_str() {
                                "error" => notify("J-MOUNT", &format!("{name}: not responding")),
                                "offline" => notify("J-MOUNT", &format!("{name}: offline. Uploads continue when back online")),
                                "connected" if prev == "offline" || prev == "error" => notify("J-MOUNT", &format!("{name}: connected again")),
                                _ => {}
                            }
                            // a mount just came up: this is the first moment a missing macOS permission can be seen
                            if st == "connected" && volume_access() == "denied" { check_setup(&handle); }
                        }
                    }
                    // compatibility mode: told once per connect (again after the mount was off or not responding)
                    if m["compat"] == true { if compat_told.insert(id.clone()) { notify("J-MOUNT", &compat_note(name)); } }
                    else if st != "connected" { compat_told.remove(&id); }
                    last_status.insert(id, st);
                }
                let errs = s["totals"]["errored"].as_u64().unwrap_or(0);
                if errs > last_err { notify("J-MOUNT", &format!("{errs} file(s) failed to upload, retrying")); }
                last_err = errs;
                let tr = s["transfers"].as_array().cloned().unwrap_or_default();
                let downs = tr.iter().filter(|t| t["dir"] == "down").count() as u64;
                let ups = s["totals"]["uploading"].as_u64().unwrap_or(0) + s["totals"]["queued"].as_u64().unwrap_or(0);
                let mut title = String::new();
                if ups > 0 { title.push_str(&format!("↑{ups}")); }
                if downs > 0 { if !title.is_empty() { title.push(' '); } title.push_str(&format!("↓{downs}")); }
                let kind = if ups > 0 { 1 } else if downs > 0 { 2 } else { 0 };
                if kind != last_kind {
                    let bytes: &[u8] = match kind { 1 => include_bytes!("../icons/tray-up.png"), 2 => include_bytes!("../icons/tray-down.png"), _ => include_bytes!("../icons/tray-idle.png") };
                    if let Ok(img) = Image::from_bytes(bytes) { let _ = tray.set_icon(Some(img)); let _ = tray.set_icon_as_template(true); }
                    last_kind = kind;
                }
                let _ = tray.set_title(if title.is_empty() { None::<String> } else { Some(title) });
                let _ = handle.emit("status", s);
                thread::sleep(Duration::from_secs(2)); // every 2 s, so we do not hammer rclone's VFS cache lock
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while running J-MOUNT")
        // no AI socket outlives the app
        .run(|app, e| {
            match e {
                tauri::RunEvent::Exit => aichan::stop(),
                // a Dock click: bring back minimised J-MOUNT windows (never the popover). Not gated on
                // has_visible_windows: the menu-bar icon may count as a visible window. Buried windows come forward anyway.
                #[cfg(target_os = "macos")]
                tauri::RunEvent::Reopen { .. } => {
                    let mut first = None;
                    for (label, w) in app.webview_windows() {
                        if label == "popover" || !w.is_minimized().unwrap_or(false) { continue; }
                        let _ = w.unminimize(); let _ = w.show();
                        first.get_or_insert(w);
                    }
                    if let Some(w) = first { let _ = w.set_focus(); }
                }
                _ => {}
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The mount's own name in the mount table, or the plain mount command's "localhost:/" (compatibility mode).
    #[test] fn compatibility_mode_is_seen_in_the_mount_table() {
        let t = "/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)\n\
                 J-MOUNT:/Photos on /Users/x/Mounts/Photos (nfs, nodev, nosuid, mounted by x)\n\
                 localhost:/ on /Users/x/Mounts/Share 2 (nfs, nodev, nosuid, mounted by x)\n\
                 J-MOUNT:/Share on /Users/x/Mounts/Share (nfs, nodev, nosuid, mounted by x)\n\
                 J-MOUNT:/日本 (x) on /Users/x/Mounts/日本 (x) (nfs, nodev, nosuid, mounted by x)\n";
        assert_eq!(mount_source(t, "/Users/x/Mounts/Photos"), Some("J-MOUNT:/Photos"));
        assert!(!compat_mode(t, "/Users/x/Mounts/Photos"));
        assert!(compat_mode(t, "/Users/x/Mounts/Share 2"), "fallback: the plain mount command");
        assert!(!compat_mode(t, "/Users/x/Mounts/Share"), "not confused with \"Share 2\"");
        assert!(!compat_mode(t, "/Users/x/Mounts/日本 (x)"), "a name with \" (\" in it");
        assert!(!compat_mode(t, "/Users/x/Mounts/Off"), "not mounted: no warning");
        assert!(!compat_mode(t, ""));
        assert_eq!(compat_note("Photos"), "Photos connected in compatibility mode. Finder favourites may not work right. Switch it off and on to try again.");
    }
    /// What our rclone noted as deleted becomes history: a folder is one line, apps' temporary files and files that
    /// were only replaced are left out.
    #[test] fn deletions_become_history_lines() {
        let l = |name: &str, size: u64, dir: bool| json!({"ts": 100, "name": name, "size": size, "dir": dir}).to_string();
        let raw = [l("shoot/a.jpg", 5, false), l("shoot/sub/b.jpg", 7, false), l("shoot/sub", 0, true), l("shoot/.DS_Store", 6148, false), l("shoot", 0, true),
            l("one.psd", 9, false), l("x/Jens2026_tmp1643643299", 0, false), l("x/.dat.nosync8BCC.gdn35E", 1, false), l("x/report.docx.sb-1a2b3c4d-XyZ", 1, false),
            l("x/~$letter.docx", 1, false), l("x/.nfs.200f.1234", 1, false), l("x/TemporaryItems/y", 1, false), l("x/TemporaryItems", 0, true),
            l("replaced.jpg", 3, false), l("notes_tmp.txt", 2, false), l("summer_tmp2", 2, false), "not a line".to_string()].join("\n");
        let got = deletion_lines("m3", "Share", &raw, |n| n == "replaced.jpg");
        assert_eq!(got.iter().map(|e| e["name"].as_str().unwrap()).collect::<Vec<_>>(), ["shoot", "one.psd", "notes_tmp.txt", "summer_tmp2"]);
        assert_eq!((got[0]["folder"].as_bool(), got[0]["files"].as_u64(), got[0]["size"].as_u64()), (Some(true), Some(2), Some(12)));
        assert_eq!((got[1]["folder"].as_bool(), got[1]["dir"].as_str(), got[1]["mount"].as_str(), got[1]["ts"].as_i64()), (None, Some("del"), Some("Share"), Some(100)));
        // a deletion line must not count as "this transfer is written already"
        assert!(seen_from(&got[1].to_string()).is_empty());
    }
    /// History comes from rclone's list of finished transfers: the app's look every 2 s misses anything quicker (saving
    /// a picture onto a server in the local network took 91 ms and left no trace).
    #[test] fn every_finished_transfer_gets_into_the_history_once() {
        let at = |s: &str| format!("2026-12-13T14:{s}+09:00");
        let up = |n: &str, t: &str| json!({"what": "transferring", "name": n, "size": 440053, "bytes": 440053, "checked": false, "error": "", "completed_at": at(t), "srcFs": ":local:/cache", "dstFs": "r:share"});
        let down = |n: &str, bytes: u64, t: &str| json!({"what": "transferring", "name": n, "size": 900000, "bytes": bytes, "checked": false, "error": "", "completed_at": at(t), "srcFs": "r:share"});
        let mut failed = up("a/failed.jpg", "31:50.1"); failed["error"] = json!("no space");
        let mut checked = up("a/checked.jpg", "31:50.2"); checked["checked"] = json!(true);
        let mut deleted = up("a/gone.jpg", "31:50.3"); deleted["what"] = json!("deleting");
        let done = vec![down("a/whole.jpg", 900000, "31:49.6"), up("a/save.jpg", "28:59.768825"), down("a/peek.psd", 4096, "31:49.7"),
            down("a/slow.jpg", 557056, "31:51.9"), down("a/.DS_Store", 900000, "31:52"), failed, checked, deleted];
        let shown = HashSet::from(["m3|a/slow.jpg".to_string()]);
        let mut seen = HashSet::new();
        let names = |v: &[Value]| v.iter().map(|e| e["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let got = newly_finished("m3", "Share", &done, &shown, &mut seen);
        assert_eq!(names(&got), ["a/save.jpg", "a/whole.jpg", "a/slow.jpg"], "in the order they finished; a peek at a file is no download");
        assert_eq!((got[0]["dir"].as_str(), got[1]["dir"].as_str(), got[0]["mount"].as_str()), (Some("up"), Some("down"), Some("Share")));
        assert_eq!(got[0]["ts"].as_i64(), parse_rfc3339(&at("28:59")), "the time it finished, not the time we looked");
        assert!(newly_finished("m3", "Share", &done, &shown, &mut seen).is_empty(), "each only once");
        assert_eq!(names(&newly_finished("m3", "Share", &[up("a/save.jpg", "40:00.5")], &shown, &mut seen)), ["a/save.jpg"], "saved again is a new line");
        // after the app restarts, what is in the history file is not written a second time (old lines carry only "ts")
        let file = format!("{}\n{}\n", got[0], json!({"mountId": "m3", "name": "a/whole.jpg", "ts": parse_rfc3339(&at("31:49")).unwrap() + 3}));
        let mut seen = seen_from(&file);
        assert_eq!(names(&newly_finished("m3", "Share", &done, &shown, &mut seen)), ["a/slow.jpg"]);
    }
    /// An update of the app brings a new rclone: it must replace the old copy, by renaming (writing into a running
    /// program's file makes macOS kill it), and an unchanged one must be left alone.
    #[test] fn a_changed_rclone_replaces_the_old_copy() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = std::env::temp_dir().join(format!("jm-bin-{}", std::process::id())); std::fs::create_dir_all(&dir).unwrap();
        let (src, dst) = (dir.join("src"), dir.join("dst"));
        std::fs::write(&src, b"one").unwrap(); install_copy(&src, &dst);
        assert_eq!(std::fs::read(&dst).unwrap(), b"one");
        assert_eq!(std::fs::metadata(&dst).unwrap().permissions().mode() & 0o777, 0o755);
        let first = std::fs::metadata(&dst).unwrap().ino();
        install_copy(&src, &dst);
        assert_eq!(std::fs::metadata(&dst).unwrap().ino(), first, "unchanged: not copied again");
        let running = std::fs::File::open(&dst).unwrap();
        std::fs::write(&src, b"two").unwrap(); install_copy(&src, &dst);
        assert_eq!(std::fs::read(&dst).unwrap(), b"two");
        assert_eq!(std::io::read_to_string(running).unwrap(), "one", "the old file stays whole for whoever has it open");
        std::fs::remove_dir_all(&dir).unwrap();
    }
    /// Dragging drives into a new order keeps every entry whole; a mount the panel did not know of stays at the end.
    /// Sandbox HOME, so it runs on its own: cargo test e2e_order_mounts -- --ignored
    #[test] #[ignore] fn e2e_order_mounts() {
        let home = std::env::temp_dir().canonicalize().unwrap().join(format!("jm-order-{}", std::process::id()));
        std::env::set_var("HOME", &home); ensure_dirs();
        write_json(&mounts_file(), &json!([{"id": "m1", "name": "A", "dir": "/x/A", "remote": "r1", "settings": {"cacheMaxGB": 5}},
            {"id": "m2", "name": "B", "dir": "/x/B", "remote": "r2"}, {"id": "m3", "name": "C", "dir": "/x/C", "remote": "r3"},
            {"id": "m4", "name": "D", "dir": "/x/D", "remote": "r4"}])).unwrap();
        order_mounts(vec!["m3".into(), "nope".into(), "m1".into(), "m2".into()]).unwrap();
        let got = read_json(&mounts_file()).unwrap();
        let ids: Vec<&str> = got.as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["m3", "m1", "m2", "m4"]);
        assert_eq!((got[1]["remote"].as_str(), got[1]["settings"]["cacheMaxGB"].as_u64()), (Some("r1"), Some(5)));
        let _ = std::fs::remove_dir_all(&home);
    }
    /// Clear cache for real, in a sandbox: HOME points at a temp folder, the "drive" is a local folder (no network, no
    /// Google Drive, none of the user's drives). Mounts over NFS like the app does.
    /// Run: JM_RCLONE=<path to rclone> cargo test e2e_clear_cache -- --ignored --nocapture
    #[test] #[ignore] fn e2e_clear_cache() {
        let rclone_bin = std::env::var("JM_RCLONE").expect("set JM_RCLONE");
        let tmp = std::env::temp_dir().join("jm-cache-e2e"); let _ = std::fs::create_dir_all(&tmp);
        let home = tmp.canonicalize().unwrap().join(format!("h{}", std::process::id()));
        std::env::set_var("HOME", &home);
        ensure_dirs();
        let remote = home.join("remote"); std::fs::create_dir_all(&remote).unwrap();
        std::os::unix::fs::symlink(&rclone_bin, rclone()).unwrap();
        std::fs::write(data_dir().join("config/rclone.conf"), format!("[jmtest]\ntype = alias\nremote = {}\nroot_folder_id = sandbox\n", remote.display())).unwrap();
        let id = "jmt9"; let dir = mounts_dir().join("CacheTest"); let mdir = dir.to_string_lossy().to_string();
        let conf = |flags: &str| write_json(&mounts_file(), &json!([{"id": id, "name": "CacheTest", "dir": mdir, "remote": "jmtest", "rc_port": 5599,
            "rootFolderId": "sandbox", "settings": {"minFreeGB": 1, "connectAtLogin": false, "extraFlags": flags}}])).unwrap();
        let wait = |what: &str, f: &dyn Fn() -> bool| { for _ in 0..90 { if f() { return; } thread::sleep(Duration::from_secs(1)); } panic!("timed out: {what}"); };
        let cache = data_dir().join(format!("cache/{id}"));
        let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();

        // where rclone keeps the cached copy of remote/waiting.bin (the alias resolves to the local path)
        let kept = || PathBuf::from(format!("{}/vfs/local{}/waiting.bin", cache.display(), remote.display()));
        // 1) everything uploaded: the clear goes through, the mount comes back, the file is still on the "drive"
        conf("");
        toggle_mount(id.into(), true).unwrap();
        wait("mount", &|| is_mounted(&mdir));
        std::fs::write(dir.join("photo.bin"), &data).unwrap();
        wait("upload", &|| remote.join("photo.bin").exists() && cache_meta(&cache).0 == 0);
        cache_forget(id); assert!(cache_info(id).0 >= 3_000_000, "cache should hold the file");
        let freed = clear_cache_now(id).expect("clear should work");
        println!("freed {freed} bytes");
        assert!(freed >= 3_000_000);
        cache_forget(id); assert!(cache_info(id).0 < 1_000_000, "cache should be empty");
        wait("remount", &|| is_mounted(&mdir));
        assert_eq!(std::fs::read(dir.join("photo.bin")).unwrap(), data, "file must still read back through the mount");
        assert_eq!(std::fs::read(remote.join("photo.bin")).unwrap(), data);

        // 2) a file that has not been uploaded: the clear refuses, the file stays in the cache, the mount stays connected
        disconnect_wait(id.into()).unwrap(); wait("unmount", &|| !is_mounted(&mdir));
        conf("--vfs-write-back 1h");
        toggle_mount(id.into(), true).unwrap();
        wait("mount 2", &|| is_mounted(&mdir));
        std::fs::write(dir.join("waiting.bin"), &data).unwrap();
        wait("dirty", &|| cache_meta(&cache).0 == 1);
        let e = clear_cache_now(id).expect_err("clear must refuse");
        println!("refused: {e}");
        assert!(e.starts_with("1 file(s) have not reached Google Drive"));
        assert!(is_mounted(&mdir), "drive must stay connected");
        assert_eq!(std::fs::read(kept()).unwrap(), data, "the waiting file must still be in the cache");
        assert!(!remote.join("waiting.bin").exists());

        // 3) the same waiting file, drive off: still refuses
        disconnect_wait(id.into()).unwrap(); wait("unmount 2", &|| !is_mounted(&mdir));
        assert!(clear_cache_now(id).is_err());
        assert_eq!(std::fs::read(kept()).unwrap(), data);
        assert!(!supervisor_running(id));
        println!("sandbox: {}", home.display());
    }
    /// A non-Google type mounts through the supervisor with no fence, its own volume name and no warm-up. Same sandbox as above.
    /// Run: JM_RCLONE=<path to rclone> cargo test e2e_non_drive_mounts -- --ignored --nocapture   (not together with e2e_clear_cache: both set HOME)
    #[test] #[ignore] fn e2e_non_drive_mounts() {
        let rclone_bin = std::env::var("JM_RCLONE").expect("set JM_RCLONE");
        let tmp = std::env::temp_dir().join("jm-cache-e2e"); let _ = std::fs::create_dir_all(&tmp);
        let home = tmp.canonicalize().unwrap().join(format!("n{}", std::process::id()));
        std::env::set_var("HOME", &home);
        ensure_dirs();
        let remote = home.join("remote"); std::fs::create_dir_all(&remote).unwrap();
        std::os::unix::fs::symlink(&rclone_bin, rclone()).unwrap();
        std::fs::write(rconf(), format!("[jmother]\ntype = alias\nremote = {}\n", remote.display())).unwrap(); // no root_folder_id: a Google fence would refuse
        let id = "jmt8"; let mdir = mounts_dir().join("Other - Drive- 日本").to_string_lossy().to_string();
        write_json(&mounts_file(), &json!([{"id": id, "name": "Other / Drive: 日本", "provider": "alias", "dir": mdir, "remote": "jmother", "rc_port": 5598,
            "settings": {"minFreeGB": 1, "connectAtLogin": false}}])).unwrap();
        assert_eq!(load_all()[0]["service"], "the server"); assert_eq!(load_all()[0]["caps"]["link"], false);
        let wait = |what: &str, f: &dyn Fn() -> bool| { for _ in 0..90 { if f() { return; } thread::sleep(Duration::from_secs(1)); } panic!("timed out: {what}"); };
        std::fs::create_dir_all(&mdir).unwrap();
        toggle_mount(id.into(), true).unwrap();
        wait("mount", &|| is_mounted(&mdir));
        std::fs::write(PathBuf::from(&mdir).join("hello.txt"), b"hello").unwrap();
        wait("file arrives", &|| std::fs::read(remote.join("hello.txt")).map(|b| b == b"hello").unwrap_or(false));
        let log = std::fs::read_to_string(data_dir().join(format!("logs/supervise-{id}.log"))).unwrap_or_default();
        assert!(!log.contains("pre-warming") && !log.contains("fence check failed"), "{log}");
        disconnect_wait(id.into()).unwrap(); wait("unmount", &|| !is_mounted(&mdir));
        println!("sandbox: {}", home.display());
    }
    #[test] fn rclone_times() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("2026-12-12T21:52:58.850776+09:00"), Some(1797079978));
        assert_eq!(parse_rfc3339("2024-02-29T12:00:00-05:00"), Some(1709226000));
        assert_eq!(parse_rfc3339("nonsense"), None);
    }
    #[test] fn lan_block_decides_who_reconnects() {
        assert_eq!(lan_block_action(false, 0, None), LanAction::Reconnect);
        assert_eq!(lan_block_action(false, 0, Some(900)), LanAction::Reconnect);
        assert_eq!(lan_block_action(false, 0, Some(899)), LanAction::Wait);
        assert_eq!(lan_block_action(false, 3, None), LanAction::Wait);          // files waiting: never disconnect
        assert_eq!(lan_block_action(true, 3, None), LanAction::Wait);
        assert_eq!(lan_block_action(true, 0, None), LanAction::TellUser);       // own rclone blocked: permission is off
        assert_eq!(lan_block_action(true, 0, Some(5000)), LanAction::TellUser);
    }
    #[test] fn cache_meta_counts_waiting_files() {
        let d = std::env::temp_dir().join(format!("jm-cache-test-{}", std::process::id()));
        std::fs::create_dir_all(d.join("vfsMeta/a/b")).unwrap();
        std::fs::write(d.join("vfsMeta/a/one"), r#"{"ATime":"2026-12-12T21:52:58+09:00","Dirty":false}"#).unwrap();
        std::fs::write(d.join("vfsMeta/a/b/two"), r#"{"ATime":"2026-12-12T23:00:00+09:00","Dirty":true}"#).unwrap();
        assert_eq!(cache_meta(&d), (1, 1797079978));
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn an_eject_counts_only_in_its_own_boot() {
        let d = std::env::temp_dir().join(format!("jm-eject-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let boot = boot_time();
        assert!(boot.parse::<u64>().unwrap() > 1_600_000_000, "boot time {boot}");
        std::fs::write(d.join("m1.ejected"), format!("{boot}\n")).unwrap();
        assert!(ejected_in(&d, "m1", &boot), "ejected in this boot: stays off");
        assert!(d.join("m1.ejected").exists());
        // a mark from an earlier boot (logout/restart unmounted the mount): ignored and removed, the mount connects at start
        std::fs::write(d.join("m2.ejected"), "1700000000\n").unwrap();
        assert!(!ejected_in(&d, "m2", &boot));
        assert!(!d.join("m2.ejected").exists());
        std::fs::write(d.join("m3.ejected"), "").unwrap(); // no boot time in it
        assert!(!ejected_in(&d, "m3", &boot) && !d.join("m3.ejected").exists());
        assert!(!ejected_in(&d, "m4", &boot), "no mark");
        std::fs::write(d.join("m5.ejected"), "1700000000").unwrap();
        assert!(!ejected_in(&d, "m5", ""), "boot time unknown: never kept off");
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn a_drive_is_not_mounted_because_a_longer_name_is() {
        let t = "/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)\nlocalhost:/ on /Users/x/Mounts/Drive 2 (nfs, nodev, nosuid, mounted by x)\n\
                 localhost:/ on /Users/x/Mounts/Photos (NAS) (nfs, nodev, nosuid, mounted by x)\nlocalhost:/ on /Users/x/Mounts/[Client] 写真 (nfs, nodev, nosuid, mounted by x)\n";
        assert!(in_mount_table(t, "/Users/x/Mounts/Drive 2"));
        assert!(!in_mount_table(t, "/Users/x/Mounts/Drive"), "\"Drive\" is off while \"Drive 2\" is on");
        assert!(in_mount_table(t, "/Users/x/Mounts/Photos (NAS)") && !in_mount_table(t, "/Users/x/Mounts/Photos"));
        assert!(in_mount_table(t, "/Users/x/Mounts/[Client] 写真"));
        assert!(in_mount_table(t, "/") && !in_mount_table(t, "") && !in_mount_table(t, "/Users/x/Mounts") && !in_mount_table("", "/Users/x/Mounts/Drive"));
        // since 2026-12-16 each mount has its own name, "J-MOUNT:/<name>" (docs/rclone-build.md)
        let jp = "\u{5199}\u{771f}\u{30ab}\u{3099}"; // 写真ガ, decomposed (NFD) as macOS file names can be
        let t = format!("J-MOUNT:/Share on /Users/x/Mounts/Share (nfs, nodev, nosuid, mounted by x)\n\
                 J-MOUNT:/Pics (NAS) on /Users/x/Mounts/Pics (NAS) (nfs, nodev, nosuid, mounted by x)\n\
                 J-MOUNT:/X (J-MOUNT) on /Users/x/Mounts/X (J-MOUNT) (nfs, nodev, nosuid, mounted by x)\n\
                 J-MOUNT:/{jp} on /Users/x/Mounts/{jp} (nfs, nodev, nosuid, mounted by x)\n");
        let t = t.as_str();
        assert!(in_mount_table(t, "/Users/x/Mounts/Share") && !in_mount_table(t, "/Users/x/Mounts/Shar"));
        assert!(in_mount_table(t, "/Users/x/Mounts/Pics (NAS)") && !in_mount_table(t, "/Users/x/Mounts/Pics"));
        assert!(in_mount_table(t, "/Users/x/Mounts/X (J-MOUNT)") && !in_mount_table(t, "/Users/x/Mounts/X"));
        assert!(in_mount_table(t, &format!("/Users/x/Mounts/{jp}")) && !in_mount_table(t, &format!("/Users/x/Mounts/{jp} 2")));
        assert!(!in_mount_table(t, "J-MOUNT:/Share") && !in_mount_table(t, "/Share"), "the source is not a folder");
    }
    #[test] fn a_shortcut_never_leaves_its_drive() {
        let d = "/Users/x/Mounts/Drive";
        assert_eq!(shortcut_target(d, ""), Some(PathBuf::from(d)));
        assert_eq!(shortcut_target(d, "2025/+2025-04-06 - 還暦"), Some(PathBuf::from("/Users/x/Mounts/Drive/2025/+2025-04-06 - 還暦")));
        assert_eq!(shortcut_target(d, "/Applications/Calculator.app"), Some(PathBuf::from("/Users/x/Mounts/Drive/Applications/Calculator.app")), "an absolute path stays inside the mount");
        assert_eq!(shortcut_target(d, "a/../../.."), None); assert_eq!(shortcut_target(d, "//../x"), None); assert_eq!(shortcut_target("", "a"), None);
    }
    #[test] fn a_shortcut_opens_only_plain_folders() {
        let d = std::env::temp_dir().join(format!("jm-open-test-{}", std::process::id()));
        for f in ["Shoot 2025.04", "Tool.app/Contents", "Odd/Contents", "Setup.PKG"] { std::fs::create_dir_all(d.join(f)).unwrap(); }
        std::fs::write(d.join("run.command"), "").unwrap();
        assert!(opens_as_folder(&d.join("Shoot 2025.04")));
        for f in ["Tool.app", "Odd", "Setup.PKG", "run.command", "missing"] { assert!(!opens_as_folder(&d.join(f)), "{f} is only shown"); }
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn waiting_files_are_found_without_grep() {
        let d = std::env::temp_dir().join(format!("jm-dirty-test-{}", std::process::id()));
        std::fs::create_dir_all(d.join("vfsMeta/a/b")).unwrap();
        std::fs::write(d.join("vfsMeta/a/done"), r#"{"ATime":"2026-12-12T21:52:58+09:00","Dirty":false}"#).unwrap();
        std::fs::write(d.join("vfsMeta/a/b/compact"), r#"{"Dirty":true}"#).unwrap();
        std::fs::write(d.join("vfsMeta/a/b/spaced"), "{\n\t\"Dirty\": true\n}").unwrap();
        std::fs::write(d.join("vfsMeta/a/cut-off"), "{\n\t\"Dirty\": true,\n\t\"Size\": 1").unwrap();
        assert_eq!(dirty_files(&d), ["a/b/compact", "a/b/spaced", "a/cut-off"]);
        assert!(dirty_files(&d.join("nothing-here")).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn json_is_written_whole_and_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("jm-write-test-{}", std::process::id())); std::fs::create_dir_all(&d).unwrap();
        // write_json makes the data folder's config/ too: under a HOME of its own, never another test's or the real one
        let _g = crate::actions::tests::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("HOME", d.join("home"));
        let f = d.join("oauth.json");
        write_json(&f, &json!({"a": 1})).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        write_json(&f, &json!({"a": 2})).unwrap();
        assert_eq!(read_json(&f).unwrap()["a"], 2);
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(&d).unwrap().filter(|e| e.as_ref().unwrap().file_name() != "home").count(), 1, "no temporary file is left behind");
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test]
    fn shortcut_link_round_trips_awkward_names() {
        let rel = "2025/+2025-04-06 - 還暦 & <Co>";
        let x = shortcut_plist("m2", rel);
        let url = x.split("<string>").nth(1).unwrap().split("</string>").next().unwrap().replace("&amp;", "&");
        assert!(!url.contains('<') && !url.contains(' '));
        let q = url.strip_prefix("jmount://open?").unwrap();
        assert_eq!(query_param(q, "id"), "m2");
        assert_eq!(query_param(q, "rel"), rel);
    }
    #[test]
    fn query_param_keeps_plus_and_decodes_percent() {
        let q = "path=/Users/x/Mounts/Photo%20Archive/2025/+2025-04-06%20-%20%E9%82%84%E6%9A%A6&template=t1";
        assert_eq!(query_param(q, "path"), "/Users/x/Mounts/Photo Archive/2025/+2025-04-06 - 還暦");
        assert_eq!(query_param(q, "template"), "t1");
        assert_eq!(query_param(q, "missing"), "");
        assert_eq!(query_param("path=100%25%2B%26.txt", "path"), "100%+&.txt");
        assert_eq!(query_param("path=bad%zz%4", "path"), "bad%zz%4"); // malformed escapes pass through, no panic
    }
    #[cfg(unix)]
    #[test]
    fn detached_child_leads_its_own_session() {
        let mut c = Command::new("sleep"); c.arg("5");
        detach(&mut c);
        let mut ch = c.spawn().unwrap();
        let (sid, mine) = unsafe { (libc::getsid(ch.id() as i32), libc::getsid(0)) };
        let _ = ch.kill(); let _ = ch.wait();
        assert_eq!(sid, ch.id() as i32); // session leader → not in J-MOUNT's session or process group
        assert_ne!(sid, mine);
    }
    #[test]
    fn saving_settings_keeps_setup_state() {
        let stored = json!({"setupDone": true, "setupRev": 1, "wantFinderExt": false, "notifications": true, "keepMountsOnQuit": true});
        let m = merge_app(stored, &json!({"notifications": false, "keepMountsOnQuit": false, "cacheDir": "/x", "rcloneVersion": "v"}));
        assert_eq!(m["setupDone"], true); assert_eq!(m["setupRev"], 1); assert_eq!(m["wantFinderExt"], false);
        assert_eq!(m["notifications"], false); assert_eq!(m["keepMountsOnQuit"], false);
        assert!(m.get("cacheDir").is_none() && m.get("rcloneVersion").is_none());
    }
    #[test]
    fn setup_guide_opens_only_when_needed() {
        let done = json!({"setupDone": true});
        assert_eq!(setup_reason(&json!({}), "none", "on"), Some("first"));
        assert_eq!(setup_reason(&done, "ok", "on"), None);
        assert_eq!(setup_reason(&done, "none", "on"), None);
        assert_eq!(setup_reason(&done, "denied", "on"), Some("repair"));
        assert_eq!(setup_reason(&done, "ok", "off"), Some("repair"));
        assert_eq!(setup_reason(&done, "ok", "missing"), Some("repair"));
        assert_eq!(setup_reason(&json!({"setupDone": true, "wantFinderExt": false}), "ok", "off"), None);
        assert_eq!(setup_reason(&json!({"setupDone": true, "setupRev": 0}), "ok", "on"), Some("update"));
    }
    #[test]
    fn root_id_prefers_folder_then_shared_drive_then_my_drive() {
        assert_eq!(root_id(&json!({"rootFolderId": "F", "teamDrive": "D"})), ("F".to_string(), false));
        assert_eq!(root_id(&json!({"rootFolderId": "", "teamDrive": "D"})), ("D".to_string(), true));
        assert_eq!(root_id(&json!({})), ("root".to_string(), false));
    }
}
