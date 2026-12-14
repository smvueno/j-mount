//! Secrets in: how a password reaches J-MOUNT from an AI program (docs/plans/2026-12-14-ai-tool.md, section 4, step 5).
//!
//! A secret field is exactly one of
//! - `{"from":"file","path":"/abs/file","delete":true}`: the app reads a private file of this user (owned by the user,
//!   no access for group or others, not a link, one name only, at most 4 KB, not one of J-MOUNT's own files). One newline
//!   at the end is dropped. `delete` removes it after reading, and only in a temporary folder.
//! - `{"from":"user"}`: the app asks the user in its own small window; the AI program never sees what is typed.
//!   Cancel, closing the window or 2 minutes without an answer = `denied`.
//! - `{"from":"value","value":"…"}`: the AI program passes it (then it went through the AI's conversation; the default
//!   an AI is told to use is file or user, user decision 2026-12-14).
//!
//! From here a secret takes the path that exists (conn: request body to a short-lived `rclone rcd`; the Google key:
//! config/oauth.json, mode 600). It is never a process argument, and never in an answer, an error sentence, a log or the
//! audit log (aichan blanks it).

use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};
use tauri::Manager;

const MAX_SECRET: usize = 4096;
/// How long the user has to type a password.
const ASK_TIME: Duration = Duration::from_secs(120);
/// The password window's name in the window table (main.rs).
const WIN: &str = "secret";

/// An error: (protocol code, one plain sentence). Never carries the secret.
pub type Fail = (&'static str, String);

/// Shape check only (nothing is read, nobody is asked): for the input check before an action starts.
pub fn check_spec(v: &Value) -> Result<(), String> {
    const FORMS: &str = "A secret is {\"from\":\"file\",\"path\":\"/absolute/path\"} (with \"delete\":true to remove the file after reading), {\"from\":\"user\"} or {\"from\":\"value\",\"value\":\"…\"}.";
    let Some(o) = v.as_object() else { return Err(FORMS.into()) };
    let only = |extra: &[&str]| o.keys().all(|k| k == "from" || extra.contains(&k.as_str()));
    match o.get("from").and_then(Value::as_str) {
        Some("user") if only(&[]) => Ok(()),
        Some("value") if only(&["value"]) => match o.get("value").and_then(Value::as_str) {
            Some(s) if usable(s) => Ok(()),
            _ => Err("\u{201c}value\u{201d} must be the secret as text, not empty, at most 4096 bytes.".into()),
        },
        Some("file") if only(&["path", "delete"]) => {
            let p = o.get("path").and_then(Value::as_str).unwrap_or("");
            let path = Path::new(p);
            if p.contains('\0') || !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
                return Err("\u{201c}path\u{201d} must be an absolute path without \u{201c}..\u{201d}.".into());
            }
            if o.get("delete").is_some_and(|d| !d.is_boolean()) { return Err("\u{201c}delete\u{201d} must be true or false.".into()); }
            Ok(())
        }
        _ => Err(FORMS.into()),
    }
}
fn usable(s: &str) -> bool { !s.is_empty() && s.len() <= MAX_SECRET && !s.contains('\0') }

/// What the user is told when J-MOUNT asks: the field ("password") and what it is for (plain words, one line).
pub struct Ask { pub field: String, pub purpose: String }

/// The secret itself. Err: bad_input (shape, unreadable), refused (a file that is not private enough), denied (the user
/// did not type it), failed.
pub fn resolve(spec: &Value, ask: &Ask) -> Result<String, Fail> {
    check_spec(spec).map_err(|e| ("bad_input", e))?;
    match spec["from"].as_str() {
        Some("value") => Ok(spec["value"].as_str().unwrap_or("").to_string()),
        Some("file") => read_file(spec["path"].as_str().unwrap_or(""), spec["delete"].as_bool().unwrap_or(false)),
        _ => ask_user(ask, ASK_TIME),
    }
}

// ---------- from a file ----------
fn canon(p: &Path) -> Option<PathBuf> { std::fs::canonicalize(p).ok() }
/// The temporary folders a password file may be deleted from.
fn temp_dirs() -> Vec<PathBuf> { [std::env::temp_dir(), PathBuf::from("/tmp")].iter().filter_map(|d| canon(d)).collect() }

fn read_file(p: &str, delete: bool) -> Result<String, Fail> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let path = Path::new(p);
    let no = |m: &str| -> Fail { ("refused", m.to_string()) };
    // where it really is (the last part is never a link, checked on the opened file below)
    let Some(real) = canon(path) else { return Err(("bad_input", "The password file does not exist or cannot be reached.".into())) };
    if let Some(own) = canon(&crate::data_dir()) { if real.starts_with(own) { return Err(no("J-MOUNT does not use its own files as a password.")); } }
    // Only a temporary folder: a misled AI must not be able to send a private file (an SSH key, another app's token)
    // to a server as a "password". The AI writes the password to a temp file; there J-MOUNT may also delete it.
    let _ = delete;
    if !temp_dirs().iter().any(|t| real.starts_with(t)) {
        return Err(no("J-MOUNT only reads a password file from a temporary folder (/tmp or $TMPDIR). Put it there."));
    }
    // O_NOFOLLOW: a link is refused by the system itself; O_NONBLOCK: a pipe cannot make J-MOUNT wait
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).map_err(|e| {
        if e.raw_os_error() == Some(libc::ELOOP) { no("The password file is a link. Give the file itself.") }
        else { ("bad_input", "The password file cannot be opened.".to_string()) }
    })?;
    // the checks are made on the opened file, so it cannot be swapped between check and read
    let m = f.metadata().map_err(|_| ("bad_input", "The password file cannot be opened.".to_string()))?;
    if !m.file_type().is_file() { return Err(no("The password file is not a plain file.")); }
    if m.uid() != unsafe { libc::geteuid() } { return Err(no("The password file belongs to another user.")); }
    if m.mode() & 0o077 != 0 { return Err(no("Other users of this Mac can open the password file. Make it private first (chmod 600).")); }
    if m.nlink() != 1 { return Err(no("The password file has more than one name (a hard link). Give a file of its own.")); }
    if m.len() > MAX_SECRET as u64 { return Err(no("The password file is too big (at most 4096 bytes).")); }
    let mut raw = Vec::new();
    f.take(MAX_SECRET as u64 + 1).read_to_end(&mut raw).map_err(|_| ("bad_input", "The password file cannot be read.".to_string()))?;
    if raw.len() > MAX_SECRET { return Err(no("The password file is too big (at most 4096 bytes).")); }
    let mut s = String::from_utf8(raw).map_err(|_| ("bad_input", "The password file is not text.".to_string()))?;
    if s.ends_with('\n') { s.pop(); if s.ends_with('\r') { s.pop(); } }
    if !usable(&s) { return Err(("bad_input", "The password file is empty.".into())); }
    if delete {
        // only the file that was read: the same one still has this name
        let same = std::fs::symlink_metadata(path).is_ok_and(|n| n.dev() == m.dev() && n.ino() == m.ino());
        if !same || std::fs::remove_file(path).is_err() { return Err(no("The password file could not be deleted, so it was not used. Nothing was done.")); }
    }
    Ok(s)
}

// ---------- from the user ----------
struct Pending { req: String, field: String, purpose: String, client: String, answer: Option<Option<String>> }
static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
static ANSWERED: Condvar = Condvar::new();
static ONE_ASK: Mutex<()> = Mutex::new(());

enum Got { Typed(String), Cancelled, Timeout }

/// Ask the user in J-MOUNT's own window. The job this thread runs says `waiting_user` meanwhile.
/// Without the app (unit tests) no window opens and only `answer` can reply.
fn ask_user(ask: &Ask, max: Duration) -> Result<String, Fail> {
    let _one = ONE_ASK.lock().unwrap_or_else(|e| e.into_inner());
    let req = crate::safe::random_hex(16).map_err(|e| ("failed", e))?;
    let client = crate::aichan::current_client().unwrap_or_default();
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(Pending { req: req.clone(), field: ask.field.clone(), purpose: ask.purpose.clone(), client, answer: None });
    crate::aichan::set_current_state("waiting_user", &format!("Type the {} in J-MOUNT's window ({})", ask.field, ask.purpose));
    let app = crate::APP.get();
    if let Some(app) = app {
        if crate::open_named(app, WIN, &format!("req={req}")).is_err() {
            *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return Err(("failed", "J-MOUNT could not open its password window.".into()));
        }
    }
    let end = Instant::now() + max;
    let mut g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let got = loop {
        match g.as_ref().and_then(|p| p.answer.clone()) {
            Some(Some(v)) => break Got::Typed(v),
            Some(None) => break Got::Cancelled,
            None => {}
        }
        let now = Instant::now();
        if now >= end { break Got::Timeout; }
        // the window was closed without an answer (its close button, Escape)
        if app.is_some_and(|a| a.get_webview_window(WIN).is_none()) { break Got::Cancelled; }
        g = ANSWERED.wait_timeout(g, (end - now).min(Duration::from_millis(300))).unwrap_or_else(|e| e.into_inner()).0;
    };
    *g = None;
    drop(g);
    if let Some(app) = app {
        if let Some(w) = app.get_webview_window(WIN) { let _ = w.close(); }
        // gone before the next question may open a window of the same name
        let t = Instant::now();
        while app.get_webview_window(WIN).is_some() && t.elapsed() < Duration::from_secs(2) { std::thread::sleep(Duration::from_millis(50)); }
    }
    crate::aichan::set_current_state("running", &ask.purpose);
    match got {
        Got::Typed(v) => Ok(v),
        Got::Cancelled => Err(("denied", format!("The user cancelled typing the {} in J-MOUNT. Nothing was done.", ask.field))),
        Got::Timeout => Err(("denied", format!("The user did not type the {} in J-MOUNT within 2 minutes. Nothing was done.", ask.field))),
    }
}

/// The reply to the question `req`: `Some(text)` typed, `None` cancelled. A reply to an older question is ignored.
fn answer(req: &str, value: Option<String>) -> Result<(), String> {
    let mut g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    match g.as_mut() {
        Some(p) if p.req == req && p.answer.is_none() => {
            p.answer = Some(value.filter(|v| !v.is_empty()));
            ANSWERED.notify_all();
            Ok(())
        }
        _ => Err("This question is no longer open.".into()),
    }
}

/// What the password window shows. Only the password window may ask.
#[tauri::command]
pub fn secret_prompt(window: tauri::WebviewWindow, req: String) -> Result<Value, String> {
    if window.label() != WIN { return Err("Not this window.".into()); }
    let g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    match g.as_ref() {
        Some(p) if p.req == req => Ok(json!({"field": p.field, "purpose": p.purpose, "client": p.client})),
        _ => Err("This question is no longer open.".into()),
    }
}
/// The password window's reply: the typed text, or none (Cancel). Only the password window may answer.
#[tauri::command]
pub fn secret_answer(window: tauri::WebviewWindow, req: String, value: Option<String>) -> Result<(), String> {
    if window.label() != WIN { return Err("Not this window.".into()); }
    if value.as_deref().is_some_and(|v| !usable(v)) { return Err("Type the password (at most 4096 bytes).".into()); }
    answer(&req, value)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::actions::tests::HOME_LOCK;
    use std::os::unix::fs::PermissionsExt;

    /// The open question's id, for a test that plays the user (waits until there is one).
    pub(crate) fn wait_question(max: Duration) -> Option<(String, String, String)> {
        let t = Instant::now();
        while t.elapsed() < max {
            if let Some(p) = PENDING.lock().unwrap().as_ref() { return Some((p.req.clone(), p.field.clone(), p.purpose.clone())); }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }
    /// Play the user: type `value` (None = Cancel) into the next question.
    pub(crate) fn reply(value: Option<&str>) { let (req, _, _) = wait_question(Duration::from_secs(10)).expect("a question"); answer(&req, value.map(String::from)).unwrap(); }

    fn ask() -> Ask { Ask { field: "password".into(), purpose: "test".into() } }
    fn file_in(dir: &Path, name: &str, body: &[u8], mode: u32) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let p = dir.join(name);
        let _ = std::fs::remove_file(&p);
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        p
    }
    fn code(r: Result<String, Fail>) -> &'static str { r.err().map(|e| e.0).unwrap_or("ok") }

    #[test] fn shapes() {
        for good in [json!({"from": "user"}), json!({"from": "value", "value": "p w"}), json!({"from": "file", "path": "/a/b"}), json!({"from": "file", "path": "/a/b", "delete": true})] {
            assert!(check_spec(&good).is_ok(), "{good}");
        }
        for bad in [json!("pw"), json!({}), json!({"from": "env"}), json!({"from": "user", "value": "x"}), json!({"from": "value"}), json!({"from": "value", "value": ""}),
                    json!({"from": "value", "value": 5}), json!({"from": "value", "value": "x".repeat(4097)}), json!({"from": "value", "value": "a\u{0}b"}),
                    json!({"from": "file"}), json!({"from": "file", "path": "rel/x"}), json!({"from": "file", "path": "/a/../b"}), json!({"from": "file", "path": "/a", "delete": "yes"}),
                    json!({"from": "file", "path": "/a", "value": "x"})] {
            let e = check_spec(&bad).unwrap_err();
            assert!(!e.contains("a\u{0}b") && !e.contains("xxxx"), "the error never repeats the value: {e}");
        }
        assert_eq!(resolve(&json!({"from": "value", "value": " p w \n"}), &ask()).unwrap(), " p w \n", "a value is taken as it is");
        assert_eq!(code(resolve(&json!({"from": "nope"}), &ask())), "bad_input");
    }

    #[test] fn from_a_file() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().canonicalize().unwrap().join(format!("jm-secret-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        // a private file: the text without its one newline at the end
        let ok = file_in(&tmp, "pw", b"s3cret pw\n", 0o600);
        let spec = |p: &Path| json!({"from": "file", "path": p.to_string_lossy()});
        assert_eq!(resolve(&spec(&ok), &ask()).unwrap(), "s3cret pw");
        assert_eq!(resolve(&spec(&file_in(&tmp, "crlf", b"a\r\n", 0o400)), &ask()).unwrap(), "a");
        assert_eq!(resolve(&spec(&file_in(&tmp, "two", b"a\n\n", 0o600)), &ask()).unwrap(), "a\n", "only one newline is dropped");
        assert!(ok.exists(), "kept without delete");
        // readable (or writable) by others, a link, a hard link, a folder, too big, empty, missing, not text
        assert_eq!(code(resolve(&spec(&file_in(&tmp, "open", b"x", 0o644)), &ask())), "refused");
        assert_eq!(code(resolve(&spec(&file_in(&tmp, "grp", b"x", 0o620)), &ask())), "refused");
        let link = tmp.join("link"); std::os::unix::fs::symlink(&ok, &link).unwrap();
        let e = resolve(&spec(&link), &ask()).unwrap_err();
        assert_eq!(e.0, "refused"); assert!(e.1.contains("link"), "{}", e.1);
        let hard = tmp.join("hard"); std::fs::hard_link(&ok, &hard).unwrap();
        assert_eq!(code(resolve(&spec(&hard), &ask())), "refused");
        std::fs::remove_file(&hard).unwrap();
        let dir = tmp.join("dir"); std::fs::create_dir_all(&dir).unwrap(); std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(code(resolve(&spec(&dir), &ask())), "refused");
        assert_eq!(code(resolve(&spec(&file_in(&tmp, "big", &[b'x'; 4097], 0o600)), &ask())), "refused");
        assert_eq!(resolve(&spec(&file_in(&tmp, "max", &[b'x'; 4096], 0o600)), &ask()).unwrap().len(), 4096);
        assert_eq!(code(resolve(&spec(&file_in(&tmp, "empty", b"\n", 0o600)), &ask())), "bad_input");
        assert_eq!(code(resolve(&spec(&tmp.join("missing")), &ask())), "bad_input");
        assert_eq!(code(resolve(&spec(&file_in(&tmp, "bin", &[0xff, 0xfe], 0o600)), &ask())), "bad_input");
        // delete: removed after reading, in a temporary folder only
        let gone = file_in(&tmp, "once", b"one-time", 0o600);
        assert_eq!(resolve(&json!({"from": "file", "path": gone.to_string_lossy(), "delete": true}), &ask()).unwrap(), "one-time");
        assert!(!gone.exists(), "deleted after reading");
        let outside = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("target/jm-secret-{}", std::process::id()));
        let keep = file_in(&outside, "pw", b"x", 0o600);
        assert_eq!(code(resolve(&json!({"from": "file", "path": keep.to_string_lossy(), "delete": true}), &ask())), "refused");
        assert!(keep.exists(), "never deleted outside a temporary folder");
        assert_eq!(code(resolve(&spec(&keep), &ask())), "refused", "never read outside a temporary folder (an SSH key, another app's token)");
        // J-MOUNT's own files are never a password
        let home = tmp.join("home"); std::env::set_var("HOME", &home); crate::ensure_dirs();
        let own = file_in(&crate::data_dir().join("config"), "rc.secret", b"x", 0o600);
        let e = resolve(&spec(&own), &ask()).unwrap_err();
        assert_eq!(e.0, "refused", "{}", e.1);
        let _ = std::fs::remove_dir_all(&outside);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test] fn from_the_user() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let a = Ask { field: "password".into(), purpose: "add the drive".into() };
        // typed
        let t = std::thread::spawn(|| reply(Some("typed pw")));
        assert_eq!(ask_user(&a, Duration::from_secs(10)).unwrap(), "typed pw");
        t.join().unwrap();
        assert!(PENDING.lock().unwrap().is_none(), "the question is closed");
        // a reply to another (old) question does nothing; Cancel = denied
        let t = std::thread::spawn(|| {
            let (req, field, purpose) = wait_question(Duration::from_secs(10)).unwrap();
            assert_eq!((field.as_str(), purpose.as_str()), ("password", "add the drive"));
            assert!(answer("0000", Some("x".into())).is_err());
            answer(&req, None).unwrap();
            assert!(answer(&req, Some("late".into())).is_err(), "answered once only");
        });
        let e = ask_user(&a, Duration::from_secs(10)).unwrap_err();
        t.join().unwrap();
        assert_eq!(e.0, "denied"); assert!(e.1.contains("cancelled"));
        // empty text counts as Cancel; no answer in time = denied
        let t = std::thread::spawn(|| reply(Some("")));
        assert_eq!(ask_user(&a, Duration::from_secs(10)).unwrap_err().0, "denied");
        t.join().unwrap();
        let e = ask_user(&a, Duration::from_millis(200)).unwrap_err();
        assert_eq!(e.0, "denied"); assert!(e.1.contains("2 minutes"));
        assert!(answer("anything", Some("x".into())).is_err(), "no open question");
        // inside a job the job says it waits for the user
        let job = crate::aichan::spawn_job("add", "running", |_| {
            let r = ask_user(&Ask { field: "password".into(), purpose: "add".into() }, Duration::from_secs(10));
            json!({"ok": r.is_ok()})
        });
        let q = wait_question(Duration::from_secs(10)).unwrap();
        let w = crate::aichan::job_wait(&job, Duration::from_millis(50));
        assert_eq!(w["result"]["state"], "waiting_user", "{w}");
        assert!(w["result"]["what"].as_str().unwrap().contains("password"));
        answer(&q.0, Some("pw".into())).unwrap();
        assert_eq!(crate::aichan::job_wait(&job, Duration::from_secs(10)), json!({"ok": true}));
    }
}
