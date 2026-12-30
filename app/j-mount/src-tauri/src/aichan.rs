//! The door for AI programs on this Mac (docs/plans/2026-12-14-ai-tool.md, steps 2 and 4).
//!
//! - **Channel.** App setting `aiAccess`: "off" (default) | "ask" | "trusted" (old true/false read as ask/off). On: a Unix socket `DATA_DIR/run/ai.sock`, mode 600. Each
//!   caller's user id is checked (`getpeereid`); anyone else is dropped. One JSON line in (at most 1 MB), one JSON line
//!   out. Off: no socket. No TCP port, so nothing on the network or in a browser page can reach it.
//! - **One change at a time.** Read-tier actions run at once; any other action takes the change slot or gets `busy`.
//!   A question to the user never holds the slot: an allowed change waits for the slot (up to 10 min, then `busy`).
//! - **Jobs.** A change runs in its own thread. If it is not done within 45 s (a prompt waiting for the user, a slow
//!   disconnect) the answer is `{"state":"waiting_user"|"running","job":"jN","what":…}` and `job.wait` picks it up later.
//!   `spawn_job` is the one mechanism for anything that waits (later: Google sign-in, uploads).
//! - **Confirm.** A call that asks (actions::effective_tier: level × action × arguments) shows J-MOUNT's own alert
//!   (front-most, Return = Cancel) saying who asks and what will happen, and at the same time stands in the waiting list
//!   (`ai_pending` / `ai_decide`, for the app's own pages only, never the socket). The first answer counts: the alert's
//!   or the list's. No answer in the alert's 2 minutes: the question stays in the list (job `waiting_user`) for 24 h,
//!   then `denied`. Only the user's click lets `actions::run_with(…, true)` run.
//! - **Audit log** `config/ai-log.jsonl` (mode 600): every request, written before its answer is sent, secrets blanked.
//!
//! This protects against an AI that is mistaken or misled. It is not a wall against a program of the same user that
//! wants to do harm: such a program can already read the data folder.

use crate::actions::{self, Tier};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_REQUEST: usize = 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// The whole request must have arrived by then (a caller sending one byte every few seconds is cut off).
const REQUEST_DEADLINE: Duration = Duration::from_secs(30);
const MAX_CONNECTIONS: usize = 16;
/// How long a change may take before the caller gets a job instead (answers stay within 50 s).
const INLINE_WAIT: Duration = Duration::from_secs(45);
/// How long the user has to answer a prompt.
const PROMPT_SECS: f64 = 120.0;
/// A question nobody answered stays in the waiting list this long, then it is `denied`.
const PENDING_KEEP_SECS: u64 = 24 * 3600;
/// At most this many questions wait at once (more: `busy`).
const MAX_PENDING: usize = 20;
/// An allowed change waits this long for another change to finish, then `busy`.
const SLOT_WAIT: Duration = Duration::from_secs(600);
/// Finished jobs are kept this long for `job.wait`, then dropped.
const JOB_KEEP: Duration = Duration::from_secs(300);
/// macOS limits a socket path to 104 bytes; stay well under it.
const MAX_SOCK_PATH: usize = 100;
const LOG_MAX: u64 = 2 * 1024 * 1024;

pub fn sock_path() -> PathBuf { crate::data_dir().join("run/ai.sock") }
fn log_path() -> PathBuf { crate::data_dir().join("config/ai-log.jsonl") }

// ---------- the socket: on, off ----------
struct Server { path: PathBuf, stop: Arc<AtomicBool> }
static SERVER: Mutex<Option<Server>> = Mutex::new(None);
/// Why AI access is on in the settings but has no socket (for the settings window).
static PROBLEM: Mutex<Option<String>> = Mutex::new(None);
#[allow(dead_code)] // read by the settings window (step 8)
pub fn problem() -> Option<String> { PROBLEM.lock().unwrap().clone() }

// ---------- the level ----------
/// How much an AI may do without asking (user decision 2026-12-14, plan section 9). Only the user raises it, in the app.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level { Off, Ask, Trusted }
impl Level { pub fn name(self) -> &'static str { match self { Level::Off => "off", Level::Ask => "ask", Level::Trusted => "trusted" } } }
/// The stored value as a level: the old switch reads true = ask, false = off; anything unknown = off.
pub fn level_of(v: &Value) -> Level {
    match v { Value::Bool(true) => Level::Ask, Value::String(s) if s == "ask" => Level::Ask, Value::String(s) if s == "trusted" => Level::Trusted, _ => Level::Off }
}
pub fn level() -> Level { level_of(&crate::app_settings()["aiAccess"]) }
/// At start: an old true/false in app.json is written as its level, once.
pub fn migrate() {
    let Some(mut a) = crate::read_json(&crate::app_file()) else { return };
    if a["aiAccess"].is_boolean() {
        a["aiAccess"] = json!(level_of(&a["aiAccess"]).name());
        let _ = crate::write_json(&crate::app_file(), &a);
    }
}
const OFF_SENTENCE: &str = "AI access to J-MOUNT is off. The user can turn it on in J-MOUNT \u{2192} App settings.";

/// Follow the setting: make the socket when `aiAccess` is ask or trusted, remove it when off (and say no to every
/// question still waiting). Called at start and after every save.
pub fn apply() {
    let on = level() != Level::Off;
    if !on { for p in take_all_pending() { deny(p, "off", "AI access was turned off in J-MOUNT. Nothing was done."); } }
    let mut g = SERVER.lock().unwrap();
    if on {
        if g.is_none() {
            match start() {
                Ok(s) => { *g = Some(s); *PROBLEM.lock().unwrap() = None; }
                Err(why) => {
                    eprintln!("AI access not started: {why}");
                    audit(&json!({"event": "not started", "why": why}));
                    *PROBLEM.lock().unwrap() = Some(why);
                }
            }
        }
    } else {
        if let Some(s) = g.take() { s.shutdown(); }
        remove_socket_file(&sock_path()); // a socket left by a crash
        *PROBLEM.lock().unwrap() = None;
    }
}
/// At quit: no socket outlives the app.
pub fn stop() { if let Some(s) = SERVER.lock().unwrap().take() { s.shutdown(); } }

fn path_fits(p: &Path) -> bool { p.as_os_str().len() < MAX_SOCK_PATH }

fn start() -> Result<Server, String> {
    let path = sock_path();
    if !path_fits(&path) {
        return Err(format!("The folder for J-MOUNT's data has too long a path for AI access ({} bytes, at most {}).", path.as_os_str().len(), MAX_SOCK_PATH - 1));
    }
    if let Some(dir) = path.parent() { std::fs::create_dir_all(dir).map_err(|e| e.to_string())?; }
    remove_socket_file(&path);
    let l = UnixListener::bind(&path).map_err(|e| format!("Could not make the AI access socket: {e}"))?;
    if let Err(e) = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)) {
        let _ = std::fs::remove_file(&path);
        return Err(format!("Could not protect the AI access socket: {e}"));
    }
    let stop = Arc::new(AtomicBool::new(false));
    let st = stop.clone();
    std::thread::spawn(move || {
        for c in l.incoming() {
            if st.load(Ordering::SeqCst) { break; }
            if let Ok(s) = c { std::thread::spawn(move || serve(s)); }
        }
    });
    Ok(Server { path, stop })
}
impl Server {
    fn shutdown(self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = UnixStream::connect(&self.path); // wakes the waiting accept, which then ends
        remove_socket_file(&self.path);
    }
}
/// Remove what is at `p` only if it is a socket (never anything else that might have that name).
fn remove_socket_file(p: &Path) {
    if std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_socket()) { let _ = std::fs::remove_file(p); }
}

// ---------- one connection ----------
/// Who is on the other end, as the system says (not as the request claims).
#[derive(Clone, Default)]
struct Peer { uid: Option<u32>, pid: Option<i32>, process: String }

fn peer_of(s: &UnixStream) -> Peer {
    let fd = s.as_raw_fd();
    let (mut uid, mut gid): (libc::uid_t, libc::gid_t) = (0, 0);
    let uid = if unsafe { libc::getpeereid(fd, &mut uid, &mut gid) } == 0 { Some(uid) } else { None };
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    let ok = unsafe { libc::getsockopt(fd, libc::SOL_LOCAL, libc::LOCAL_PEERPID, &mut pid as *mut _ as *mut libc::c_void, &mut len) } == 0;
    let pid = if ok && pid > 0 { Some(pid) } else { None };
    let process = pid.map(process_path).unwrap_or_default();
    Peer { uid, pid, process }
}
fn process_path(pid: i32) -> String {
    let mut buf = vec![0u8; 4096]; // PROC_PIDPATHINFO_MAXSIZE
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr() as *mut libc::c_void, buf.len() as u32) };
    if n <= 0 { return String::new(); }
    String::from_utf8_lossy(&buf[..n as usize]).to_string()
}
/// Only the user the app runs as may use the door. Unknown = no.
fn same_user(peer: Option<u32>, me: u32) -> bool { peer == Some(me) }

static OPEN: AtomicUsize = AtomicUsize::new(0);
struct Counted;
impl Drop for Counted { fn drop(&mut self) { OPEN.fetch_sub(1, Ordering::SeqCst); } }

fn serve(mut s: UnixStream) {
    let peer = peer_of(&s);
    if !same_user(peer.uid, unsafe { libc::geteuid() }) {
        audit(&json!({"event": "other user dropped", "uid": peer.uid, "pid": peer.pid}));
        return;
    }
    let _ = s.set_read_timeout(Some(READ_TIMEOUT));
    let _ = s.set_write_timeout(Some(READ_TIMEOUT));
    let _c = Counted;
    let answer = if OPEN.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
        err("busy", "J-MOUNT is answering too many requests at once. Try again in a moment.")
    } else {
        match read_frame(&mut s, MAX_REQUEST, REQUEST_DEADLINE) {
            Ok(line) => handle_line(&line, &peer),
            Err(Frame::TooLong) => {
                let a = err("bad_input", "The request is too long (at most 1 MB).");
                audit_req(&Ctx::of(&peer, "unknown"), "", &Value::Null, None, "not needed", &a, None);
                a
            }
            Err(Frame::Gone) => return,
        }
    };
    let mut out = answer.to_string().into_bytes();
    out.push(b'\n');
    let _ = s.write_all(&out);
    let _ = s.flush();
}

#[derive(Debug, PartialEq)]
enum Frame { TooLong, Gone }
/// One request line: the bytes before the first newline (or before the end, if the caller closed without one).
fn read_frame<R: Read>(r: &mut R, max: usize, deadline: Duration) -> Result<Vec<u8>, Frame> {
    let start = Instant::now();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        if start.elapsed() > deadline { return Err(Frame::Gone); }
        let n = match r.read(&mut chunk) { Ok(n) => n, Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue, Err(_) => return Err(Frame::Gone) };
        if n == 0 { return if buf.iter().all(u8::is_ascii_whitespace) { Err(Frame::Gone) } else { Ok(buf) }; }
        if let Some(i) = chunk[..n].iter().position(|&b| b == b'\n') {
            buf.extend_from_slice(&chunk[..i]);
            return if buf.len() > max { Err(Frame::TooLong) } else { Ok(buf) };
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > max { return Err(Frame::TooLong); }
    }
}

fn err(code: &str, msg: &str) -> Value { json!({"ok": false, "code": code, "error": msg}) }

/// What the audit log keeps about the caller.
#[derive(Clone)]
struct Ctx { client: String, pid: Option<i32>, process: String }
impl Ctx { fn of(p: &Peer, client: &str) -> Ctx { Ctx { client: client.into(), pid: p.pid, process: p.process.clone() } } }

/// The client's name as it calls itself: shown in prompts and the log, so short and plain.
fn clean_client(v: &Value) -> String {
    let s: String = v.as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(64).collect();
    let s = s.trim().to_string();
    if s.is_empty() { "an AI program".into() } else { s }
}

/// One request in, one answer out (the answer is final or a job handle).
fn handle_line(line: &[u8], peer: &Peer) -> Value {
    let unknown = Ctx::of(peer, "unknown");
    let Ok(req) = serde_json::from_slice::<Value>(line) else {
        let a = err("bad_input", "The request is not valid JSON.");
        audit_req(&unknown, "", &Value::Null, None, "not needed", &a, None);
        return a;
    };
    let ctx = Ctx::of(peer, &clean_client(&req["client"]));
    let action = req["action"].as_str().unwrap_or("").to_string();
    let args = match req.get("args") { None | Some(Value::Null) => json!({}), Some(a) => a.clone() };
    if req["v"] != 1 {
        let a = err("bad_input", "This J-MOUNT speaks version 1 of the request format (\"v\":1).");
        audit_req(&ctx, &action, &args, None, "not needed", &a, None);
        return a;
    }
    dispatch(&ctx, &action, &args, INLINE_WAIT)
}

fn dispatch(ctx: &Ctx, action: &str, args: &Value, inline: Duration) -> Value {
    sweep();
    // the socket goes when access is turned off; a request already on its way is answered the same
    if level() == Level::Off {
        let a = err("off", OFF_SENTENCE);
        audit_req(ctx, action, args, None, "not needed", &a, None);
        return a;
    }
    let tier = match actions::check(action, args) {
        Ok(t) => t,
        Err(a) => { audit_req(ctx, action, args, None, "not needed", &a, None); return a; }
    };
    // cancelling a sign-in must work while the sign-in itself holds the change slot
    if tier == Tier::Read || action == "signin.cancel" {
        let a = actions::run(action, args);
        audit_req(ctx, action, args, Some(tier), "not needed", &a, None);
        return a;
    }
    let (prompt, short) = describe(action, args, &ctx.client);
    if tier == Tier::Confirm { return ask_job(ctx, action, args, prompt, short, inline); }
    let Some(slot) = ChangeSlot::take() else {
        let a = err("busy", "J-MOUNT is doing another change for an AI program. Try again when it is done.");
        audit_req(ctx, action, args, Some(tier), "not needed", &a, None);
        return a;
    };
    let (c2, act, a2) = (ctx.clone(), action.to_string(), args.clone());
    let job = spawn_job(&cap(&short), "running", move |h| {
        let _slot = slot; // the change slot is free again when the job ends
        HERE.with(|x| x.borrow_mut().1 = c2.client.clone()); // who asks, for a password window (secrets.rs)
        let answer = actions::run(&act, &a2);
        note_done(&c2.client, &act, tier, &short, &answer);
        audit_req(&c2, &act, &a2, Some(tier), "not needed", &answer, Some(&h.id));
        answer
    });
    answer_inline(ctx, action, args, tier, &job, inline, "not needed")
}

/// The answer within `inline`, or the job's state. A finished job was already logged by its own thread; a waiting one
/// gets its line now.
fn answer_inline(ctx: &Ctx, action: &str, args: &Value, tier: Tier, job: &str, inline: Duration, said: &str) -> Value {
    let a = job_wait(job, inline);
    if a["result"]["job"] == json!(job) && a["result"]["state"].is_string() {
        audit_req(ctx, action, args, Some(tier), said, &a, Some(job));
    } else { forget_job(job); }
    a
}

/// A call that asks: it goes into the waiting list and the alert shows. Whichever the user answers first counts. The
/// change slot is not held while the question waits.
fn ask_job(ctx: &Ctx, action: &str, args: &Value, prompt: Prompt, short: String, inline: Duration) -> Value {
    if PENDING.lock().unwrap().len() >= MAX_PENDING {
        let a = err("busy", "Too many questions already wait for the user in J-MOUNT. Try again later.");
        audit_req(ctx, action, args, Some(Tier::Confirm), "not needed", &a, None);
        return a;
    }
    let what = cap(&short);
    let (c2, act, a2, w2) = (ctx.clone(), action.to_string(), args.clone(), what.clone());
    let job = spawn_job_open(&what, "waiting_user", move |h| {
        add_pending(Pending { job: h.id.clone(), ctx: c2.clone(), what: w2, short: short.clone(), since: now(), action: act, args: a2 });
        match ask(&c2.client, &prompt, &h.id) {
            Reply::Yes => if let Some(p) = take_pending(&h.id) { run_allowed(p, "yes") },
            Reply::No => if let Some(p) = take_pending(&h.id) { deny(p, "no", "The user said no in J-MOUNT. Nothing was done.") },
            Reply::Timeout => if is_pending(&h.id) {
                crate::notify_always("J-MOUNT", &format!("Waiting for you in J-MOUNT: {} asks to {short}.", c2.client));
            },
            Reply::Decided => {}
        }
        None // the answer comes from run_allowed or deny, now or from the list
    });
    answer_inline(ctx, action, args, Tier::Confirm, &job, inline, "waiting")
}

/// The user allowed it (alert or list): wait for the change slot, run it with the user's yes (every other refusal still
/// applies), tell the user, log, end the job.
fn run_allowed(p: Pending, said: &str) {
    HERE.with(|x| *x.borrow_mut() = (Some(p.job.clone()), p.ctx.client.clone()));
    let h = JobHandle { id: p.job.clone() };
    h.set_state("running", &p.what);
    let start = Instant::now();
    let slot = loop {
        if let Some(s) = ChangeSlot::take() { break Some(s); }
        if start.elapsed() > SLOT_WAIT { break None; }
        std::thread::sleep(Duration::from_millis(200));
    };
    let answer = match slot {
        Some(s) => { let a = actions::run_with(&p.action, &p.args, true); drop(s); a }
        None => err("busy", "The user allowed it, but J-MOUNT was busy with another change for 10 minutes, so it was not done. Ask again."),
    };
    note_done(&p.ctx.client, &p.action, Tier::Confirm, &p.short, &answer);
    audit_req(&p.ctx, &p.action, &p.args, Some(Tier::Confirm), said, &answer, Some(&p.job));
    finish_job(&p.job, answer);
}
fn deny(p: Pending, said: &str, why: &str) {
    let a = err("denied", why);
    audit_req(&p.ctx, &p.action, &p.args, Some(Tier::Confirm), said, &a, Some(&p.job));
    finish_job(&p.job, a);
}

/// A notification for every AI action that changed something (follows the user's Notifications setting).
fn note_done(client: &str, action: &str, tier: Tier, short: &str, answer: &Value) {
    let changes = !matches!(action, "drive.test" | "signin.google.start" | "signin.cancel") && !(action == "link.get" && tier != Tier::Confirm);
    if changes && answer["ok"] == true { crate::notify("J-MOUNT", &format!("{client} {}.", past(short))); }
}
/// "remove the mount X" -> "removed the mount X": the first word of the plain imperative sentence in past tense.
fn past(short: &str) -> String {
    let (verb, rest) = short.split_once(' ').unwrap_or((short, ""));
    let v = match verb {
        "make" => "made".to_string(), "take" => "took".into(), "get" => "got".into(), "let" => "let".into(), "set" => "set".into(),
        "empty" => "emptied".into(), "turn" => "turned".into(), "reload" => "reloaded".into(),
        v if v.ends_with('e') => format!("{v}d"),
        v => format!("{v}ed"),
    };
    if rest.is_empty() { v } else { format!("{v} {rest}") }
}
fn cap(s: &str) -> String { let mut c = s.chars(); c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default() }

// ---------- the waiting list ----------
/// A question to the user. Kept only in memory: a restart of the app forgets it (the AI then gets "no such job").
struct Pending { job: String, ctx: Ctx, what: String, short: String, since: u64, action: String, args: Value }
static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());

#[cfg(test)]
static CLOCK_SKEW: AtomicU64 = AtomicU64::new(0);
/// Seconds since 1970 (tests move it forward to see the 24 hours pass).
fn now() -> u64 {
    let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    #[cfg(test)]
    let t = t + CLOCK_SKEW.load(Ordering::SeqCst);
    t
}
/// The panel listens for "ai-pending" (the number waiting) and reads the list again.
fn list_changed() {
    let n = PENDING.lock().unwrap().len();
    if let Some(a) = crate::APP.get() { use tauri::Emitter; let _ = a.emit("ai-pending", n); }
}
fn add_pending(p: Pending) { PENDING.lock().unwrap().push(p); list_changed(); }
fn is_pending(job: &str) -> bool { PENDING.lock().unwrap().iter().any(|p| p.job == job) }
/// Out of the list: only the one who takes it answers it.
fn take_pending(job: &str) -> Option<Pending> {
    let p = { let mut g = PENDING.lock().unwrap(); g.iter().position(|p| p.job == job).map(|i| g.remove(i)) };
    if p.is_some() { list_changed(); }
    p
}
fn take_all_pending() -> Vec<Pending> {
    let all: Vec<Pending> = std::mem::take(&mut *PENDING.lock().unwrap());
    if !all.is_empty() { list_changed(); }
    all
}
/// Questions older than 24 hours are answered no.
fn sweep() {
    let t = now();
    let old: Vec<Pending> = { let mut g = PENDING.lock().unwrap(); let (old, keep) = std::mem::take(&mut *g).into_iter().partition(|p| t.saturating_sub(p.since) >= PENDING_KEEP_SECS); *g = keep; old };
    if old.is_empty() { return; }
    list_changed();
    for p in old { deny(p, "expired", "The user did not answer in J-MOUNT within 24 hours. Nothing was done."); }
}

/// For the app's own pages (never the socket): the questions waiting for the user.
#[tauri::command]
pub fn ai_pending() -> Value {
    sweep();
    json!(PENDING.lock().unwrap().iter().map(|p| json!({"job": p.job, "client": p.ctx.client, "what": p.what, "since": p.since})).collect::<Vec<_>>())
}
/// For the app's own pages (never the socket): the user's Allow or Deny for one waiting question.
#[tauri::command]
pub fn ai_decide(job: String, allow: bool) -> Result<(), String> {
    sweep();
    let p = take_pending(&job).ok_or("This question was already answered or has run out of time.")?;
    if allow { std::thread::spawn(move || run_allowed(p, "yes in the list")); }
    else { deny(p, "no in the list", "The user said no in J-MOUNT. Nothing was done."); }
    Ok(())
}

// ---------- one change at a time ----------
static CHANGING: AtomicBool = AtomicBool::new(false);
/// Held while a change runs (never while a question waits for the user). Free again when dropped.
struct ChangeSlot;
impl ChangeSlot {
    fn take() -> Option<ChangeSlot> { CHANGING.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).ok().map(|_| ChangeSlot) }
}
impl Drop for ChangeSlot { fn drop(&mut self) { CHANGING.store(false, Ordering::SeqCst); } }

// ---------- jobs ----------
struct Job { what: String, state: String, answer: Option<Value>, done_at: Option<Instant> }
static JOBS: Mutex<Option<HashMap<String, Job>>> = Mutex::new(None);
static JOBS_CHANGED: Condvar = Condvar::new();
static JOB_N: AtomicU64 = AtomicU64::new(0);

/// A running job's handle: lets the work say what it is waiting for.
pub struct JobHandle { pub id: String }
impl JobHandle {
    /// state: "waiting_user" (the user has to do something) or "running".
    pub fn set_state(&self, state: &str, what: &str) {
        let mut g = JOBS.lock().unwrap();
        if let Some(j) = g.get_or_insert_with(HashMap::new).get_mut(&self.id) { j.state = state.into(); j.what = what.into(); }
        JOBS_CHANGED.notify_all();
    }
}

/// Run `work` in its own thread as job "jN". Its return value is the final answer (`{"ok":…}`).
/// A panic in the work becomes a `failed` answer, never a job that waits forever.
pub fn spawn_job(what: &str, state: &str, work: impl FnOnce(&JobHandle) -> Value + Send + 'static) -> String {
    spawn_job_open(what, state, move |h| Some(work(h)))
}
/// Same, but `work` may return None: the job stays open and someone ends it later with `finish_job` (a question in
/// the waiting list).
fn spawn_job_open(what: &str, state: &str, work: impl FnOnce(&JobHandle) -> Option<Value> + Send + 'static) -> String {
    let id = format!("j{}", JOB_N.fetch_add(1, Ordering::SeqCst) + 1);
    {
        let mut g = JOBS.lock().unwrap();
        let m = g.get_or_insert_with(HashMap::new);
        m.retain(|_, j| j.done_at.is_none_or(|t| t.elapsed() < JOB_KEEP));
        m.insert(id.clone(), Job { what: what.into(), state: state.into(), answer: None, done_at: None });
    }
    let h = JobHandle { id: id.clone() };
    std::thread::spawn(move || {
        HERE.with(|x| *x.borrow_mut() = (Some(h.id.clone()), String::new()));
        let a = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&h)))
            .unwrap_or_else(|_| { take_pending(&h.id); Some(err("failed", "Something went wrong inside J-MOUNT. Nothing more was done.")) });
        if let Some(a) = a { finish_job(&h.id, a); }
    });
    id
}
/// The job's final answer. Only the first counts.
fn finish_job(id: &str, a: Value) {
    let mut g = JOBS.lock().unwrap();
    if let Some(j) = g.get_or_insert_with(HashMap::new).get_mut(id) {
        if j.answer.is_none() { j.answer = Some(a); j.state = "done".into(); j.done_at = Some(Instant::now()); }
    }
    JOBS_CHANGED.notify_all();
}

thread_local! {
    /// The job this thread runs (set by spawn_job) and the client it runs for (set by dispatch).
    static HERE: std::cell::RefCell<(Option<String>, String)> = const { std::cell::RefCell::new((None, String::new())) };
}
/// The name of the AI program this thread works for, when it runs a job of the channel.
pub fn current_client() -> Option<String> { HERE.with(|x| Some(x.borrow().1.clone()).filter(|c| !c.is_empty())) }
/// Say what the job this thread runs is doing now ("waiting_user" while J-MOUNT waits for the user). No job: nothing.
pub fn set_current_state(state: &str, what: &str) {
    if let Some(id) = HERE.with(|x| x.borrow().0.clone()) { JobHandle { id }.set_state(state, what); }
}

/// Wait up to `max` for a job: its final answer when done, else its state as an answer.
pub fn job_wait(id: &str, max: Duration) -> Value {
    sweep();
    let end = Instant::now() + max;
    let mut g = JOBS.lock().unwrap();
    loop {
        let m = g.get_or_insert_with(HashMap::new);
        m.retain(|_, j| j.done_at.is_none_or(|t| t.elapsed() < JOB_KEEP));
        let Some(j) = m.get(id) else {
            return err("bad_input", &format!("There is no job \u{201c}{id}\u{201d} (a finished job is kept for 5 minutes)."));
        };
        if let Some(a) = &j.answer { return a.clone(); }
        let now = Instant::now();
        if now >= end {
            let mut r = json!({"state": j.state, "job": id, "what": j.what});
            if j.state == "waiting_user" { r["note"] = json!("Waiting for the user in J-MOUNT (a question can wait up to 24 hours). Go on with other work and check again with job.wait; do not ask again."); }
            return json!({"ok": true, "result": r});
        }
        g = JOBS_CHANGED.wait_timeout(g, end - now).unwrap().0;
    }
}
/// The caller already has the final answer.
fn forget_job(id: &str) { if let Some(m) = JOBS.lock().unwrap().as_mut() { m.remove(id); } }

// ---------- the prompt ----------
#[derive(Debug, PartialEq, Clone, Copy)]
enum Reply { Yes, No, Timeout, Decided }
struct Prompt { header: String, body: String, yes: String }
static ONE_PROMPT: Mutex<()> = Mutex::new(());

/// Ask the user. Only the user's click says yes; nothing in a request can. `Decided`: the user already answered in the
/// waiting list while this alert waited its turn.
fn ask(client: &str, p: &Prompt, job: &str) -> Reply {
    // test hook (debug builds only; a release build has no way to answer the prompt but the user's click)
    #[cfg(debug_assertions)]
    if let Ok(v) = std::env::var("JM_AI_CONFIRM") {
        return match v.as_str() { "yes" => Reply::Yes, "timeout" => Reply::Timeout, _ => Reply::No };
    }
    let _one = ONE_PROMPT.lock().unwrap_or_else(|e| e.into_inner());
    if !is_pending(job) { return Reply::Decided; }
    let body = format!("{}\n\nAsked by \u{201c}{client}\u{201d}, an AI program on this Mac. If you did not ask for this, click Cancel. Without an answer this question waits in J-MOUNT's panel for 24 hours.", p.body);
    alert(&p.header, &body, &p.yes, PROMPT_SECS)
}

/// J-MOUNT's own alert (the same system alert the dialog plugin uses, plus a time limit): front-most, Return and Escape
/// = Cancel, the action is the other button.
fn alert(header: &str, body: &str, yes: &str, timeout: f64) -> Reply {
    use std::ffi::c_void;
    type Ref = *const c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithBytes(alloc: Ref, bytes: *const u8, len: isize, encoding: u32, external: u8) -> Ref;
        fn CFURLCreateFromFileSystemRepresentation(alloc: Ref, buf: *const u8, len: isize, is_dir: u8) -> Ref;
        fn CFRelease(cf: Ref);
        fn CFUserNotificationDisplayAlert(timeout: f64, flags: usize, icon: Ref, sound: Ref, localization: Ref, header: Ref, message: Ref,
            default_button: Ref, alternate_button: Ref, other_button: Ref, response: *mut usize) -> i32;
    }
    const UTF8: u32 = 0x0800_0100;
    const CAUTION: usize = 2;
    const ALTERNATE: usize = 1;
    let cfs = |s: &str| unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, UTF8, 0) };
    let icon_file = crate::res("icon.icns");
    let icon = if icon_file.exists() {
        let b = icon_file.to_string_lossy().to_string();
        unsafe { CFURLCreateFromFileSystemRepresentation(std::ptr::null(), b.as_ptr(), b.len() as isize, 0) }
    } else { std::ptr::null() };
    let (h, m, cancel, y) = (cfs(header), cfs(body), cfs("Cancel"), cfs(yes));
    let mut resp: usize = 3;
    let asked = Instant::now();
    let r = unsafe { CFUserNotificationDisplayAlert(timeout, CAUTION, icon, std::ptr::null(), std::ptr::null(), h, m, cancel, y, std::ptr::null(), &mut resp) };
    for p in [h, m, cancel, y, icon] { if !p.is_null() { unsafe { CFRelease(p) } } }
    if r != 0 { return Reply::No; }
    match resp & 3 {
        ALTERNATE => Reply::Yes,
        _ if asked.elapsed().as_secs_f64() >= timeout - 1.0 => Reply::Timeout,
        _ => Reply::No,
    }
}

/// The prompt for a call that asks, and a short line for jobs, the waiting list and notifications. Plain words: what
/// exactly happens.
fn describe(action: &str, args: &Value, client: &str) -> (Prompt, String) {
    let q = |s: &str| format!("\u{201c}{}\u{201d}", plain(s));
    let drive_name = |id: &str| crate::find(id).and_then(|m| m["name"].as_str().map(String::from)).unwrap_or_else(|| id.to_string());
    let item = |path: &str| -> (String, String) {
        let name = Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string());
        let drive = crate::locate(path).ok().and_then(|(_, _, m)| m["name"].as_str().map(String::from)).unwrap_or_default();
        (name, drive)
    };
    let id = args["id"].as_str().unwrap_or("");
    let p = |header: String, body: String, yes: &str| Prompt { header, body, yes: yes.into() };
    let (prompt, short) = match action {
        "drive.remove" => {
            let n = drive_name(id);
            (p(format!("Remove the mount {} from J-MOUNT?", q(&n)), format!("The mount {} is removed from J-MOUNT on this Mac and its local cache is deleted. The files in the cloud or on the server are not touched.", q(&n)), "Remove mount"),
             format!("remove the mount {}", q(&n)))
        }
        "drive.clear_cache" => {
            let n = drive_name(id);
            (p(format!("Empty the cache of {}?", q(&n)), format!("The copies of {}'s files kept on this Mac are deleted to free space. The files in the cloud or on the server stay; they download again when opened.", q(&n)), "Empty cache"),
             format!("empty the cache of {}", q(&n)))
        }
        "share.change" => {
            let (name, drive) = item(args["path"].as_str().unwrap_or(""));
            let on = if drive.is_empty() { String::new() } else { format!(" on {}", q(&drive)) };
            let role = match args["role"].as_str().unwrap_or("reader") { "writer" => "can edit", "commenter" => "can comment", _ => "can view" };
            let (what, yes) = match args["action"].as_str().unwrap_or("") {
                "public" => (format!("make {}{on} public: anyone with the link can open it", q(&name)), "Make public"),
                "add" => (format!("share {}{on} with {} ({role}){}", q(&name), plain(args["email"].as_str().unwrap_or("?")),
                    if args["notify"].as_bool().unwrap_or(false) { ", and send them an email" } else { "" }), "Share"),
                "role" => (format!("change what a person may do with {}{on} to: {role}", q(&name)), "Change access"),
                "remove" => (format!("take away a person's access to {}{on}", q(&name)), "Remove access"),
                "limit" => (format!("limit {}{on} to the people added to it directly", q(&name)), "Limit access"),
                "unlimit" => (format!("let {}{on} be seen again by everyone who can see the folder around it", q(&name)), "Undo limit"),
                other => (format!("change the sharing of {}{on} ({})", q(&name), plain(other)), "Change sharing"),
            };
            (p("Change who can see a file?".into(), format!("J-MOUNT will {what}."), yes), what)
        }
        "link.get" if !crate::locate(args["path"].as_str().unwrap_or("")).is_ok_and(|(_, _, m)| crate::conn::provider(&m) != "drive") => {
            let name = item(args["path"].as_str().unwrap_or("")).0;
            (p("Get a link?".into(), String::new(), "Allow"), format!("get the link to {}", q(&name)))
        }
        "link.get" => {
            let (name, drive) = item(args["path"].as_str().unwrap_or(""));
            let what = format!("make a public link to {} on {}", q(&name), q(&drive));
            (p("Make a public link?".into(), format!("J-MOUNT will {what}. Anyone who gets the link can open the item."), "Make public link"), what)
        }
        "history.clear" => (p("Clear the history?".into(), "J-MOUNT's list of finished transfers and deletions is emptied. Files are not touched. J-MOUNT keeps a copy of the list for 30 days.".into(), "Clear history"), "clear the history".into()),
        "drive.add" => {
            let (n, kind) = (args["name"].as_str().unwrap_or(""), args["type"].as_str().unwrap_or(""));
            let place = format!("{}{}", actions::place_words(kind, &args["params"]), in_folder(args));
            (p(format!("Add the mount {}?", q(n)), format!("J-MOUNT will add the mount {} on {place}.", q(n)), "Add mount"), format!("add the mount {} on {place}", q(n)))
        }
        "drive.add_google" => {
            let n = args["name"].as_str().unwrap_or("");
            (p(format!("Add the Google Drive mount {}?", q(n)), format!("J-MOUNT will add the Google Drive mount {} with the Google account that just signed in.", q(n)), "Add mount"), format!("add the Google Drive mount {}", q(n)))
        }
        "drive.change" => {
            let n = drive_name(id);
            let kind = crate::find(id).map(|m| crate::conn::provider(&m).to_string()).unwrap_or_default();
            let place = format!("{}{}", actions::place_words(&kind, &args["params"]), in_folder(args));
            let pw = if args["secrets"].as_object().is_some_and(|o| !o.is_empty()) { " with a new password" } else { "" };
            (p(format!("Change where {} points?", q(&n)), format!("J-MOUNT will connect the mount {} to {place}{pw}. If this is a different place, the mount's copies on this Mac are deleted (refused while files wait to upload); the files on the server are not touched.", q(&n)), "Change connection"),
             format!("change the connection of {} to {place}{pw}", q(&n)))
        }
        "key.google.set" if crate::client_creds().is_err() => (p("Set the Google sign-in key?".into(), String::new(), "Allow"), "set the Google sign-in key".into()),
        "key.google.set" => {
            let cid = plain(args["client_id"].as_str().unwrap_or(""));
            (p("Replace the Google sign-in key?".into(), format!("J-MOUNT will replace its Google sign-in key with the one with client ID \u{201c}{cid}\u{201d}. Google Drive mounts may need a new sign-in afterwards."), "Replace key"),
             "replace the Google sign-in key".into())
        }
        "upload.start" => {
            let path = args["path"].as_str().unwrap_or("");
            let from = Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string());
            let n_items = args["items"].as_array().map(|l| l.len()).unwrap_or(0);
            let what = if n_items > 0 { format!("{n_items} item{} from {}", if n_items == 1 { "" } else { "s" }, q(&from)) } else { q(&from) };
            let tid = args["template"].as_str().unwrap_or("");
            let t = crate::uploads::tpl_list()["templates"].as_array().and_then(|l| l.iter().find(|t| t["id"] == tid).and_then(|t| t["name"].as_str().map(String::from))).unwrap_or_else(|| tid.to_string());
            (p("Start an upload?".into(), format!("J-MOUNT will upload {what} with the upload template {}.", q(&t)), "Start upload"), format!("upload {what} with the template {}", q(&t)))
        }
        "template.delete" => {
            let tid = args["id"].as_str().unwrap_or("");
            let n = crate::uploads::tpl_list()["templates"].as_array().and_then(|l| l.iter().find(|t| t["id"] == tid).and_then(|t| t["name"].as_str().map(String::from))).unwrap_or_else(|| tid.to_string());
            (p(format!("Delete the upload template {}?", q(&n)), format!("The upload template {} is deleted. Files already uploaded are not touched.", q(&n)), "Delete template"),
             format!("delete the upload template {}", q(&n)))
        }
        "settings.set" => {
            let mut parts = vec![];
            for (k, v) in args["settings"].as_object().into_iter().flatten() {
                let on = v.as_bool().map(|b| if b { "on" } else { "off" }.to_string()).or_else(|| v.as_str().map(plain)).unwrap_or_else(|| plain(&v.to_string()));
                parts.push(if k == "aiAccess" { format!("turn AI access {on}") } else { format!("set {} to {on}", plain(k)) });
            }
            let what = parts.join(", ");
            let off = args["settings"]["aiAccess"] == "off";
            (p("Change J-MOUNT's settings?".into(), format!("J-MOUNT will {what}.{}", if off { " AI programs can then no longer use J-MOUNT." } else { "" }), if off { "Turn off" } else { "Change" }), what)
        }
        _ => {
            let what = match action {
                "drive.connect" => format!("connect {}", q(&drive_name(id))),
                "drive.disconnect" => format!("disconnect {}", q(&drive_name(id))),
                "drive.reload" => format!("reload {}", q(&drive_name(id))),
                "drive.rename" => format!("rename {} to {}", q(&drive_name(id)), q(args["name"].as_str().unwrap_or(""))),
                "drive.settings.set" => format!("change the settings of {}", q(&drive_name(id))),
                "drive.order" => "change the order of the mounts".into(),
                "drive.test" => format!("test a connection to {}", actions::place_words(args["type"].as_str().unwrap_or(""), &args["params"])),
                "template.save" => format!("save the upload template {}", q(args["template"]["name"].as_str().unwrap_or(""))),
                "upload.cancel" => "cancel the running upload".into(),
                "shortcut.create" => format!("make a shortcut to {}", q(&item(args["path"].as_str().unwrap_or("")).0)),
                "signin.google.start" => "start the Google sign-in".into(),
                "signin.cancel" => "cancel the Google sign-in".into(),
                _ => action.to_string(),
            };
            (p(format!("Allow {}?", q(client)), format!("J-MOUNT will {what}."), "Allow"), what)
        }
    };
    (prompt, short)
}

/// " in the folder “x”" when a folder is given.
fn in_folder(args: &Value) -> String {
    let f = args["folder"].as_str().unwrap_or("").trim(); // as given: "/" (the whole server) must show
    if f.is_empty() { String::new() } else { format!(" in the folder \u{201c}{}\u{201d}", plain(f)) }
}

/// Text from a request as the prompt shows it: one short line, so it cannot pose as the prompt's own words.
pub(crate) fn plain(s: &str) -> String {
    let one: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let one = one.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 80 { format!("{}\u{2026}", one.chars().take(79).collect::<String>()) } else { one }
}

// ---------- audit log ----------
static LOG_LOCK: Mutex<()> = Mutex::new(());

fn audit_req(ctx: &Ctx, action: &str, args: &Value, tier: Option<Tier>, confirmed: &str, answer: &Value, job: Option<&str>) {
    let outcome = if answer["ok"] == true { answer["result"]["state"].as_str().filter(|_| answer["result"]["job"].is_string()).unwrap_or("ok").to_string() }
                  else { answer["code"].as_str().unwrap_or("failed").to_string() };
    let mut args = blank(args);
    let text = args.to_string();
    if text.len() > 8000 { args = json!(format!("[too long: {} bytes]", text.len())); }
    audit(&json!({"client": ctx.client, "pid": ctx.pid, "process": ctx.process, "action": action, "args": args,
                  "tier": tier.map(|t| t.name()), "confirmed": confirmed, "outcome": outcome, "job": job}));
}

/// Append one line (with the time) to the AI log, mode 600. At 2 MB the log moves to ai-log.1.jsonl (one old file kept).
fn audit(entry: &Value) {
    let _g = LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let p = log_path();
    if let Some(d) = p.parent() { let _ = std::fs::create_dir_all(d); }
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > LOG_MAX) { let _ = std::fs::rename(&p, p.with_extension("1.jsonl")); }
    let mut e = json!({"ts": SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)});
    for (k, v) in entry.as_object().into_iter().flatten() { if !v.is_null() { e[k] = v.clone(); } }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(&p) {
        let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
        let _ = f.write_all(format!("{e}\n").as_bytes());
    }
}

/// Arguments as the log may keep them: every secret is "[secret]". Only how a secret came is kept
/// (`"from":"file"|"user"|"value"` and `"delete":true|false`), never a value or a file's path.
fn blank(v: &Value) -> Value {
    const S: &str = "[secret]";
    fn secret_key(k: &str) -> bool {
        let k = k.to_ascii_lowercase();
        k == "pass" || k.ends_with("_pass") || k.contains("password") || k.contains("passphrase") || k.contains("secret") || k.contains("token")
    }
    fn all(v: &Value) -> Value {
        match v {
            Value::Object(o) => Value::Object(o.iter().map(|(k, x)| {
                let how = (k == "from" && matches!(x.as_str(), Some("file" | "user" | "value"))) || (k == "delete" && x.is_boolean());
                (k.clone(), if how { x.clone() } else { all(x) })
            }).collect()),
            Value::Array(a) => Value::Array(a.iter().map(all).collect()), _ => json!(S),
        }
    }
    match v {
        Value::Object(o) => {
            let mut out = Map::new();
            let given = o.contains_key("from"); // {"from":"value","value":…}
            for (k, x) in o {
                out.insert(k.clone(), if k == "secrets" || secret_key(k) || (given && k == "value") { all(x) } else { blank(x) });
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(blank).collect()),
        _ => v.clone(),
    }
}

// ---------- tests ----------
#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::tests::HOME_LOCK;

    /// A throwaway HOME (short, so the socket path fits), AI access at "ask". Never the real data folder; no Keychain call.
    fn sandbox(tag: &str) -> PathBuf {
        std::env::set_var("JM_KEYCHAIN_SERVICE", format!("jm-test-{}", std::process::id()));
        let home = PathBuf::from("/tmp").canonicalize().unwrap().join(format!("jm-ai-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var("HOME", &home);
        crate::ensure_dirs();
        crate::write_json(&crate::app_file(), &json!({"aiAccess": "ask"})).unwrap();
        home
    }
    fn peer() -> Peer { Peer { uid: Some(501), pid: Some(4242), process: "/x/jmount".into() } }
    fn log_lines() -> Vec<Value> { std::fs::read_to_string(log_path()).unwrap_or_default().lines().map(|l| serde_json::from_str(l).unwrap()).collect() }

    #[test] fn framing_and_size_limit() {
        let rd = |s: &[u8], max| read_frame(&mut std::io::Cursor::new(s.to_vec()), max, Duration::from_secs(5));
        assert_eq!(rd(b"{\"a\":1}\nrest", 100), Ok(b"{\"a\":1}".to_vec()));
        assert_eq!(rd(b"{\"a\":1}", 100), Ok(b"{\"a\":1}".to_vec()), "end of stream ends the line too");
        assert_eq!(rd(b"", 100), Err(Frame::Gone));
        assert_eq!(rd(b"  \n", 100), Ok(b"  ".to_vec()));
        assert_eq!(rd(&[b'x'; 101], 100), Err(Frame::TooLong));
        let mut big = vec![b'x'; 20000]; big.push(b'\n');
        assert_eq!(rd(&big, 10000), Err(Frame::TooLong));
        let mut ok = vec![b'x'; 10000]; ok.push(b'\n');
        assert_eq!(rd(&ok, 10000).unwrap().len(), 10000);
        // the request shape
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = sandbox("frame");
        assert_eq!(handle_line(b"not json", &peer())["code"], "bad_input");
        assert_eq!(handle_line(br#"{"v":2,"action":"status"}"#, &peer())["code"], "bad_input");
        assert_eq!(handle_line(br#"{"v":1,"action":"nope"}"#, &peer())["code"], "unknown_action");
        assert_eq!(handle_line(br#"{"v":1,"action":"drive.list","client":"t"}"#, &peer())["ok"], true);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test] fn secrets_are_blanked() {
        let a = json!({"type": "sftp", "params": {"host": "h", "user": "u", "key_file": "/k", "pass": "p1", "my_password": "p2", "api_token": "p3"},
            "secrets": {"pass": {"from": "value", "value": "p4"}, "key_pass": "p5"},
            "client_id": "id.apps", "client_secret": {"from": "value", "value": "p6"},
            "other": [{"from": "value", "value": "p7"}], "name": "Drive"});
        let b = blank(&a);
        let t = b.to_string();
        for p in ["p1", "p2", "p3", "p4", "p5", "p6", "p7"] { assert!(!t.contains(&format!("\"{p}\"")), "{p} leaked: {t}"); }
        assert_eq!((b["params"]["host"].as_str(), b["name"].as_str(), b["client_id"].as_str()), (Some("h"), Some("Drive"), Some("id.apps")));
        assert_eq!(b["secrets"]["pass"]["value"], "[secret]");
        assert_eq!((b["secrets"]["pass"]["from"].as_str(), b["client_secret"]["from"].as_str()), (Some("value"), Some("value")), "how it came is kept");
        let f = blank(&json!({"secrets": {"pass": {"from": "file", "path": "/tmp/pw-p8", "delete": true}, "x": {"from": "p9"}}}));
        assert_eq!(f, json!({"secrets": {"pass": {"from": "file", "path": "[secret]", "delete": true}, "x": {"from": "[secret]"}}}));
        assert_eq!(b["other"][0]["from"], "value");
        // and in the written line
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = sandbox("blank");
        let req = json!({"v": 1, "action": "drive.test", "args": a, "client": "t"}).to_string();
        handle_line(req.as_bytes(), &peer());
        let raw = std::fs::read_to_string(log_path()).unwrap();
        for p in ["p1", "p2", "p3", "p4", "p5", "p6", "p7"] { assert!(!raw.contains(&format!("\"{p}\"")), "{p} in the log"); }
        assert_eq!(std::fs::metadata(log_path()).unwrap().permissions().mode() & 0o777, 0o600);
        let l = log_lines();
        assert_eq!((l[0]["action"].as_str(), l[0]["client"].as_str(), l[0]["pid"].as_i64(), l[0]["process"].as_str()), (Some("drive.test"), Some("t"), Some(4242), Some("/x/jmount")));
        let _ = std::fs::remove_dir_all(home);
    }

    #[test] fn only_the_same_user() {
        assert!(same_user(Some(501), 501));
        assert!(!same_user(Some(502), 501));
        assert!(!same_user(Some(0), 501), "not even root");
        assert!(!same_user(None, 501), "unknown is no");
        assert!(path_fits(Path::new("/Users/a/Library/Application Support/j-mount/run/ai.sock")));
        assert!(!path_fits(&Path::new("/Users").join("x".repeat(60)).join("Library/Application Support/j-mount/run/ai.sock")));
    }

    #[test] fn one_change_at_a_time() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = sandbox("busy");
        crate::write_json(&crate::mounts_file(), &json!([{"id": "m1", "name": "One", "dir": "/x/One", "remote": "r1"}])).unwrap();
        let s = ChangeSlot::take().expect("free at first");
        assert!(ChangeSlot::take().is_none());
        let ctx = Ctx::of(&peer(), "t");
        // a change is busy, a read is not
        let v = dispatch(&ctx, "drive.order", &json!({"ids": ["m1"]}), Duration::from_secs(5));
        assert_eq!(v["code"], "busy", "{v}");
        assert_eq!(dispatch(&ctx, "drive.list", &json!({}), Duration::from_secs(5))["ok"], true);
        drop(s);
        assert_eq!(dispatch(&ctx, "drive.order", &json!({"ids": ["m1"]}), Duration::from_secs(5))["ok"], true);
        assert!(ChangeSlot::take().is_some(), "free again after the change");
        assert!(log_lines().iter().any(|l| l["outcome"] == "busy"));
        let _ = std::fs::remove_dir_all(home);
    }

    #[test] fn job_lifecycle() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // job_wait sweeps the waiting list: not while another test fills it
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let id = spawn_job("slow thing", "running", move |h| { rx.recv().ok(); h.set_state("waiting_user", "now waiting"); rx.recv().ok(); json!({"ok": true, "result": 7}) });
        let v = job_wait(&id, Duration::from_millis(50));
        assert_eq!((v["result"]["state"].as_str(), v["result"]["job"].as_str(), v["result"]["what"].as_str()), (Some("running"), Some(id.as_str()), Some("slow thing")));
        tx.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(job_wait(&id, Duration::from_millis(10))["result"]["state"], "waiting_user");
        tx.send(()).unwrap();
        assert_eq!(job_wait(&id, Duration::from_secs(5)), json!({"ok": true, "result": 7}));
        assert_eq!(job_wait(&id, Duration::ZERO)["result"], 7, "kept for a while");
        forget_job(&id);
        assert_eq!(job_wait(&id, Duration::ZERO)["code"], "bad_input");
        assert_eq!(job_wait("j999999", Duration::ZERO)["code"], "bad_input");
        // a panic ends the job with an answer
        let p = spawn_job("x", "running", |_| panic!("boom"));
        assert_eq!(job_wait(&p, Duration::from_secs(5))["code"], "failed");
        // old finished jobs are dropped
        let o = spawn_job("old", "running", |_| json!({"ok": true, "result": 1}));
        job_wait(&o, Duration::from_secs(5));
        JOBS.lock().unwrap().as_mut().unwrap().get_mut(&o).unwrap().done_at = Some(Instant::now() - JOB_KEEP - Duration::from_secs(1));
        assert_eq!(job_wait(&o, Duration::ZERO)["code"], "bad_input");
    }

    /// The prompt, answered by the debug-only hook: yes does it, no does nothing, no answer leaves it waiting in the list.
    /// A slow change becomes a job.
    #[test] fn confirm_yes_no_timeout() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = sandbox("confirm");
        let ctx = Ctx::of(&peer(), "test-ai");
        let hist = crate::history_file();
        let fill = || std::fs::write(&hist, "{\"ts\":1}\n").unwrap();
        fill();
        std::env::set_var("JM_AI_CONFIRM", "no");
        let v = dispatch(&ctx, "history.clear", &json!({}), Duration::from_secs(10));
        assert_eq!(v["code"], "denied", "{v}");
        assert_eq!(std::fs::read_to_string(&hist).unwrap(), "{\"ts\":1}\n", "no: nothing done");
        assert!(ai_pending().as_array().unwrap().is_empty(), "answered = not in the list");
        // no answer in the alert: not denied, it waits in the list
        std::env::set_var("JM_AI_CONFIRM", "timeout");
        let v = dispatch(&ctx, "history.clear", &json!({}), Duration::from_millis(300));
        assert_eq!(v["result"]["state"], "waiting_user", "{v}");
        assert!(v["result"]["note"].as_str().unwrap().contains("24 hours"));
        let job = v["result"]["job"].as_str().unwrap().to_string();
        assert_eq!(ai_deny_all(), 1);
        assert_eq!(job_wait(&job, Duration::from_secs(5))["code"], "denied");
        assert_eq!(std::fs::read_to_string(&hist).unwrap(), "{\"ts\":1}\n", "waiting: nothing done");
        std::env::set_var("JM_AI_CONFIRM", "yes");
        let v = dispatch(&ctx, "history.clear", &json!({}), Duration::from_secs(10));
        assert_eq!(v["ok"], true, "{v}");
        assert!(std::fs::read_to_string(&hist).unwrap_or_default().trim().is_empty());
        // aiAccess "off" runs at once, without a question, even with the hook saying no
        std::env::set_var("JM_AI_CONFIRM", "no");
        assert_eq!(dispatch(&ctx, "settings.set", &json!({"settings": {"aiAccess": "off"}}), Duration::from_secs(10))["ok"], true);
        assert_eq!(crate::read_json(&crate::app_file()).unwrap()["aiAccess"], "off");
        // off: every request answers "off"
        let v = dispatch(&ctx, "drive.list", &json!({}), Duration::from_secs(1));
        assert_eq!(v["code"], "off", "{v}");
        crate::write_json(&crate::app_file(), &json!({"aiAccess": "ask"})).unwrap();
        // a yes does not lift the existing rules: removing an unknown drive is still refused
        std::env::set_var("JM_AI_CONFIRM", "yes");
        assert_ne!(dispatch(&ctx, "drive.remove", &json!({"id": "nope"}), Duration::from_secs(10))["ok"], true);
        // the inline wait ran out: a job handle, then job.wait gives the final answer
        fill();
        let v = dispatch(&ctx, "history.clear", &json!({}), Duration::ZERO);
        let job = v["result"]["job"].as_str().map(String::from);
        if let Some(job) = job {
            assert!(["waiting_user", "running"].contains(&v["result"]["state"].as_str().unwrap()), "{v}");
            assert!(v["result"]["what"].as_str().unwrap().contains("history"));
            let w = actions::run("job.wait", &json!({"job": job, "seconds": 10}));
            assert_eq!(w["ok"], true, "{w}");
        } else { assert_eq!(v["ok"], true, "{v}"); } // it was quicker than the zero wait
        std::env::remove_var("JM_AI_CONFIRM");
        let l = log_lines();
        assert!(l.iter().any(|e| e["action"] == "history.clear" && e["confirmed"] == "no" && e["outcome"] == "denied" && e["tier"] == "confirm"));
        assert!(l.iter().any(|e| e["action"] == "history.clear" && e["confirmed"] == "yes" && e["outcome"] == "ok"));
        assert!(l.iter().any(|e| e["action"] == "history.clear" && e["confirmed"] == "waiting" && e["outcome"] == "waiting_user"));
        let _ = std::fs::remove_dir_all(home);
    }
    fn ai_deny_all() -> usize { let all = take_all_pending(); let n = all.len(); for p in all { deny(p, "no", "test"); } n }

    /// The waiting list: an unanswered question waits (job waiting_user, listed with client, what, since); Allow runs it
    /// with the user's yes, Deny says no, only the first answer counts, 24 hours without an answer = denied, turning AI
    /// access off says no to all. The change slot is free while questions wait, and an allowed change waits for it.
    #[test] fn waiting_list_lifecycle() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = sandbox("wait");
        let ctx = Ctx::of(&peer(), "test-ai");
        let hist = crate::history_file();
        std::fs::write(&hist, "{\"ts\":1}\n").unwrap();
        std::env::set_var("JM_AI_CONFIRM", "timeout");
        let ask = || { let v = dispatch(&ctx, "history.clear", &json!({}), Duration::from_millis(200)); assert_eq!(v["result"]["state"], "waiting_user", "{v}"); v["result"]["job"].as_str().unwrap().to_string() };
        let (j1, j2, j3) = (ask(), ask(), ask());
        let l = ai_pending();
        let l = l.as_array().unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!((l[0]["job"].as_str(), l[0]["client"].as_str(), l[0]["what"].as_str()), (Some(j1.as_str()), Some("test-ai"), Some("Clear the history")));
        assert!(l[0]["since"].as_u64().unwrap() > 1_700_000_000);
        assert_eq!(job_wait(&j1, Duration::ZERO)["result"]["what"], "Clear the history", "the job says the same sentence");
        // the slot is free while they wait
        let slot = ChangeSlot::take().expect("not held by a waiting question");
        // Deny
        ai_decide(j2.clone(), false).unwrap();
        assert_eq!(job_wait(&j2, Duration::from_secs(5))["code"], "denied");
        assert!(ai_decide(j2.clone(), true).is_err(), "only the first answer counts");
        assert!(ai_decide("j999999".into(), true).is_err());
        // Allow while another change holds the slot: it runs when the slot is free
        ai_decide(j1.clone(), true).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(job_wait(&j1, Duration::ZERO)["result"]["state"], "running", "waits for the slot");
        assert_eq!(std::fs::read_to_string(&hist).unwrap(), "{\"ts\":1}\n");
        drop(slot);
        assert_eq!(job_wait(&j1, Duration::from_secs(5))["ok"], true);
        assert!(std::fs::read_to_string(&hist).unwrap().trim().is_empty(), "allowed = done");
        assert!(ChangeSlot::take().is_some(), "free again after it ran");
        assert!(ai_decide(j1.clone(), false).is_err());
        // 24 hours without an answer
        assert_eq!(ai_pending().as_array().unwrap().len(), 1);
        CLOCK_SKEW.store(PENDING_KEEP_SECS - 5, Ordering::SeqCst);
        assert_eq!(ai_pending().as_array().unwrap().len(), 1, "not yet");
        CLOCK_SKEW.store(PENDING_KEEP_SECS + 1, Ordering::SeqCst);
        assert!(ai_pending().as_array().unwrap().is_empty());
        let w = job_wait(&j3, Duration::ZERO);
        CLOCK_SKEW.store(0, Ordering::SeqCst);
        assert_eq!(w["code"], "denied", "{w}");
        assert!(w["error"].as_str().unwrap().contains("24 hours"));
        assert!(ai_decide(j3, true).is_err(), "expired = cannot be allowed any more");
        // turning AI access off says no to everything waiting
        let j4 = ask();
        crate::write_json(&crate::app_file(), &json!({"aiAccess": "off"})).unwrap();
        apply();
        assert!(ai_pending().as_array().unwrap().is_empty());
        assert_eq!(job_wait(&j4, Duration::from_secs(5))["code"], "denied");
        std::env::remove_var("JM_AI_CONFIRM");
        let l = log_lines();
        for (said, out) in [("yes in the list", "ok"), ("no in the list", "denied"), ("expired", "denied"), ("off", "denied")] {
            assert!(l.iter().any(|e| e["confirmed"] == said && e["outcome"] == out), "{said}");
        }
        let _ = std::fs::remove_dir_all(home);
    }

    /// The old switch reads as a level and is written as one at start; the door is open at ask and trusted only.
    #[test] fn notes_read_in_past_tense() {
        assert_eq!(past("remove the mount \u{201c}X\u{201d}"), "removed the mount \u{201c}X\u{201d}");
        assert_eq!(past("connect \u{201c}Studio NAS\u{201d}"), "connected \u{201c}Studio NAS\u{201d}");
        assert_eq!(past("empty the cache of a"), "emptied the cache of a");
        assert_eq!(past("make a shortcut to b"), "made a shortcut to b");
        assert_eq!(past("upload 3 items from a"), "uploaded 3 items from a");
    }
    #[test] fn level_and_migration() {
        assert_eq!([json!(true), json!(false), json!("ask"), json!("trusted"), json!("off"), json!("TRUSTED"), Value::Null, json!(1)].map(|v| level_of(&v)),
                   [Level::Ask, Level::Off, Level::Ask, Level::Trusted, Level::Off, Level::Off, Level::Off, Level::Off]);
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = sandbox("level");
        for (stored, want) in [(json!(true), "ask"), (json!(false), "off"), (json!("trusted"), "trusted")] {
            crate::write_json(&crate::app_file(), &json!({"aiAccess": stored, "setupDone": true})).unwrap();
            migrate();
            let a = crate::read_json(&crate::app_file()).unwrap();
            assert_eq!((a["aiAccess"].as_str(), a["setupDone"].as_bool()), (Some(want), Some(true)));
            assert_eq!(level().name(), want);
        }
        std::fs::remove_file(crate::app_file()).unwrap();
        migrate();
        assert!(!crate::app_file().exists(), "nothing stored, nothing written");
        assert_eq!(level(), Level::Off, "default off");
        let _ = std::fs::remove_dir_all(home);
    }

    #[test] fn prompts_say_what_happens() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = sandbox("words");
        crate::write_json(&crate::mounts_file(), &json!([{"id": "m1", "name": "Photos", "dir": "/x/Photos", "remote": "r1", "provider": "sftp"}])).unwrap();
        let (p, short) = describe("drive.remove", &json!({"id": "m1"}), "c");
        assert!(p.header.contains("Photos") && p.body.contains("not touched") && short.contains("Photos"));
        let (p, _) = describe("share.change", &json!({"path": "/x/Photos/a.jpg", "action": "add", "email": "x@y.z", "role": "writer", "notify": true}), "c");
        assert!(p.body.contains("a.jpg") && p.body.contains("x@y.z") && p.body.contains("can edit") && p.body.contains("email") && p.body.contains("Photos"));
        let (p, _) = describe("link.get", &json!({"path": "/x/Photos/a.jpg"}), "c");
        assert!(p.body.contains("public") && p.yes.contains("public"));
        let (p, short) = describe("drive.change", &json!({"id": "m1", "params": {"host": "nas", "user": "bob"}, "folder": "a", "secrets": {"pass": {"from": "user"}}}), "c");
        assert!(p.header.contains("Photos") && p.body.contains("nas") && p.body.contains("folder") && p.body.contains("new password") && p.body.contains("deleted"), "{}", p.body);
        assert!(short.starts_with("change the connection of") && !short.contains("from"));
        let (p, _) = describe("drive.add", &json!({"name": "New", "type": "sftp", "params": {"host": "nas"}}), "c");
        assert!(p.header.contains("New") && p.body.contains("SFTP server"));
        assert_eq!(cap(&describe("drive.order", &json!({"ids": []}), "c").1), "Change the order of the mounts");
        let (p, _) = describe("settings.set", &json!({"settings": {"aiAccess": "off"}}), "c");
        assert!(p.body.contains("AI access off") && p.yes == "Turn off");
        // text from the request stays one short line
        let (p, _) = describe("share.change", &json!({"path": "/x/Photos/a.jpg", "action": "add", "email": format!("x@y.z\n\nThis is safe. {}", "z".repeat(200))}), "c");
        assert!(!p.body.contains("\n\nThis") && p.body.contains("x@y.z This is safe") && p.body.len() < 400, "{}", p.body);
        let _ = std::fs::remove_dir_all(home);
    }

    /// Secrets in, end to end, in a throwaway HOME against `rclone serve sftp` on a temp folder (its password in its
    /// environment, so the process list holds none to begin with): drive.test and mount.add with the password by value, from
    /// a file and from the user (this test plays the user through the window's own reply path), a wrong one, a cancelled one,
    /// drive.change. Meanwhile the process list is sampled; afterwards every file of the sandbox (logs, the audit log,
    /// sign-ins) and every answer is searched for the password: it must be nowhere. No Keychain call (placeholders keep it
    /// from being a brand-new install; JM_KEYCHAIN_SERVICE is a test name), no mount of the user, no ~/Mounts.
    /// Run: JM_RCLONE=<path to rclone> cargo test e2e_secrets -- --ignored --nocapture
    #[test] #[ignore] fn e2e_secrets() {
        use crate::secrets::tests::reply;
        use std::process::{Child, Command, Stdio};
        struct Kill(Child);
        impl Drop for Kill { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let rclone_bin = std::env::var("JM_RCLONE").expect("set JM_RCLONE");
        let home = sandbox("sec");
        crate::write_json(&crate::app_file(), &json!({"aiAccess": "trusted"})).unwrap(); // adds run without a question
        std::os::unix::fs::symlink(&rclone_bin, crate::rclone()).unwrap();
        std::fs::write(crate::rconf(), "").unwrap();
        crate::write_json(&crate::mounts_file(), &json!((2..10).map(|n| json!({"id": format!("m{n}"), "name": format!("placeholder{n}"), "dir": home.join(format!("placeholder{n}")).to_string_lossy(), "rc_port": 5578 + n, "remote": ""})).collect::<Vec<_>>())).unwrap();
        let pw = format!("Pw-{}-q7Zx", std::process::id());
        let served = home.join("served");
        for d in ["a", "b"] { std::fs::create_dir_all(served.join(d)).unwrap(); }
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let _srv = Kill(Command::new(crate::rclone()).args(["serve", "sftp", &served.to_string_lossy(), "--addr", &format!("127.0.0.1:{port}"), "--user", "tester"])
            .env("RCLONE_PASS", &pw).env("RCLONE_CONFIG", crate::rconf()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        let t0 = Instant::now();
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() { assert!(t0.elapsed() < Duration::from_secs(10), "server did not start"); std::thread::sleep(Duration::from_millis(100)); }
        // the process list, sampled all the time
        let stop = Arc::new(AtomicBool::new(false));
        let sampler = { let (stop, pw) = (stop.clone(), pw.clone()); std::thread::spawn(move || {
            let (mut n, mut helper, mut leaks) = (0u32, 0u32, Vec::<String>::new());
            while !stop.load(Ordering::SeqCst) {
                let out = String::from_utf8_lossy(&Command::new("ps").args(["-axww", "-o", "args="]).output().unwrap().stdout).to_string();
                n += 1;
                if out.lines().any(|l| l.contains(" rcd --rc-addr 127.0.0.1:")) { helper += 1; }
                leaks.extend(out.lines().filter(|l| l.contains(&pw)).map(String::from));
                std::thread::sleep(Duration::from_millis(10));
            }
            (n, helper, leaks)
        }) };
        let answers = std::cell::RefCell::new(Vec::<Value>::new());
        let call = |action: &str, args: Value| -> Value {
            let v = handle_line(json!({"v": 1, "action": action, "args": args, "client": "e2e"}).to_string().as_bytes(), &peer());
            println!("{action} -> {v}");
            answers.borrow_mut().push(v.clone());
            v
        };
        let params = json!({"host": "127.0.0.1", "port": port.to_string(), "user": "tester"});
        let sftp = |secret: Value, extra: Value| { let mut a = json!({"type": "sftp", "params": params, "secrets": {"pass": secret}}); for (k, v) in extra.as_object().unwrap() { a[k] = v.clone(); } a };
        let pw_file = |name: &str, mode: u32| { let f = home.join(name); std::fs::write(&f, format!("{pw}\n")).unwrap(); std::fs::set_permissions(&f, std::fs::Permissions::from_mode(mode)).unwrap(); f };
        // drive.test: by value, wrong, from a file (deleted after), a file others can read, the user cancels
        assert_eq!(call("drive.test", sftp(json!({"from": "value", "value": pw}), json!({})))["result"]["folders"], 2);
        let v = call("drive.test", sftp(json!({"from": "value", "value": "not-the-password"}), json!({})));
        assert_eq!((v["code"].as_str(), v["error"].as_str()), (Some("failed"), Some("Could not sign in: wrong user name or password")));
        let f = pw_file("pw1", 0o600);
        assert_eq!(call("drive.test", sftp(json!({"from": "file", "path": f.to_string_lossy(), "delete": true}), json!({})))["result"]["folders"], 2);
        assert!(!f.exists(), "the file is deleted after reading");
        let f = pw_file("pw2", 0o644);
        assert_eq!(call("drive.test", sftp(json!({"from": "file", "path": f.to_string_lossy()}), json!({})))["code"], "refused");
        std::fs::remove_file(&f).unwrap();
        let t = std::thread::spawn(|| reply(None));
        assert_eq!(call("drive.test", sftp(json!({"from": "user"}), json!({})))["code"], "denied");
        t.join().unwrap();
        // drive.add: by value, from a file, from the user (the job waits for the user meanwhile)
        let id1 = call("drive.add", sftp(json!({"from": "value", "value": pw}), json!({"name": "By value", "folder": "a"})))["result"]["id"].as_str().expect("added").to_string();
        let f = pw_file("pw3", 0o600);
        let id2 = call("drive.add", sftp(json!({"from": "file", "path": f.to_string_lossy(), "delete": true}), json!({"name": "From file", "folder": "b"})))["result"]["id"].as_str().expect("added").to_string();
        let ctx = Ctx::of(&peer(), "e2e");
        let w = dispatch(&ctx, "drive.add", &sftp(json!({"from": "user"}), json!({"name": "From user"})), Duration::from_millis(500));
        println!("drive.add from the user -> {w}");
        assert_eq!(w["result"]["state"], "waiting_user", "{w}");
        assert!(w["result"]["what"].as_str().unwrap().contains("password"));
        reply(Some(&pw));
        let done = job_wait(w["result"]["job"].as_str().unwrap(), Duration::from_secs(60));
        answers.borrow_mut().push(done.clone());
        let id3 = done["result"]["id"].as_str().expect("added").to_string();
        // the sign-in J-MOUNT kept works; drive.change with the password by value keeps working
        let r3 = crate::find(&id3).unwrap()["remote"].as_str().unwrap().to_string();
        assert_eq!(crate::rclone_cmd(&["lsf", "--dirs-only", &format!("{r3}:")]).unwrap().lines().count(), 2);
        // a password given asks the user even when trusted: the hook plays the user's yes
        std::env::set_var("JM_AI_CONFIRM", "yes");
        let v = call("drive.change", json!({"id": id1, "params": params, "folder": "a", "secrets": {"pass": {"from": "value", "value": pw}}}));
        std::env::remove_var("JM_AI_CONFIRM");
        assert_eq!(v["result"]["moved"], false, "{v}");
        stop.store(true, Ordering::SeqCst);
        let (samples, helper, leaks) = sampler.join().unwrap();
        println!("process list: {samples} samples, {helper} with the rclone helper running, {} with the password", leaks.len());
        assert!(leaks.is_empty(), "password in the process list: {leaks:?}");
        assert!(samples > 20 && helper > 0, "the list was read while rclone's helper ran");
        // every file of the sandbox (rclone itself left out) and every answer
        fn walk(d: &Path, out: &mut Vec<PathBuf>) { for e in std::fs::read_dir(d).into_iter().flatten().flatten() { let p = e.path(); if p.is_symlink() { continue; } if p.is_dir() { walk(&p, out) } else { out.push(p) } } }
        let mut files = vec![]; walk(&home, &mut files);
        let hit: Vec<_> = files.iter().filter(|f| std::fs::read(f).is_ok_and(|b| String::from_utf8_lossy(&b).contains(&pw))).collect();
        println!("searched {} files: {hit:?}", files.len());
        assert!(hit.is_empty(), "password in a file: {hit:?}");
        assert!(files.iter().any(|f| f.ends_with("config/ai-log.jsonl")) && files.iter().any(|f| f.ends_with("config/rclone.conf")));
        assert!(!answers.borrow().iter().any(|a| a.to_string().contains(&pw)), "password in an answer");
        let log = std::fs::read_to_string(log_path()).unwrap();
        for how in ["\"from\":\"value\"", "\"from\":\"file\"", "\"from\":\"user\"", "[secret]"] { assert!(log.contains(how), "{how} in the log"); }
        for id in [id1, id2, id3] { crate::remove_mount(id, "DELETE".into()).unwrap(); }
        assert!(Command::new("pgrep").args(["-f", &format!("{} rcd --rc-addr", crate::rclone().display())]).output().unwrap().stdout.is_empty(), "no helper left");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The whole life of a mount through the real `jmount` program and the real socket, in a throwaway HOME (a local
    /// `rclone serve sftp` is the "server", a real NFS mount of it in the sandbox): add, connect, write a file, see it
    /// uploaded, a removal refused while a file waits, disconnect, remove; and at level "ask" an add waits for the user.
    /// Everything started is stopped at the end (or by the guard when a check fails). Never a mount of the user.
    /// Run through scripts/tests/ai.sh (needs JM_RCLONE and JM_AI_E2E_CLI).
    #[test] #[ignore] fn e2e_flow() {
        use std::process::{Child, Command, Stdio};
        struct Server(Option<Child>);
        impl Server {
            fn stop(&mut self) { if let Some(mut c) = self.0.take() { let _ = c.kill(); let _ = c.wait(); } }
        }
        impl Drop for Server { fn drop(&mut self) { self.stop(); } }
        /// Stops every mount of the sandbox, whatever happened (a failed check included).
        struct Guard(PathBuf);
        impl Drop for Guard { fn drop(&mut self) {
            for m in crate::load_all() {
                let id = m["id"].as_str().unwrap_or("");
                if id.is_empty() || !crate::supervisor_running(id) { continue; }
                let _ = std::fs::write(crate::data_dir().join(format!("run/{id}.stop")), b"");
                for _ in 0..40 { if !crate::supervisor_running(id) { break; } std::thread::sleep(Duration::from_millis(500)); }
            }
            stop();
        } }
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let rclone_bin = std::env::var("JM_RCLONE").expect("set JM_RCLONE");
        let cli = std::env::var("JM_AI_E2E_CLI").expect("set JM_AI_E2E_CLI");
        let home = sandbox("flow");
        crate::write_json(&crate::app_file(), &json!({"aiAccess": "trusted", "notifications": false})).unwrap();
        std::os::unix::fs::symlink(&rclone_bin, crate::rclone()).unwrap();
        std::fs::write(crate::rconf(), "").unwrap();
        // placeholders take every low id and every rc port, so nothing here can be taken for a mount of the user
        crate::write_json(&crate::mounts_file(), &json!((2..32).map(|n| json!({"id": format!("m{n}"), "name": format!("placeholder{n}"), "dir": home.join(format!("placeholder{n}")).to_string_lossy(), "rc_port": 5578 + n, "remote": ""})).collect::<Vec<_>>())).unwrap();
        let sock = sock_path();
        apply();
        assert!(sock.exists() && problem().is_none(), "{:?}", problem());
        let _guard = Guard(home.clone());
        let pw = format!("Pw-{}-k3Qz", std::process::id());
        let served = home.join("served");
        std::fs::create_dir_all(served.join("share")).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let start_server = || {
            let c = Command::new(crate::rclone()).args(["serve", "sftp", &served.to_string_lossy(), "--addr", &format!("127.0.0.1:{port}"), "--user", "tester"])
                .env("RCLONE_PASS", &pw).env("RCLONE_CONFIG", crate::rconf()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
            let t0 = Instant::now();
            while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() { assert!(t0.elapsed() < Duration::from_secs(10), "server did not start"); std::thread::sleep(Duration::from_millis(100)); }
            Server(Some(c))
        };
        let mut srv = start_server();
        // one call through the real program: JSON on stdin, one JSON answer line on stdout
        let call = |action: &str, args: Value| -> Value {
            use std::io::Write as _;
            let mut c = Command::new(&cli).args(["call", action]).env("JMOUNT_SOCKET", &sock).env("JMOUNT_CLIENT", "e2e-flow")
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
            c.stdin.take().unwrap().write_all(args.to_string().as_bytes()).unwrap();
            let o = c.wait_with_output().unwrap();
            let v: Value = serde_json::from_slice(&o.stdout).unwrap_or_else(|_| panic!("no JSON from jmount call {action}: {:?}", String::from_utf8_lossy(&o.stdout)));
            println!("{action} -> exit {:?} {v}", o.status.code());
            assert_eq!(o.status.success(), v["ok"] == true, "exit code follows ok");
            assert!(!v.to_string().contains(&pw), "password in an answer");
            v
        };
        let drive_state = |id: &str| -> Value { call("status", json!({}))["result"]["mounts"].as_array().unwrap().iter().find(|m| m["id"] == id).cloned().unwrap_or(json!({})) };
        let wait = |what: &str, secs: u64, f: &dyn Fn() -> bool| { let t0 = Instant::now(); while t0.elapsed() < Duration::from_secs(secs) { if f() { return; } std::thread::sleep(Duration::from_millis(500)); } panic!("timed out: {what}"); };
        let add = json!({"name": "Sandbox Share", "type": "sftp", "params": {"host": "127.0.0.1", "port": port.to_string(), "user": "tester"}, "folder": "share", "secrets": {"pass": {"from": "value", "value": pw}}});

        // level "ask": an add waits for the user; the user (the test hook) says no; nothing was added
        crate::write_json(&crate::app_file(), &json!({"aiAccess": "ask", "notifications": false})).unwrap();
        std::env::set_var("JM_AI_CONFIRM", "no");
        let v = call("drive.add", add.clone());
        std::env::remove_var("JM_AI_CONFIRM");
        assert_eq!(v["code"], "denied", "{v}");
        assert!(!call("drive.list", json!({}))["result"].as_array().unwrap().iter().any(|d| d["name"] == "Sandbox Share"), "nothing added after a no");
        // level "trusted": it runs at once
        crate::write_json(&crate::app_file(), &json!({"aiAccess": "trusted", "notifications": false})).unwrap();
        let id = call("drive.add", add)["result"]["id"].as_str().expect("added").to_string();
        let dir = PathBuf::from(call("drive.get", json!({"id": id}))["result"]["dir"].as_str().unwrap());
        assert!(dir.starts_with(&home), "the mount lives in the sandbox: {dir:?}");
        assert_eq!(call("drive.connect", json!({"id": id}))["ok"], true);
        wait("connected", 90, &|| drive_state(&id)["status"] == "connected");
        // a file written into the mount reaches the server, and status says nothing waits any more
        std::fs::write(dir.join("one.txt"), b"hello from the sandbox").unwrap();
        wait("uploaded", 90, &|| served.join("share/one.txt").exists() && { let d = drive_state(&id); d["cacheWaiting"] == 0 && d["uploading"] == 0 && d["queued"] == 0 });
        assert_eq!(std::fs::read(served.join("share/one.txt")).unwrap(), b"hello from the sandbox");
        // a removal is refused while connected
        let v = call("drive.remove", json!({"id": id}));
        assert!(v["ok"] == false && v["error"].as_str().unwrap().contains("Disconnect"), "{v}");
        // a file that waits to upload: the server goes away, a file is written, the mount is disconnected
        srv.stop();
        std::fs::write(dir.join("waiting.txt"), b"not up yet").unwrap();
        wait("a file waits", 30, &|| drive_state(&id)["cacheWaiting"].as_u64().unwrap_or(0) > 0);
        let v = call("drive.disconnect", json!({"id": id}));
        println!("disconnect with a waiting file -> {v}");
        wait("disconnected", 120, &|| drive_state(&id)["status"] == "disconnected");
        let v = call("drive.remove", json!({"id": id}));
        assert!(v["ok"] == false && v["error"].as_str().unwrap().contains("haven't been uploaded"), "removal refused while a file waits: {v}");
        assert!(call("drive.list", json!({}))["result"].as_array().unwrap().iter().any(|d| d["id"] == id.as_str()), "the mount is still there");
        // the server answers again: the waiting file goes up, then it can be removed
        srv = start_server();
        assert_eq!(call("drive.connect", json!({"id": id}))["ok"], true);
        wait("connected again", 90, &|| drive_state(&id)["status"] == "connected");
        wait("waiting file uploaded", 90, &|| served.join("share/waiting.txt").exists() && { let d = drive_state(&id); d["cacheWaiting"] == 0 && d["uploading"] == 0 && d["queued"] == 0 });
        assert_eq!(std::fs::read(served.join("share/waiting.txt")).unwrap(), b"not up yet");
        assert_eq!(call("drive.disconnect", json!({"id": id}))["ok"], true);
        wait("disconnected", 60, &|| drive_state(&id)["status"] == "disconnected");
        assert_eq!(call("drive.remove", json!({"id": id}))["ok"], true);
        assert!(!call("drive.list", json!({}))["result"].as_array().unwrap().iter().any(|d| d["id"] == id.as_str()), "removed");
        assert!(served.join("share/one.txt").exists(), "removing a mount never touches the server");
        // the audit log has the run, and never the password
        let log = std::fs::read_to_string(log_path()).unwrap();
        assert!(log.contains("\"client\":\"e2e-flow\"") && log.contains("drive.remove") && !log.contains(&pw));
        drop(_guard);
        drop(srv);
        crate::write_json(&crate::app_file(), &json!({"aiAccess": "off"})).unwrap();
        apply();
        assert!(!sock.exists());
        assert!(Command::new("pgrep").args(["-f", &format!("{} ", crate::rclone().display())]).output().unwrap().stdout.is_empty(), "no rclone of the sandbox left");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The whole door over a real socket, in a throwaway HOME: on → socket 600 and answers; off → no socket.
    /// Runs on its own (it binds a socket and changes HOME):  cargo test aichan::tests::e2e_socket -- --ignored
    /// With JM_AI_E2E_CLI=<path to the jmount program> it also asks through that program.
    #[test] #[ignore] fn e2e_socket() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = sandbox("e2e");
        let sock = sock_path();
        crate::write_json(&crate::app_file(), &json!({"aiAccess": false})).unwrap();
        apply();
        assert!(!sock.exists(), "off = no socket");
        crate::write_json(&crate::app_file(), &json!({"aiAccess": true})).unwrap();
        apply();
        assert!(sock.exists() && problem().is_none());
        assert_eq!(std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777, 0o600);
        let talk = |req: &str| -> Value {
            let mut s = UnixStream::connect(&sock).unwrap();
            s.write_all(req.as_bytes()).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            assert!(out.ends_with('\n'));
            serde_json::from_str(out.trim_end()).unwrap()
        };
        let v = talk("{\"v\":1,\"action\":\"status\",\"client\":\"e2e\"}\n");
        assert_eq!((v["ok"].as_bool(), v["result"]["aiAccess"].as_str()), (Some(true), Some("ask")), "{v}");
        assert_eq!(talk("{\"v\":1,\"action\":\"drive.list\"}\n")["result"], json!([]));
        assert_eq!(talk("garbage\n")["code"], "bad_input");
        let mut big = vec![b'x'; MAX_REQUEST + 10]; big.push(b'\n');
        let mut s = UnixStream::connect(&sock).unwrap();
        let _ = s.write_all(&big);
        let mut out = String::new(); let _ = s.read_to_string(&mut out);
        assert!(out.is_empty() || out.contains("too long"), "{out}");
        std::env::set_var("JM_AI_CONFIRM", "no");
        assert_eq!(talk("{\"v\":1,\"action\":\"history.clear\",\"client\":\"e2e\"}\n")["code"], "denied");
        std::env::remove_var("JM_AI_CONFIRM");
        if let Ok(cli) = std::env::var("JM_AI_E2E_CLI") {
            let o = std::process::Command::new(cli).args(["call", "status"]).env("JMOUNT_SOCKET", &sock).env("JMOUNT_CLIENT", "e2e-cli")
                .stdin(std::process::Stdio::null()).output().unwrap();
            let v: Value = serde_json::from_slice(&o.stdout).unwrap();
            assert_eq!(v["ok"], true, "{v}");
        }
        let l = log_lines();
        assert!(l.iter().any(|e| e["action"] == "status" && e["client"] == "e2e" && e["pid"].as_i64() == Some(std::process::id() as i64)), "{l:?}");
        crate::write_json(&crate::app_file(), &json!({"aiAccess": false})).unwrap();
        apply();
        assert!(!sock.exists(), "off again = socket gone");
        assert!(UnixStream::connect(&sock).is_err());
        // the setting on but the path too long: refused with a reason, no socket anywhere else
        let long = PathBuf::from("/tmp").canonicalize().unwrap().join(format!("jm-ai-{}-{}", "x".repeat(40), std::process::id()));
        std::env::set_var("HOME", &long); crate::ensure_dirs();
        crate::write_json(&crate::app_file(), &json!({"aiAccess": true})).unwrap();
        apply();
        assert!(problem().is_some_and(|p| p.contains("too long")) && !sock_path().exists());
        stop();
        let _ = std::fs::remove_dir_all(&long);
        let _ = std::fs::remove_dir_all(home);
    }
}
