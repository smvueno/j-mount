//! The action table: everything an AI on this Mac may ask J-MOUNT to do (docs/plans/2026-12-14-ai-tool.md).
//!
//! One entry point, `run(name, args)`. Each action has a name, a tier (data), an input shape and a handler that calls the
//! function the window already calls, so every rule that protects files today (uploads waiting, drive still connected,
//! files only on this Mac, the fence, same mount twice) stays inside those functions and holds here too.
//!
//! Answer shape (the protocol): `{"ok":true,"result":…}` or `{"ok":false,"code":"…","error":"one plain sentence"}`.
//! Codes used here: `unknown_action`, `bad_input`, `refused`, `failed`.
//!
//! Tiers (data in the table): `read` answers, `run` does it, `confirm` may ask the user. Whether a call asks NOW depends
//! on the AI access level and on the arguments (`effective_tier`, section 9 of the plan):
//! - both levels ask for: giving access or making public (`share.change`), a public link (`link.get` off Google),
//!   changing where a mount points or its password/key (`drive.change`), replacing the Google key (`key.google.set`);
//! - level "ask" also asks for: `drive.add`, `drive.add_google`, `drive.remove`, `drive.clear_cache`, `upload.start`,
//!   `template.delete`, `history.clear` (`ASK_LEVEL`);
//! - taking access away never asks; `aiAccess` may only be set to "off" here, and that never asks.
//!   Level "off" decides like "ask" (the strictest), though the channel answers `off` before it gets here.
//!
//! `run` blocks (some functions wait for rclone, disconnecting waits for uploads): call it from a worker thread
//! (`spawn_blocking`), never from inside an async task.

use crate::aichan::Level;
use crate::{conn, safe, secrets, uploads};
use serde_json::{json, Map, Value};
use std::future::Future;
use std::path::{Component, Path};

// ---------- shapes ----------
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tier { Read, Run, Confirm }
impl Tier { pub fn name(self) -> &'static str { match self { Tier::Read => "read", Tier::Run => "run", Tier::Confirm => "confirm" } } }

#[derive(Clone, Copy)]
enum Ty { Str, Num, Bool, List, Obj }
struct Field { name: &'static str, ty: Ty, req: bool, desc: &'static str }
const fn f(name: &'static str, ty: Ty, req: bool, desc: &'static str) -> Field { Field { name, ty, req, desc } }

/// An error answer: (code, one plain sentence).
struct E(&'static str, String);
type R = Result<Value, E>;
fn bad(m: impl Into<String>) -> E { E("bad_input", m.into()) }
fn refused(m: impl Into<String>) -> E { E("refused", m.into()) }
fn failed(m: impl Into<String>) -> E { E("failed", m.into()) }
/// A reused function's error sentence.
fn fail<T>(r: Result<T, String>) -> Result<T, E> { r.map_err(failed) }

struct Action { name: &'static str, tier: Tier, desc: &'static str, input: &'static [Field], handler: fn(&Value) -> R }

fn block<F: Future>(fut: F) -> F::Output { tauri::async_runtime::block_on(fut) }

// ---------- the table ----------
const ID: Field = f("id", Ty::Str, true, "Mount id, as listed by drive.list");
const PATH: Field = f("path", Ty::Str, true, "Absolute path of an item inside a connected J-MOUNT mount");
const NAME: Field = f("name", Ty::Str, true, "Mount name (shown in Finder; the mount's folder follows it)");
const KIND: Field = f("type", Ty::Str, true, "Server type: sftp, ftp, webdav or smb");
const PARAMS: Field = f("params", Ty::Obj, true, "Connection details for the type: host, port, user, key_file (sftp), tls (ftp), url, vendor (webdav), share, domain (smb). No passwords here: they go in secrets");
/// How an AI hands over a password. The default it is told to use: from a file or from the user (user decision 2026-12-14).
const SECRETS: Field = f("secrets", Ty::Obj, false, "Passwords, by field: pass (all types), key_file_pass (sftp, the key file's password). Each is one of {\"from\":\"user\"} (J-MOUNT asks the user in its own window; you never see it; answer comes after job.wait), {\"from\":\"file\",\"path\":\"/abs/path\",\"delete\":true} (a file only you can read, mode 600, in /tmp or $TMPDIR; no other place is read) or {\"from\":\"value\",\"value\":\"…\"} (only when the user gave you the password for this; prefer user or file)");
const FOLDER: Field = f("folder", Ty::Str, false, "Folder inside the server to use as the mount's top (default: the top; sftp and ftp: default is the home folder, start with / for a path from the top of the server, \"/\" is the whole server)");

static TABLE: &[Action] = &[
    // status and read
    Action { name: "status", tier: Tier::Read, desc: "Mounts with connection state, uploads running/waiting, errors, cache line, AI access and Keychain-safe state", input: &[], handler: status },
    Action { name: "drive.list", tier: Tier::Read, desc: "All mounts: id, name, type, what it can do, folder, settings (no sign-in data)", input: &[], handler: drive_list },
    Action { name: "drive.get", tier: Tier::Read, desc: "One mount: name, type, what it can do, folder, settings", input: &[ID], handler: drive_get },
    Action { name: "drive.connection", tier: Tier::Read, desc: "Server details of a server mount: host, user, folder; whether a password is kept (never the password)", input: &[ID], handler: drive_connection },
    Action { name: "setup.status", tier: Tier::Read, desc: "What is still missing on this Mac (Google key, Finder extension, mounts, volume access)", input: &[], handler: setup_status },
    Action { name: "job.wait", tier: Tier::Read, desc: "Wait for a job that waits for the user (up to 50 seconds)", input: &[f("job", Ty::Str, true, "Job id"), f("seconds", Ty::Num, false, "How long to wait, at most 50")], handler: job_wait },
    Action { name: "actions.list", tier: Tier::Read, desc: "Every action with its input shape and tier", input: &[], handler: actions_list },
    Action { name: "logs.read", tier: Tier::Read, desc: "Read the end of a log, newest last, to find out why a mount misbehaves. kind \"drive\" (default, needs id): the mount's rclone log (transfers, listing errors, rate limits, 403/404, cache). kind \"connection\" (needs id): the mount's supervisor log (connect, disconnect, restarts, network or VPN waits, local-network blocks). kind \"ai\": the log of what AI programs asked J-MOUNT to do (no id). Answers {lines: [...]} with the last matching lines (default 100, at most 500; each line cut at 2000 characters); an empty list when there is no log yet. contains: only lines with this text (case-insensitive), e.g. \"error\" or a file name. Passwords, tokens and secrets are replaced by [secret]", input: &[f("id", Ty::Str, false, "Mount id, as listed by drive.list (kinds drive and connection)"), f("kind", Ty::Str, false, "drive (default), connection or ai"), f("lines", Ty::Num, false, "How many lines, 1 to 500 (default 100)"), f("contains", Ty::Str, false, "Only lines containing this text, case-insensitive")], handler: logs_read },
    // drives
    Action { name: "drive.test", tier: Tier::Run, desc: "Try a server connection without adding it. Answers the number of top folders, or one sentence on what is wrong", input: &[KIND, PARAMS, FOLDER, SECRETS], handler: drive_test },
    Action { name: "drive.add", tier: Tier::Confirm, desc: "Add a server mount (the connection is tried first; the same place twice is refused). Answers the new mount's id. Asks the user first when AI access is set to \"ask\".", input: &[NAME, KIND, PARAMS, FOLDER, SECRETS], handler: drive_add },
    Action { name: "drive.add_google", tier: Tier::Confirm, desc: "Add a Google Drive mount after sign-in. Asks the user first when AI access is set to \"ask\".", input: &[NAME, f("remote", Ty::Str, true, "Sign-in name from signin.google.start"), f("drive", Ty::Str, false, "Shared drive id from google.drives (empty = My Drive)"), f("folder", Ty::Str, false, "Folder id from google.folders (empty = the top of the mount)")], handler: drive_add_google },
    Action { name: "google.drives", tier: Tier::Read, desc: "After the Google sign-in: My Drive and the shared drives of the Google account, as {id, name}", input: &[f("remote", Ty::Str, true, "Sign-in name from signin.google.start")], handler: google_drives },
    Action { name: "google.folders", tier: Tier::Read, desc: "After the Google sign-in: the folders directly inside a Google Drive or folder, as {id, name}", input: &[f("remote", Ty::Str, true, "Sign-in name from signin.google.start"), f("drive", Ty::Str, false, "Shared drive id (empty = My Drive)"), f("folder", Ty::Str, false, "Folder id (empty = the top of the mount)")], handler: google_folders },
    Action { name: "drive.connect", tier: Tier::Run, desc: "Connect a mount", input: &[ID], handler: drive_connect },
    Action { name: "drive.disconnect", tier: Tier::Run, desc: "Disconnect a mount cleanly (uploads stay safe in the cache). Waits until it is off", input: &[ID], handler: drive_disconnect },
    Action { name: "drive.reload", tier: Tier::Run, desc: "Re-read a connected mount from the cloud now", input: &[ID], handler: drive_reload },
    Action { name: "drive.rename", tier: Tier::Run, desc: "Rename a mount (its folder follows at the next connect)", input: &[ID, NAME], handler: drive_rename },
    Action { name: "drive.settings.set", tier: Tier::Run, desc: "Change a mount's settings. Allowed keys: cacheMaxGB, cacheMaxHours, minFreeGB (numbers), readOnly, connectAtLogin, requireVpn (true/false)", input: &[ID, f("settings", Ty::Obj, true, "Only the keys to change")], handler: drive_settings_set },
    Action { name: "drive.order", tier: Tier::Run, desc: "Put the mounts in this order (ids not listed keep their place after the listed ones)", input: &[f("ids", Ty::List, true, "Mount ids in the wanted order")], handler: drive_order },
    Action { name: "drive.change", tier: Tier::Confirm, desc: "Change a server mount's connection (tried first). Asks the user first when the server, user, folder or key changes or a password is given; a different place then empties the mount's cache (refused while files wait to upload)", input: &[ID, PARAMS, FOLDER, SECRETS], handler: drive_change },
    Action { name: "drive.clear_cache", tier: Tier::Confirm, desc: "Empty a mount's local cache (refused while files wait to upload). Answers the bytes freed. Asks the user first when AI access is set to \"ask\".", input: &[ID], handler: drive_clear_cache },
    Action { name: "drive.remove.check", tier: Tier::Read, desc: "What blocks removing a mount: connected, uploads, files only on this Mac, cache size", input: &[ID], handler: drive_remove_check },
    Action { name: "drive.remove", tier: Tier::Confirm, desc: "Remove a mount from J-MOUNT (never touches the cloud; refused while connected or files wait to upload). Asks the user first when AI access is set to \"ask\".", input: &[ID], handler: drive_remove },
    // sign-ins and keys
    Action { name: "key.google.status", tier: Tier::Read, desc: "Whether a Google sign-in key is set (never the key)", input: &[], handler: key_google_status },
    Action { name: "key.google.set", tier: Tier::Confirm, desc: "Set the Google sign-in key. Replacing a key that is already set asks the user first", input: &[f("client_id", Ty::Str, true, "OAuth client id"), f("client_secret", Ty::Obj, true, "OAuth client secret, as a secret: {\"from\":\"user\"}, {\"from\":\"file\",\"path\":…} or {\"from\":\"value\",\"value\":…} (prefer user or file)")], handler: key_google_set },
    Action { name: "signin.google.start", tier: Tier::Run, desc: "Start the Google sign-in: the browser opens and the user picks the account (the answer waits as waiting_user; use job.wait). Needs the key from key.google.set. Answers {remote, account}", input: &[], handler: signin_google_start },
    Action { name: "signin.cancel", tier: Tier::Run, desc: "Cancel a sign-in that waits for the browser, and throw away a finished one no mount uses", input: &[f("remote", Ty::Str, false, "Sign-in name from signin.google.start, when it already finished")], handler: signin_cancel },
    // settings
    Action { name: "settings.get", tier: Tier::Read, desc: "App settings that AI access may read", input: &[], handler: settings_get },
    Action { name: "settings.set", tier: Tier::Run, desc: "Change app settings. Allowed keys: notifications, vpnOnlyAll, blockJunk, keepMountsOnQuit (true/false), bwLimitMB (number), aiAccess (only \"off\": turns AI access off at once; only the user turns it on)", input: &[f("settings", Ty::Obj, true, "Only the keys to change")], handler: settings_set },
    // templates and uploads
    Action { name: "template.list", tier: Tier::Read, desc: "Upload templates, name parts and the mounts they can use", input: &[], handler: template_list },
    Action { name: "template.save", tier: Tier::Run, desc: "Save an upload template (a new one without id, or replace one with its id). Answers the id", input: &[f("template", Ty::Obj, true, "The template as template.list shows it")], handler: template_save },
    Action { name: "template.delete", tier: Tier::Confirm, desc: "Delete an upload template (J-MOUNT keeps a copy for 30 days). Asks the user first when AI access is set to \"ask\".", input: &[f("id", Ty::Str, true, "Template id")], handler: template_delete },
    Action { name: "template.try", tier: Tier::Read, desc: "Show where each file of a local folder would go with a template (changes nothing)", input: &[f("template", Ty::Obj, true, "The template"), PATH_LOCAL], handler: template_try },
    Action { name: "upload.plan", tier: Tier::Read, desc: "Dry run of an upload with a saved template: what would be copied where", input: &[PATH_LOCAL, f("template", Ty::Str, true, "Template id"), f("items", Ty::List, false, "Names of the selected items inside the folder")], handler: upload_plan },
    Action { name: "upload.start", tier: Tier::Confirm, desc: "Start an upload with a saved template. Asks the user first when AI access is set to \"ask\".", input: &[PATH_LOCAL, f("template", Ty::Str, true, "Template id"), f("items", Ty::List, false, "Names of the selected items inside the folder")], handler: upload_start },
    Action { name: "upload.cancel", tier: Tier::Run, desc: "Cancel the running upload", input: &[], handler: upload_cancel },
    // share, links, shortcuts
    Action { name: "share.info", tier: Tier::Read, desc: "Who can see an item on Google Drive", input: &[PATH], handler: share_info },
    Action { name: "share.change", tier: Tier::Confirm, desc: "Change who can see an item on Google Drive. action: public, add, role, remove, limit, unlimit. At level trusted: adding a person on the user’s approved list, or a view-only “anyone with the link” share (up to the user’s daily limit), runs at once; any other giving of access (a new person, edit rights, past the limit) asks the user first. At level ask every giving of access asks. Taking access away never asks. To hand the user a link: share.change public reader, then link.get", input: &[PATH, f("action", Ty::Str, true, "public, add, role, remove, limit or unlimit"), f("email", Ty::Str, false, "Person to add"), f("role", Ty::Str, false, "reader, commenter or writer"), f("perm_id", Ty::Str, false, "Permission id from share.info (role, remove)"), f("notify", Ty::Bool, false, "Send the person an email (add)"), f("message", Ty::Str, false, "Text of that email"), f("target", Ty::Str, false, "Where an inherited permission lives (from share.info)")], handler: share_change },
    Action { name: "link.get", tier: Tier::Confirm, desc: "A link to an item. Google Drive mounts: the item's own link, changes nothing, never asks. Other types: makes a public link, which asks the user first", input: &[PATH], handler: link_get },
    Action { name: "shortcut.create", tier: Tier::Run, desc: "Make a J-MOUNT shortcut to an item on the Desktop", input: &[PATH], handler: shortcut_create },
    // history
    Action { name: "history.list", tier: Tier::Read, desc: "Finished transfers and deletions, newest first", input: &[f("limit", Ty::Num, false, "How many (default 50, at most 500)")], handler: history_list },
    Action { name: "history.clear", tier: Tier::Confirm, desc: "Clear the history (J-MOUNT keeps a copy for 30 days). Asks the user first when AI access is set to \"ask\".", input: &[], handler: history_clear },
];
const PATH_LOCAL: Field = f("path", Ty::Str, true, "Absolute path of a local file or folder on this Mac");

fn lookup(name: &str) -> Option<&'static Action> { TABLE.iter().find(|a| a.name == name) }

/// Asked only at level "ask"; at "trusted" these run (each has its own safety net: refusals inside the reused
/// functions, the 30-day copy, the notification, the audit log).
const ASK_LEVEL: &[&str] = &["drive.add", "drive.add_google", "drive.remove", "drive.clear_cache", "upload.start", "template.delete", "history.clear"];

/// What this call needs now: `Read`, `Run` (do it) or `Confirm` (ask the user first). See the top of this file.
fn effective_tier(a: &Action, args: &Value, level: Level) -> Tier {
    if a.tier == Tier::Read { return Tier::Read; }
    let always = match a.name {
        "share.change" => share_asks(args, level, &approved_people(), crate::app_settings()["aiViewLinks"].as_bool().unwrap_or(true), view_links_today(), links_limit()),
        // a public link on a non-Google drive is made by rclone and can be opened by anyone
        "link.get" => matches!(args["path"].as_str().and_then(|p| crate::locate(p).ok()), Some((_, _, m)) if conn::provider(&m) != "drive"),
        "drive.change" => drive_change_asks(args),
        "key.google.set" => crate::client_creds().is_ok(),
        _ => false,
    };
    if always || (level != Level::Trusted && ASK_LEVEL.contains(&a.name)) { Tier::Confirm } else { Tier::Run }
}
/// Adding a person, making public, letting the folder's people see it again, or raising a role. Taking access away
/// (remove, limit, a role down to reader) never asks.
fn share_gives_access(args: &Value) -> bool {
    match s(args, "action") { "remove" | "limit" => false, "role" => s(args, "role") != "reader", _ => true }
}
/// Max view-only links the AI makes without asking, per calendar day, when the user has not set `aiLinksPerDay`.
const VIEW_LINKS_PER_DAY: u32 = 20;
/// The user's daily limit (setting `aiLinksPerDay`, 0 to 1000; 0 = every link asks). Anything unusable means the default.
fn links_limit() -> u32 { limit_of(&crate::app_settings()["aiLinksPerDay"]) }
fn limit_of(v: &Value) -> u32 { v.as_f64().filter(|x| x.is_finite()).map(|x| x.round().clamp(0.0, 1000.0) as u32).unwrap_or(VIEW_LINKS_PER_DAY) }
/// Does this share.change ask? At "trusted" two kinds of giving access run: adding an approved person (reader, commenter
/// or writer) and a view-only link (not discoverable) while `links_on` and fewer than `limit` were made today. Anything else
/// that gives access asks at every level. Taking access away never asks.
fn share_asks(args: &Value, level: Level, approved: &[String], links_on: bool, used_today: u32, limit: u32) -> bool {
    if !share_gives_access(args) { return false; }
    if level != Level::Trusted { return true; }
    match s(args, "action") {
        "add" => {
            let em = s(args, "email").trim().to_lowercase();
            !(matches!(s(args, "role"), "reader" | "commenter" | "writer") && !em.is_empty() && approved.iter().any(|a| a.trim().to_lowercase() == em))
        }
        "public" => !(s(args, "role") == "reader" && links_on && used_today < limit),
        _ => true,
    }
}
fn approved_people() -> Vec<String> {
    crate::app_settings()["aiApprovedPeople"].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}
fn links_file() -> std::path::PathBuf { crate::data_dir().join("config/ai-links.json") }
fn day_key() -> String { let (y, m, d) = crate::templates::today(); format!("{y:04}-{m:02}-{d:02}") }
/// How many view-only links ran without asking on `day` (a counter file {"day","n"}; another day counts as 0).
fn used_on(v: &Value, day: &str) -> u32 { if v["day"] == day { v["n"].as_u64().unwrap_or(0) as u32 } else { 0 } }
fn view_links_today() -> u32 { used_on(&crate::read_json(&links_file()).unwrap_or(json!({})), &day_key()) }
fn count_view_link() {
    use std::os::unix::fs::OpenOptionsExt;
    let (day, n) = (day_key(), view_links_today() + 1);
    let _ = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(links_file());
    let _ = crate::write_json(&links_file(), &json!({"day": day, "n": n}));
}
/// "can view", "can comment", "can edit" for the notification.
fn role_words(r: &str) -> &'static str { match r { "commenter" => "can comment", "writer" => "can edit", _ => "can view" } }

/// A password or key given, or a different server, user, folder or key file than the mount has now (from
/// `conn::conn_info`, which never holds a secret; secrets are never compared). Unknown drive: the handler refuses.
fn drive_change_asks(args: &Value) -> bool {
    if args["secrets"].as_object().is_some_and(|o| !o.is_empty()) { return true; }
    let Some(m) = crate::find(s(args, "id")) else { return false };
    place_differs(conn::provider(&m), conn::conn_info(s(args, "id").into()).ok().as_ref(), &args["params"], s(args, "folder"))
}
/// Unknown now (no info) counts as different.
fn place_differs(kind: &str, now: Option<&Value>, params: &Value, folder: &str) -> bool {
    let Some(i) = now else { return true };
    let (old_p, old_f) = (&i["params"], i["folder"].as_str().unwrap_or(""));
    let t = |p: &Value, k: &str| p[k].as_str().unwrap_or("").trim().to_string();
    let f = |x: &str| x.trim().trim_matches('/').to_string();
    conn::target_key(kind, params, folder) != conn::target_key(kind, old_p, old_f) || f(folder) != f(old_f)
        || t(params, "key_file") != t(old_p, "key_file") || t(params, "domain") != t(old_p, "domain")
}

// ---------- entry points ----------
/// Run one action. Never panics on bad input; always returns the protocol answer.
pub fn run(action: &str, args: &Value) -> Value { run_with(action, args, false) }

/// Check a request without running it: the tier it needs, or the error answer (unknown action, bad input).
/// The channel asks the user for a confirm-tier action only after this passed.
pub fn check(action: &str, args: &Value) -> Result<Tier, Value> {
    let Some(a) = lookup(action) else {
        return Err(answer(Err(E("unknown_action", format!("There is no action called \u{201c}{action}\u{201d}. Use actions.list to see them.")))));
    };
    let args = if args.is_null() { json!({}) } else { args.clone() };
    check_input(a, &args).map_err(|e| answer(Err(e)))?;
    Ok(effective_tier(a, &args, crate::aichan::level()))
}

/// `confirmed` is the user's yes to a confirm-tier action: only the channel's prompt (aichan) sets it, after the user
/// clicked yes. Nothing in a request may.
pub fn run_with(action: &str, args: &Value, confirmed: bool) -> Value {
    let Some(a) = lookup(action) else {
        return answer(Err(E("unknown_action", format!("There is no action called \u{201c}{action}\u{201d}. Use actions.list to see them."))));
    };
    let args = if args.is_null() { json!({}) } else { args.clone() };
    if let Err(e) = check_input(a, &args) { return answer(Err(e)); }
    let tier = effective_tier(a, &args, crate::aichan::level());
    if tier == Tier::Confirm && !confirmed {
        return answer(Err(refused("This needs the user's confirmation in J-MOUNT.")));
    }
    CONFIRMED.with(|c| c.set(confirmed && tier == Tier::Confirm));
    let r = (a.handler)(&args);
    CONFIRMED.with(|c| c.set(false));
    answer(r)
}
thread_local! {
    /// The user said yes to the call this thread runs now (set only by `run_with`, around the handler).
    static CONFIRMED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
fn user_said_yes() -> bool { CONFIRMED.with(|c| c.get()) }

fn answer(r: R) -> Value {
    match r { Ok(v) => json!({"ok": true, "result": v}), Err(E(code, error)) => json!({"ok": false, "code": code, "error": error}) }
}

// ---------- input checks ----------
const MAX_TEXT: usize = 4096;
fn check_input(a: &Action, args: &Value) -> Result<(), E> {
    let Some(o) = args.as_object() else { return Err(bad("The arguments must be a JSON object.")) };
    for k in o.keys() {
        if !a.input.iter().any(|f| f.name == k) { return Err(bad(format!("{} does not take \u{201c}{k}\u{201d}.", a.name))); }
    }
    for fl in a.input {
        match o.get(fl.name) {
            None | Some(Value::Null) => if fl.req { return Err(bad(format!("{} needs \u{201c}{}\u{201d}.", a.name, fl.name))); },
            Some(v) => {
                let ok = match fl.ty { Ty::Str => v.is_string(), Ty::Num => v.is_number(), Ty::Bool => v.is_boolean(), Ty::List => v.as_array().is_some_and(|l| l.iter().all(Value::is_string)), Ty::Obj => v.is_object() };
                if !ok { return Err(bad(format!("\u{201c}{}\u{201d} has the wrong kind of value.", fl.name))); }
                if let Some(s) = v.as_str() { if s.len() > MAX_TEXT || s.contains('\0') { return Err(bad(format!("\u{201c}{}\u{201d} is not usable text.", fl.name))); } }
                if fl.name == "path" { check_path(v.as_str().unwrap_or(""))?; }
                if fl.name == "id" || fl.name == "remote" { check_id(v.as_str().unwrap_or(""), fl.name)?; }
                if fl.name == "client_secret" { secrets::check_spec(v).map_err(bad)?; }
                if fl.name == "remote" && a.name != "signin.cancel" && !is_google_signin(v.as_str().unwrap_or("")) { return Err(bad("That is not a Google sign-in from signin.google.start.")); }
                if a.name == "share.change" && fl.name == "action" && !SHARE_ACTIONS.contains(&v.as_str().unwrap_or("")) { return Err(bad("action must be public, add, role, remove, limit or unlimit.")); }
                if fl.name == "secrets" { for x in v.as_object().into_iter().flatten().map(|(_, x)| x) { secrets::check_spec(x).map_err(bad)?; } }
            }
        }
    }
    Ok(())
}
/// An absolute path without ".." parts (the rest of the checks, such as "inside a mount", are the reused functions').
fn check_path(p: &str) -> Result<(), E> {
    let path = Path::new(p);
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) { return Err(bad("The path must be absolute and have no \u{201c}..\u{201d} in it.")); }
    Ok(())
}
fn check_id(s: &str, what: &str) -> Result<(), E> {
    if s.is_empty() || s.len() > 64 || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') { return Err(bad(format!("\u{201c}{what}\u{201d} is not a valid name."))); }
    Ok(())
}
fn s<'a>(args: &'a Value, k: &str) -> &'a str { args[k].as_str().unwrap_or("") }
fn opt_s(args: &Value, k: &str) -> Option<String> { args[k].as_str().map(String::from) }
fn items_of(args: &Value) -> Option<Vec<String>> { args["items"].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(String::from)).collect()) }
fn drive_exists(id: &str) -> Result<Value, E> { crate::find(id).ok_or_else(|| bad("There is no mount with this id.")) }
fn good_name(n: &str) -> Result<String, E> {
    let n = n.trim();
    if n.is_empty() || n.chars().count() > 100 || n.chars().any(char::is_control) { return Err(bad("Give the mount a name of up to 100 characters.")); }
    Ok(n.to_string())
}
/// Passwords have their own door (`secrets`): one inside `params` is refused, so it can never slip past the forms.
fn no_passwords_in_params(args: &Value) -> Result<(), E> {
    if let Some(p) = args["params"].as_object() {
        if p.keys().any(|k| k == "pass" || k.ends_with("_pass") || k.contains("password") || k.contains("secret") || k.contains("token")) { return Err(bad("Passwords go in \u{201c}secrets\u{201d}, not in \u{201c}params\u{201d}.")); }
    }
    Ok(())
}
/// A drive as AI access sees it: no sign-in data, no internal numbers.
fn drive_view(m: &Value) -> Value {
    json!({"id": m["id"], "name": m["name"], "type": m["provider"], "service": m["service"], "dir": m["dir"], "caps": m["caps"], "settings": m["settings"]})
}

// ---------- handlers: status and read ----------
fn status(_: &Value) -> R {
    let mut st = crate::snapshot();
    let (bytes, waiting) = st["mounts"].as_array().map(|ms| ms.iter().fold((0u64, 0u64), |(b, w), m| (b + m["cacheBytes"].as_u64().unwrap_or(0), w + m["cacheWaiting"].as_u64().unwrap_or(0)))).unwrap_or((0, 0));
    st["cache"] = json!({"bytes": bytes, "filesWaiting": waiting});
    st["aiAccess"] = json!(crate::aichan::level().name());
    st["safe"] = safe::safe_status();
    if let Some(ms) = st["mounts"].as_array_mut() { for m in ms { if let Some(o) = m.as_object_mut() { o.remove("cacheFreesAt"); } } }
    Ok(st)
}
fn drive_list(_: &Value) -> R { Ok(json!(crate::load_all().iter().map(drive_view).collect::<Vec<_>>())) }
fn drive_get(a: &Value) -> R { Ok(drive_view(&drive_exists(s(a, "id"))?)) }
fn drive_connection(a: &Value) -> R { drive_exists(s(a, "id"))?; fail(conn::conn_info(s(a, "id").into())) }
fn setup_status(_: &Value) -> R { Ok(crate::setup_status_inner(crate::app_settings()["launchAtLogin"].as_bool().unwrap_or(false))) }
/// The job's final answer once it is done, else its state (`waiting_user` or `running`).
fn job_wait(a: &Value) -> R {
    let secs = a["seconds"].as_f64().unwrap_or(45.0).clamp(0.0, 50.0);
    let v = crate::aichan::job_wait(s(a, "job"), std::time::Duration::from_secs_f64(secs));
    if v["ok"] == true { return Ok(v["result"].clone()); }
    let code = match v["code"].as_str().unwrap_or("") {
        "off" => "off", "unknown_action" => "unknown_action", "bad_input" => "bad_input", "refused" => "refused",
        "denied" => "denied", "busy" => "busy", _ => "failed",
    };
    Err(E(code, v["error"].as_str().unwrap_or("The job failed.").to_string()))
}
fn actions_list(_: &Value) -> R { Ok(list_json()) }

/// Every action with input shape (JSON-schema style, so the MCP mode can hand it on as it is).
pub fn list_json() -> Value {
    json!(TABLE.iter().map(|a| {
        let mut props = Map::new();
        for fl in a.input {
            let t = match fl.ty { Ty::Str => "string", Ty::Num => "number", Ty::Bool => "boolean", Ty::List => "array", Ty::Obj => "object" };
            let mut p = json!({"type": t, "description": fl.desc});
            if matches!(fl.ty, Ty::List) { p["items"] = json!({"type": "string"}); }
            props.insert(fl.name.into(), p);
        }
        let required: Vec<&str> = a.input.iter().filter(|fl| fl.req).map(|fl| fl.name).collect();
        json!({"name": a.name, "tool": format!("jmount_{}", a.name.replace('.', "_")), "tier": a.tier.name(), "description": a.desc,
               "input": {"type": "object", "properties": props, "required": required, "additionalProperties": false}})
    }).collect::<Vec<_>>())
}

// ---------- handlers: drives ----------
// ---------- secrets in (secrets.rs) ----------
fn secret_label(field: &str) -> &'static str { if field == "key_file_pass" { "password of the key file" } else { "password" } }
/// "the SFTP server “host” as “user”": what a password is for, in the user's words (text from the request kept to one short line).
pub(crate) fn place_words(kind: &str, p: &Value) -> String {
    let q = |s: &str| format!("\u{201c}{}\u{201d}", crate::aichan::plain(s));
    // the whole place: a port or a share that differs is a different server, and the question must show it
    let port = p.get("port").map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).filter(|x| !x.is_empty() && x != "null");
    let at = if kind == "webdav" { s(p, "url").to_string() } else {
        let mut a = s(p, "host").to_string();
        if let Some(port) = port { a = format!("{a}:{port}"); }
        if !s(p, "share").is_empty() { a = format!("{a}/{}", s(p, "share")); }
        a
    };
    let at = at.as_str();
    let user = s(p, "user");
    format!("the {} {}{}", conn::service_name(kind), q(at), if user.is_empty() { String::new() } else { format!(" as {}", q(user)) })
}
/// `params` with the call's secrets filled in, and the secrets (to clean error sentences of them). Only the type's own
/// secret fields (conn::secret_fields) are taken; all are checked before anyone is asked or any file is read.
fn with_secrets(a: &Value, kind: &str, purpose: &str) -> Result<(Value, Vec<String>), E> {
    let mut p = a["params"].clone();
    let mut got = vec![];
    let Some(given) = a["secrets"].as_object() else { return Ok((p, got)) };
    let fields = conn::secret_fields(kind);
    if let Some(k) = given.keys().find(|k| !fields.contains(&k.as_str())) {
        return Err(bad(if fields.is_empty() { format!("This type takes no secrets (\u{201c}{k}\u{201d}).") } else { format!("\u{201c}{k}\u{201d} is not a secret of this type. It takes: {}.", fields.join(", ")) }));
    }
    for (k, spec) in given {
        let v = secrets::resolve(spec, &secrets::Ask { field: secret_label(k).into(), purpose: purpose.into() }).map_err(|(c, m)| E(c, m))?;
        p[k] = json!(v);
        got.push(v);
    }
    Ok((p, got))
}
/// An error sentence never carries a secret (rclone's own text could echo one). Short secrets are left: cutting them
/// out letter by letter would show them.
fn scrub(e: E, got: &[String]) -> E {
    let mut m = e.1;
    for g in got.iter().filter(|g| g.chars().count() >= 4) { m = m.replace(g.as_str(), "[secret]"); }
    E(e.0, m)
}

fn drive_test(a: &Value) -> R {
    no_passwords_in_params(a)?;
    let kind = s(a, "type");
    let (params, got) = with_secrets(a, kind, &format!("test a connection to {}", place_words(kind, &a["params"])))?;
    let r = block(conn::conn_test(kind.into(), params, s(a, "folder").into())).map_err(|e| scrub(failed(e), &got))?;
    // a test alone adds nothing: its throwaway sign-in is not kept
    if let Some(remote) = r["remote"].as_str() { conn::forget_remote(remote); }
    Ok(json!({"folders": r["folders"]}))
}
fn drive_add(a: &Value) -> R {
    no_passwords_in_params(a)?;
    let name = good_name(s(a, "name"))?;
    let kind = s(a, "type");
    let purpose = format!("add the mount \u{201c}{}\u{201d} on {}", crate::aichan::plain(&name), place_words(kind, &a["params"]));
    let (params, got) = with_secrets(a, kind, &purpose)?;
    let t = block(conn::conn_test(kind.into(), params, s(a, "folder").into())).map_err(|e| scrub(failed(e), &got))?;
    let remote = t["remote"].as_str().unwrap_or("").to_string();
    // never `force`: the same place twice is the user's call
    let id = block(conn::conn_create(name, remote, None)).map_err(|e| scrub(dup_or_fail(e), &got))?;
    Ok(json!({"id": id}))
}
fn dup_or_fail(e: String) -> E {
    match e.strip_prefix("DUPLICATE:") { Some(n) => refused(format!("This place is already a mount (\u{201c}{n}\u{201d}).")), None => failed(e) }
}
fn is_google_signin(r: &str) -> bool { r.strip_prefix("jm-drive").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) }
/// A sign-in this tool made: `jm-drive<N>`. Anything else (a server mount's remote, a mount of the user's) is not its business.
fn google_remote(a: &Value) -> Result<String, E> {
    let r = s(a, "remote");
    if !is_google_signin(r) { return Err(bad("That is not a Google sign-in from signin.google.start.")); }
    if !crate::rclone_cmd(&["listremotes"]).unwrap_or_default().lines().any(|l| l.trim() == format!("{r}:")) {
        return Err(bad("That sign-in does not exist (any more). Start the sign-in again."));
    }
    Ok(r.to_string())
}
fn google_drives(a: &Value) -> R { let r = google_remote(a)?; fail(block(crate::wizard_drives(r))) }
fn google_folders(a: &Value) -> R { let r = google_remote(a)?; fail(block(crate::wizard_folders(r, s(a, "drive").into(), s(a, "folder").into()))) }
fn drive_add_google(a: &Value) -> R {
    let name = good_name(s(a, "name"))?;
    let remote = google_remote(a)?;
    // one sign-in, one drive: wizard_create writes the shared drive and folder into the sign-in itself
    if crate::load_all().iter().any(|m| m["remote"] == remote.as_str()) { return Err(refused("This sign-in is already used by a mount. Start a new sign-in for another mount.")); }
    // never `force`: the same place twice is the user's call
    let id = crate::wizard_create(name, remote, s(a, "drive").into(), s(a, "folder").into(), None).map_err(dup_or_fail)?;
    Ok(json!({"id": id}))
}
fn drive_connect(a: &Value) -> R { drive_exists(s(a, "id"))?; fail(crate::toggle_mount(s(a, "id").into(), true))?; Ok(json!({})) }
fn drive_disconnect(a: &Value) -> R { drive_exists(s(a, "id"))?; fail(crate::disconnect_wait(s(a, "id").into()))?; Ok(json!({})) }
fn drive_reload(a: &Value) -> R { drive_exists(s(a, "id"))?; fail(crate::refresh_mount(s(a, "id").into()))?; Ok(json!({})) }
fn drive_rename(a: &Value) -> R {
    let name = good_name(s(a, "name"))?;
    let m = drive_exists(s(a, "id"))?;
    fail(crate::save_mount(s(a, "id").into(), name, m["settings"].clone()))?;
    Ok(json!({}))
}

/// The keys a mount's settings may be changed through, with the range of each. `extraFlags` (raw rclone flags) is not one.
const DRIVE_KEYS: &[(&str, Option<(f64, f64)>)] = &[("cacheMaxGB", Some((1.0, 100000.0))), ("cacheMaxHours", Some((0.0, 100000.0))), ("minFreeGB", Some((0.0, 100000.0))),
    ("readOnly", None), ("connectAtLogin", None), ("requireVpn", None)];
/// The keys of the app settings. `aiAccess` takes only "off" (check_keys).
const APP_KEYS: &[(&str, Option<(f64, f64)>)] = &[("notifications", None), ("vpnOnlyAll", None), ("blockJunk", None), ("keepMountsOnQuit", None), ("bwLimitMB", Some((0.0, 100000.0))), ("aiAccess", None), ("aiApprovedPeople", None), ("aiViewLinks", None), ("aiLinksPerDay", Some((0.0, 1000.0)))];

/// Only allowed keys, each of the right kind and range; anything else is refused by name.
fn check_keys(patch: &Value, allowed: &[(&str, Option<(f64, f64)>)]) -> Result<(), E> {
    let o = patch.as_object().ok_or_else(|| bad("\u{201c}settings\u{201d} must be an object."))?;
    for (k, v) in o {
        let Some((_, range)) = allowed.iter().find(|(n, _)| n == k) else { return Err(refused(format!("\u{201c}{k}\u{201d} cannot be changed through AI access."))) };
        // the AI may only lower its own access, never raise it or pick a level
        // who the AI may share with is the user's call alone
        if *k == "aiApprovedPeople" || *k == "aiViewLinks" || *k == "aiLinksPerDay" { return Err(refused(format!("\u{201c}{k}\u{201d} can only be changed by the user, in J-MOUNT."))); }
        if *k == "aiAccess" { if v != "off" { return Err(refused("AI access can only be turned off (\"off\") through this door. Only the user turns it on, in J-MOUNT.")); } continue; }
        match range {
            None => if !v.is_boolean() { return Err(bad(format!("\u{201c}{k}\u{201d} must be true or false."))); },
            Some((lo, hi)) => match v.as_f64() { Some(x) if x >= *lo && x <= *hi => {}, _ => return Err(bad(format!("\u{201c}{k}\u{201d} must be a number from {lo} to {hi}."))) },
        }
    }
    Ok(())
}
fn drive_settings_set(a: &Value) -> R {
    let m = drive_exists(s(a, "id"))?;
    check_keys(&a["settings"], DRIVE_KEYS)?;
    let mut set = m["settings"].clone();
    for (k, v) in a["settings"].as_object().into_iter().flatten() { set[k] = v.clone(); }
    fail(crate::save_mount(s(a, "id").into(), m["name"].as_str().unwrap_or("").into(), set))?;
    Ok(json!({}))
}
fn drive_order(a: &Value) -> R {
    let ids: Vec<String> = a["ids"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
    fail(crate::order_mounts(ids))?;
    Ok(json!({}))
}
fn drive_change(a: &Value) -> R {
    no_passwords_in_params(a)?;
    let m = drive_exists(s(a, "id"))?;
    let purpose = format!("change the connection of the mount \u{201c}{}\u{201d} to {}", crate::aichan::plain(m["name"].as_str().unwrap_or("")), place_words(conn::provider(&m), &a["params"]));
    let (params, got) = with_secrets(a, conn::provider(&m), &purpose)?;
    // a different place clears the cache: only after the user's yes (the prompt says so)
    match conn::conn_update(s(a, "id").into(), params, s(a, "folder").into(), user_said_yes().then_some(true)) {
        Ok(v) => Ok(v),
        Err(e) if e == "MOVE" => Err(refused("This is a different place than the mount points at now. Change it in J-MOUNT's Mount settings.")),
        Err(e) => Err(scrub(dup_or_fail(e), &got)),
    }
}
fn drive_clear_cache(a: &Value) -> R { drive_exists(s(a, "id"))?; Ok(json!({"bytesFreed": fail(crate::clear_cache(s(a, "id").into(), false))?})) }
fn drive_remove_check(a: &Value) -> R { fail(crate::remove_check_inner(s(a, "id"))) }
/// The window asks the user to type DELETE; here the user's prompt (step 4) is that typing.
fn drive_remove(a: &Value) -> R { drive_exists(s(a, "id"))?; fail(crate::remove_mount(s(a, "id").into(), "DELETE".into()))?; Ok(json!({})) }

// ---------- handlers: sign-ins and keys ----------
fn key_google_status(_: &Value) -> R { Ok(json!({"set": crate::client_creds().is_ok()})) }
fn key_google_set(a: &Value) -> R {
    // a wrong client ID is said before anyone is asked for the secret
    let id = crate::google_client_id(s(a, "client_id")).map_err(bad)?;
    let purpose = format!("set J-MOUNT's Google sign-in key (client ID \u{201c}{}\u{201d})", crate::aichan::plain(&id));
    let secret = secrets::resolve(&a["client_secret"], &secrets::Ask { field: "client secret".into(), purpose }).map_err(|(c, m)| E(c, m))?;
    crate::save_google_key(id, secret.clone()).map_err(|e| scrub(failed(e), &[secret]))?;
    Ok(json!({}))
}
/// Runs inside the channel's job: the job says it waits for the user while the browser is open.
fn signin_google_start(_: &Value) -> R {
    if crate::client_creds().is_err() { return Err(refused("There is no Google sign-in key yet. Set one with key.google.set first.")); }
    crate::aichan::set_current_state("waiting_user", "Sign in to Google in the browser window that just opened");
    let r = crate::google_signin_run(Some(std::time::Duration::from_secs(300)));
    crate::aichan::set_current_state("running", "Finishing the Google sign-in");
    match r {
        Ok(remote) => Ok(json!({"remote": remote, "account": google_account(&remote)})),
        Err(e) if e == crate::SIGNIN_CANCELLED => Err(E("denied", e)),
        Err(e) => Err(failed(e)),
    }
}
/// The e-mail address of the account that signed in, if Google says it (never a token).
fn google_account(remote: &str) -> Value {
    crate::access_token(remote).ok()
        .and_then(|t| crate::gapi("GET", "https://www.googleapis.com/drive/v3/about?fields=user(emailAddress)", &t, None).ok())
        .and_then(|a| a["user"]["emailAddress"].as_str().map(|s| json!(s))).unwrap_or(Value::Null)
}
fn signin_cancel(a: &Value) -> R {
    let waiting = crate::signin_abort();
    let remote = s(a, "remote");
    if !remote.is_empty() { let r = google_remote(a).or_else(|e| if waiting { Ok(String::new()) } else { Err(e) })?; if !r.is_empty() { crate::wizard_cancel(r); } }
    Ok(json!({"cancelled": waiting}))
}

// ---------- handlers: settings ----------
fn settings_get(_: &Value) -> R {
    let all = crate::app_settings();
    let mut out = Map::new();
    for (k, _) in APP_KEYS { out.insert((*k).into(), all[k].clone()); }
    out.insert("aiAccess".into(), json!(crate::aichan::level_of(&all["aiAccess"]).name()));
    Ok(Value::Object(out))
}
fn settings_set(a: &Value) -> R {
    check_keys(&a["settings"], APP_KEYS)?;
    fail(crate::write_json(&crate::app_file(), &crate::merge_app(crate::app_settings(), &a["settings"])))?;
    if a["settings"].get("aiAccess").is_some() { crate::aichan::apply(); }
    settings_get(a)
}

// ---------- handlers: templates and uploads ----------
fn template_list(_: &Value) -> R { Ok(uploads::tpl_list()) }
fn template_save(a: &Value) -> R { Ok(json!({"id": fail(uploads::tpl_save(a["template"].clone()))?})) }
/// A copy goes to the trash first; no copy, nothing deleted.
fn template_delete(a: &Value) -> R {
    let t = uploads::load_templates().into_iter().find(|t| t["id"] == s(a, "id")).ok_or_else(|| bad("There is no template with this id."))?;
    to_trash(&format!("template-{}", s(a, "id")), &json!({"what": "template", "template": t}))?;
    fail(uploads::tpl_delete(s(a, "id").into()))?;
    Ok(json!({}))
}
fn template_try(a: &Value) -> R { Ok(block(uploads::tpl_try(a["template"].clone(), s(a, "path").into()))) }
fn upload_plan(a: &Value) -> R { fail(block(uploads::upload_dry_run(s(a, "path").into(), s(a, "template").into(), items_of(a)))) }
/// Runs inside the AI job: its text says how far the upload is. The answer is what the window would show at the end.
fn upload_start(a: &Value) -> R {
    let d = fail(uploads::upload_blocking(s(a, "path"), s(a, "template"), &items_of(a), &|p| {
        let (n, t) = (p["files"].as_u64().unwrap_or(0), p["totalFiles"].as_u64().unwrap_or(0));
        let what = if t > 0 { format!("Uploading {n} of {t} file{}", if t == 1 { "" } else { "s" }) } else { "Uploading".to_string() };
        crate::aichan::set_current_state("running", &what);
    }))?;
    if d["ok"] == true || d["cancelled"] == true { Ok(json!({"files": d["files"], "bytes": d["bytes"], "cancelled": d["cancelled"], "dest": d["dest"]})) }
    else { Err(failed(format!("{} ({} file(s) did go up.)", d["error"].as_str().unwrap_or("The upload stopped with an error"), d["files"]))) }
}
fn upload_cancel(_: &Value) -> R { uploads::upload_cancel(); Ok(json!({})) }

// ---------- handlers: share, links, shortcuts ----------
fn share_info(a: &Value) -> R { fail(block(crate::share_info(s(a, "path").into()))) }
const SHARE_ACTIONS: &[&str] = &["public", "add", "role", "remove", "limit", "unlimit"];
fn share_change(a: &Value) -> R {
    if !SHARE_ACTIONS.contains(&s(a, "action")) { return Err(bad("action must be public, add, role, remove, limit or unlimit.")); }
    fail(block(crate::share_change(s(a, "path").into(), s(a, "action").into(), s(a, "email").into(), s(a, "role").into(), s(a, "perm_id").into(),
        a["notify"].as_bool().unwrap_or(false), opt_s(a, "message"), opt_s(a, "target"))))?;
    // a share that ran without asking is a security event: tell the user, and count view-only links
    let ran_alone = !user_said_yes();
    let name = std::path::Path::new(s(a, "path")).file_name().map(|n| crate::aichan::plain(&n.to_string_lossy())).unwrap_or_default();
    match s(a, "action") {
        "add" if ran_alone => crate::notify_always("J-MOUNT", &format!("Claude Code shared \u{201c}{name}\u{201d} with {} ({})", crate::aichan::plain(s(a, "email")), role_words(s(a, "role")))),
        "public" if ran_alone => { count_view_link(); crate::notify_always("J-MOUNT", &format!("Claude Code made a view-only link for \u{201c}{name}\u{201d}")); }
        _ => {}
    }
    Ok(json!({}))
}
fn link_get(a: &Value) -> R { let (link, _) = fail(crate::link_for(s(a, "path")))?; Ok(json!({"link": link})) }
fn shortcut_create(a: &Value) -> R { Ok(json!({"name": fail(crate::make_shortcut(s(a, "path")))?})) }

// ---------- handlers: history ----------
/// Most bytes read from the end of a log, and the longest line handed back.
const LOG_TAIL_BYTES: u64 = 2 * 1024 * 1024;
const LOG_LINE_MAX: usize = 2000;
fn logs_read(a: &Value) -> R {
    let kind = match s(a, "kind") { "" => "drive", k => k };
    let path = match kind {
        "drive" | "connection" => {
            let id = s(a, "id");
            if id.is_empty() { return Err(bad("Give the mount's id (from mount.list).")); }
            drive_exists(id)?;
            crate::data_dir().join("logs").join(if kind == "drive" { format!("{id}.log") } else { format!("supervise-{id}.log") })
        }
        "ai" => crate::data_dir().join("config/ai-log.jsonl"),
        _ => return Err(bad("\u{201c}kind\u{201d} must be drive, connection or ai.")),
    };
    let n = a["lines"].as_f64().map(|x| x.clamp(1.0, 500.0) as usize).unwrap_or(100);
    Ok(json!({"lines": log_tail(&path, n, s(a, "contains"))}))
}
/// The last `n` lines of the file that contain `needle` (any case), secrets scrubbed. Reads at most the last 2 MB; a
/// missing or unreadable file gives an empty list.
fn log_tail(path: &Path, n: usize, needle: &str) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else { return vec![] };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(LOG_TAIL_BYTES);
    let mut buf = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err() || file.take(LOG_TAIL_BYTES).read_to_end(&mut buf).is_err() { return vec![]; }
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.lines();
    if start > 0 { lines.next(); } // the first line is probably cut in half
    let needle = needle.to_lowercase();
    let mut out: Vec<String> = lines.filter(|l| !l.trim().is_empty()).map(scrub_line)
        .filter(|l| needle.is_empty() || l.to_lowercase().contains(&needle)).collect();
    let drop = out.len().saturating_sub(n);
    out.drain(..drop);
    out
}
/// One log line with every password, token and secret value replaced by [secret] (key=value, key: value, JSON keys,
/// Authorization headers, bare Bearer tokens), then cut to a sane length.
fn scrub_line(line: &str) -> String {
    use regex::Regex;
    use std::sync::OnceLock;
    static RES: OnceLock<[Regex; 3]> = OnceLock::new();
    let [kv, auth, bearer] = RES.get_or_init(|| [
        Regex::new(r#"(?i)("?[\w-]*(?:pass|password|passwd|passphrase|token|secret)"?\s*[=:]\s*)("[^"]*"|'[^']*'|[^\s,&}"']+)"#).unwrap(),
        Regex::new(r#"(?i)(authorization"?\s*[=:]\s*)("[^"]*"|(?:bearer|basic)\s+\S+|\S+)"#).unwrap(),
        Regex::new(r"(?i)(bearer\s+)[A-Za-z0-9._~+/=-]{8,}").unwrap(),
    ]);
    let a = kv.replace_all(line, "${1}[secret]");
    let b = auth.replace_all(&a, "${1}[secret]");
    let c = bearer.replace_all(&b, "${1}[secret]");
    if c.chars().count() > LOG_LINE_MAX { let mut cut: String = c.chars().take(LOG_LINE_MAX).collect(); cut.push('…'); cut } else { c.into_owned() }
}
fn history_list(a: &Value) -> R {
    let n = a["limit"].as_f64().map(|x| x.clamp(1.0, 500.0) as usize).unwrap_or(50);
    Ok(crate::get_history(n))
}
/// The history file and the deletions not yet taken into it go to the trash first; no copy, nothing cleared.
fn history_clear(_: &Value) -> R {
    let lines = |p: &Path| -> Vec<Value> { std::fs::read_to_string(p).unwrap_or_default().lines().filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap_or_else(|_| json!(l))).collect() };
    let history = lines(&crate::history_file());
    let mut deletions = Map::new();
    for m in crate::load_all() {
        let id = m["id"].as_str().unwrap_or("").to_string();
        let got: Vec<Value> = crate::deletion_files(&id).iter().flat_map(|f| lines(f)).collect();
        if !got.is_empty() { deletions.insert(id, json!(got)); }
    }
    if !history.is_empty() || !deletions.is_empty() { to_trash("history", &json!({"what": "history", "history": history, "deletions": deletions}))?; }
    fail(crate::clear_history())?;
    Ok(json!({}))
}

// ---------- the 30-day trash (config/trash) ----------
/// What `template.delete` and `history.clear` delete is kept here first, as `<unix time>-<what>.json`, mode 600.
/// Files older than 30 days go at the next app start (`trash_tidy`). Restoring is the user's, by hand, for now.
const TRASH_KEEP_SECS: u64 = 30 * 24 * 3600;
fn trash_dir() -> std::path::PathBuf { crate::data_dir().join("config/trash") }
fn unix_now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }
fn to_trash(what: &str, content: &Value) -> Result<(), E> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let no = |e: std::io::Error| failed(format!("J-MOUNT could not keep a copy first ({e}), so nothing was deleted."));
    let dir = trash_dir();
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(no)?;
    let now = unix_now();
    for n in 1..100 {
        let name = if n == 1 { format!("{now}-{what}.json") } else { format!("{now}-{what}-{n}.json") };
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(dir.join(&name)) {
            Ok(mut f) => return f.write_all(format!("{content:#}\n").as_bytes()).and_then(|_| f.sync_all()).map_err(|e| { let _ = std::fs::remove_file(dir.join(&name)); no(e) }),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(no(e)),
        }
    }
    Err(failed("J-MOUNT could not keep a copy first, so nothing was deleted."))
}
/// At app start: drop trash files older than 30 days. Only files named the way `to_trash` names them.
pub fn trash_tidy() { trash_tidy_at(unix_now()) }
fn trash_tidy_at(now: u64) {
    for e in std::fs::read_dir(trash_dir()).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some((t, rest)) = name.split_once('-') else { continue };
        let ours = rest.ends_with(".json") && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
        if let (true, Ok(t), true) = (ours, t.parse::<u64>(), e.file_type().is_ok_and(|f| f.is_file())) {
            if now.saturating_sub(t) > TRASH_KEEP_SECS { let _ = std::fs::remove_file(e.path()); }
        }
    }
}

// ---------- tests ----------
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;
    /// HOME is process-wide: the tests that need a throwaway one take turns (aichan's tests too).
    pub(crate) static HOME_LOCK: Mutex<()> = Mutex::new(());

    fn code(v: &Value) -> &str { v["code"].as_str().unwrap_or("") }

    #[test] fn unknown_action_and_bad_input() {
        let v = run("drive.nuke", &json!({}));
        assert_eq!((v["ok"].as_bool(), code(&v)), (Some(false), "unknown_action"));
        let bad_in = |action: &str, args: Value| { let v = run(action, &args); assert_eq!((v["ok"].as_bool(), code(&v)), (Some(false), "bad_input"), "{action} {args}: {v}"); };
        bad_in("drive.get", json!({}));                                  // missing id
        bad_in("drive.get", json!({"id": 5}));                           // wrong kind
        bad_in("drive.get", json!({"id": "m1", "extra": 1}));            // unknown key
        bad_in("drive.get", json!({"id": "../x"}));                      // not an id
        bad_in("drive.get", json!([]));                                  // not an object
        bad_in("share.info", json!({"path": "relative/x"}));
        bad_in("share.info", json!({"path": "/a/../b"}));
        bad_in("drive.order", json!({"ids": "m1"}));
        bad_in("drive.rename", json!({"id": "m1", "name": "a\u{7}b"}));  // control character
        bad_in("history.list", json!({"limit": "ten"}));
    }
    #[test] fn refused_keys_by_name() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(code(&run("settings.set", &json!({"settings": {"setupDone": true}}))), "refused");
        assert_eq!(code(&run("settings.set", &json!({"settings": {"launchAtLogin": true}}))), "refused");
        assert_eq!(code(&run("settings.set", &json!({"settings": {"blockJunk": "yes"}}))), "bad_input");
        assert_eq!(code(&run("settings.set", &json!({"settings": {"bwLimitMB": -1}}))), "bad_input");
    }
    /// Passwords only through `secrets`, in one of the three forms, and only the type's own secret fields. Nothing here
    /// reaches rclone or asks anyone: every case is refused before that.
    #[test] fn secrets_only_through_their_door() {
        let base = |extra: Value| { let mut a = json!({"type": "sftp", "params": {"host": "h", "user": "u"}}); for (k, v) in extra.as_object().unwrap() { a[k] = v.clone(); } a };
        for p in ["pass", "key_file_pass", "my_password", "api_token", "client_secret"] {
            let mut a = base(json!({})); a["params"][p] = json!("x");
            assert_eq!(code(&run("drive.test", &a)), "bad_input", "{p} in params");
        }
        for bad_spec in [json!("plain text"), json!({"from": "env"}), json!({"from": "value"}), json!({"from": "file", "path": "rel"}), json!({"from": "user", "path": "/x"})] {
            let v = run("drive.test", &base(json!({"secrets": {"pass": bad_spec.clone()}})));
            assert_eq!(code(&v), "bad_input", "{bad_spec}: {v}");
            assert_eq!(check("drive.add", &json!({"name": "n", "type": "sftp", "params": {}, "secrets": {"pass": bad_spec}})).unwrap_err()["code"], "bad_input", "refused before a job starts");
        }
        // a field that is not a secret of the type
        let v = run("drive.test", &json!({"type": "ftp", "params": {"host": "h", "user": "u"}, "secrets": {"key_file_pass": {"from": "value", "value": "zz-secret-1"}}}));
        assert_eq!(code(&v), "bad_input", "{v}");
        assert!(!v.to_string().contains("zz-secret-1"));
        assert_eq!(code(&run("drive.test", &base(json!({"secrets": {"host": {"from": "user"}}})))), "bad_input");
        assert_eq!(code(&run("key.google.set", &json!({"client_id": "x", "client_secret": "plain"}))), "bad_input");
        // a wrong client ID is said before the user would be asked
        assert_eq!(code(&run("key.google.set", &json!({"client_id": "x", "client_secret": {"from": "user"}}))), "bad_input");
    }
    #[test] fn error_sentences_never_carry_a_secret() {
        let E(c, m) = scrub(failed("Could not connect: login pw-77x as bob refused (pw-77x)"), &["pw-77x".into(), "ab".into()]);
        assert_eq!((c, m.as_str()), ("failed", "Could not connect: login [secret] as bob refused ([secret])"));
        let E(_, m) = scrub(failed("a b"), &["ab".into()]);
        assert_eq!(m, "a b", "short ones are not cut out letter by letter");
        assert_eq!(place_words("webdav", &json!({"url": "https://x/dav", "user": "u"})), "the WebDAV server \u{201c}https://x/dav\u{201d} as \u{201c}u\u{201d}");
        assert_eq!(place_words("sftp", &json!({"host": "h\n\nfake", "user": ""})), "the SFTP server \u{201c}h fake\u{201d}");
    }
    /// The Google key from a file, in a throwaway HOME: saved mode 600, the answer and the error carry no secret.
    #[test] fn google_key_from_a_file() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("JM_KEYCHAIN_SERVICE", format!("jm-test-{}", std::process::id()));
        let home = std::env::temp_dir().canonicalize().unwrap().join(format!("jm-gkey-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var("HOME", &home);
        crate::ensure_dirs();
        let f = home.join("cs"); std::fs::write(&f, "TESTCS-zz9\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        let v = run("key.google.set", &json!({"client_id": " 123-abc.apps.googleusercontent.com ", "client_secret": {"from": "file", "path": f.to_string_lossy(), "delete": true}}));
        assert_eq!(v, json!({"ok": true, "result": {}}));
        assert!(!f.exists(), "deleted after reading");
        let o = crate::read_json(&crate::data_dir().join("config/oauth.json")).unwrap();
        assert_eq!((o["clientId"].as_str(), o["clientSecret"].as_str()), (Some("123-abc.apps.googleusercontent.com"), Some("TESTCS-zz9")));
        assert_eq!(std::fs::metadata(crate::data_dir().join("config/oauth.json")).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(run("key.google.status", &json!({}))["result"]["set"], true);
        // replacing a key asks the user (at every level); without the yes nothing changes
        let again = json!({"client_id": "123-abc.apps.googleusercontent.com", "client_secret": {"from": "value", "value": "TESTCS-new"}});
        assert_eq!(code(&run("key.google.set", &again)), "refused");
        assert_eq!(crate::read_json(&crate::data_dir().join("config/oauth.json")).unwrap()["clientSecret"], "TESTCS-zz9");
        assert_eq!(run_with("key.google.set", &again, true)["ok"], true);
        assert_eq!(crate::read_json(&crate::data_dir().join("config/oauth.json")).unwrap()["clientSecret"], "TESTCS-new", "after the user's yes");
        let _ = std::fs::remove_dir_all(&home);
    }
    #[test] fn the_list_describes_every_action() {
        let v = run("actions.list", &json!({}));
        let l = v["result"].as_array().unwrap();
        assert_eq!(l.len(), TABLE.len());
        let tier = |n: &str| l.iter().find(|a| a["name"] == n).unwrap()["tier"].as_str().unwrap().to_string();
        // "confirm" = may ask, depending on the level and the arguments
        for n in ["drive.remove", "drive.clear_cache", "share.change", "history.clear", "template.delete", "drive.add", "drive.add_google", "drive.change", "upload.start", "key.google.set", "link.get"] { assert_eq!(tier(n), "confirm", "{n}"); }
        for n in ["drive.test", "drive.connect", "drive.disconnect", "drive.rename", "settings.set", "template.save", "shortcut.create"] { assert_eq!(tier(n), "run", "{n}"); }
        // every action the decision may ask for is marked so in the list
        for n in ASK_LEVEL { assert_eq!(tier(n), "confirm", "{n}"); }
        assert!(l.iter().all(|a| a["tool"].as_str().unwrap().starts_with("jmount_") && !a["tool"].as_str().unwrap().contains('.')));
        let mut names: Vec<&str> = l.iter().map(|a| a["name"].as_str().unwrap()).collect(); names.sort(); names.dedup();
        assert_eq!(names.len(), TABLE.len(), "names are unique");
        assert_eq!(l.iter().find(|a| a["name"] == "drive.get").unwrap()["input"]["required"], json!(["id"]));
    }
    /// A full round trip in a throwaway HOME: list, rename, settings, order, read-only history, and that the confirm
    /// tier changes nothing. No Keychain call, no rclone, no mount of the user.
    #[test] fn list_rename_order_round_trip() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("JM_KEYCHAIN_SERVICE", format!("jm-test-{}", std::process::id()));
        let home = std::env::temp_dir().canonicalize().unwrap().join(format!("jm-actions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var("HOME", &home);
        crate::ensure_dirs();
        crate::write_json(&crate::mounts_file(), &json!([
            {"id": "m1", "name": "One", "dir": "/x/One", "remote": "r1", "rootFolderId": "SECRETISH", "settings": {"cacheMaxGB": 5}},
            {"id": "m2", "name": "Two", "dir": "/x/Two", "remote": "r2", "provider": "sftp"},
            {"id": "m3", "name": "Three", "dir": "/x/Three", "remote": "r3"}])).unwrap();
        let ok = |v: Value| { assert_eq!(v["ok"], true, "{v}"); v["result"].clone() };

        let l = ok(run("drive.list", &json!({})));
        assert_eq!(l.as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap()).collect::<Vec<_>>(), ["m1", "m2", "m3"]);
        assert_eq!(l[1]["type"], "sftp");
        assert!(l[0].get("rootFolderId").is_none() && l[0].get("remote").is_none(), "no internals in the view");
        assert_eq!(ok(run("drive.get", &json!({"id": "m1"})))["settings"]["cacheMaxGB"], 5);
        assert_eq!(code(&run("drive.get", &json!({"id": "nope"}))), "bad_input");

        ok(run("drive.rename", &json!({"id": "m2", "name": "  Renamed  "})));
        assert_eq!(ok(run("drive.get", &json!({"id": "m2"})))["name"], "Renamed");

        ok(run("drive.settings.set", &json!({"id": "m1", "settings": {"cacheMaxGB": 9, "readOnly": true}})));
        let g = ok(run("drive.get", &json!({"id": "m1"})));
        assert_eq!((g["settings"]["cacheMaxGB"].as_u64(), g["settings"]["readOnly"].as_bool(), g["settings"]["cacheMaxHours"].as_u64()), (Some(9), Some(true), Some(2)));
        let stored = crate::read_json(&crate::mounts_file()).unwrap();
        assert_eq!((stored[0]["rootFolderId"].as_str(), stored[0]["remote"].as_str()), (Some("SECRETISH"), Some("r1")), "other fields untouched");
        for k in ["rootFolderId", "provider", "caps", "dir", "id", "remote", "extraFlags", "targetKey", "rc_port"] {
            let v = run("drive.settings.set", &json!({"id": "m1", "settings": {k: "OTHER", "readOnly": false}}));
            assert_eq!(code(&v), "refused", "{k}: {v}");
        }
        assert_eq!(crate::read_json(&crate::mounts_file()).unwrap()[0]["rootFolderId"], "SECRETISH");
        assert_eq!(ok(run("drive.get", &json!({"id": "m1"})))["settings"]["readOnly"], true, "a refused call changes nothing, not even its allowed keys");

        ok(run("drive.order", &json!({"ids": ["m3", "nope", "m1"]})));
        let l = ok(run("drive.list", &json!({})));
        assert_eq!(l.as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap()).collect::<Vec<_>>(), ["m3", "m1", "m2"]);

        // app settings: an allowed key changes, the rest of the file stays, aiAccess waits for the user
        crate::write_json(&crate::app_file(), &json!({"setupDone": true, "notifications": true})).unwrap();
        assert_eq!(ok(run("settings.set", &json!({"settings": {"blockJunk": false, "bwLimitMB": 3}})))["blockJunk"], false);
        let app = crate::read_json(&crate::app_file()).unwrap();
        assert_eq!((app["setupDone"].as_bool(), app["bwLimitMB"].as_u64()), (Some(true), Some(3)));
        let v = run("settings.set", &json!({"settings": {"aiAccess": true}}));
        assert_eq!(code(&v), "refused");
        assert_ne!(crate::read_json(&crate::app_file()).unwrap()["aiAccess"], true);
        assert_eq!(ok(run("settings.get", &json!({}))).get("setupDone"), None);

        // confirm tier: refused, nothing happens
        std::fs::write(crate::history_file(), "{\"ts\":1}\n").unwrap();
        for (n, a) in [("history.clear", json!({})), ("drive.remove", json!({"id": "m1"})), ("drive.clear_cache", json!({"id": "m1"})),
                       ("template.delete", json!({"id": "t1"})), ("share.change", json!({"path": "/x/One/f", "action": "public"}))] {
            let v = run(n, &a); assert_eq!(code(&v), "refused", "{n}: {v}");
        }
        assert_eq!(std::fs::read_to_string(crate::history_file()).unwrap(), "{\"ts\":1}\n");
        assert_eq!(ok(run("drive.list", &json!({}))).as_array().unwrap().len(), 3);
        assert_eq!(ok(run("history.list", &json!({"limit": 5}))).as_array().unwrap().len(), 1);
        // a link on a mount that is not Google needs the user as well
        let v = run("link.get", &json!({"path": "/x/Two/f"}));
        assert_eq!(code(&v), "refused", "{v}");
        assert!(v["error"].as_str().unwrap().contains("confirmation"));
        // stubs for later steps
        assert_eq!(code(&run("job.wait", &json!({"job": "j0", "seconds": 0}))), "bad_input", "no such job");
        let v = run("upload.start", &json!({"path": "/x", "template": "t1"}));
        assert_eq!(code(&v), "refused", "{v}");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// No key set: the sign-in is refused with the way out. Sign-in names that are not this tool's own are refused.
    #[test] fn google_sign_in_refusals() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("JM_KEYCHAIN_SERVICE", format!("jm-test-{}", std::process::id()));
        let home = std::env::temp_dir().canonicalize().unwrap().join(format!("jm-gsign-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var("HOME", &home);
        crate::ensure_dirs();
        let v = run("signin.google.start", &json!({}));
        assert_eq!(code(&v), "refused", "{v}");
        assert!(v["error"].as_str().unwrap().contains("key.google.set"));
        for bad_remote in ["jm-drive", "jm-driveX", "jm-drive1-base", "gdrive-test", "jm-sftp1", "../x"] {
            for n in ["google.drives", "google.folders", "drive.add_google"] {
                let v = run(n, &json!({"remote": bad_remote, "name": "x"}));
                assert_eq!(code(&v), "bad_input", "{n} {bad_remote}: {v}");
            }
        }
        assert_eq!(code(&run("google.drives", &json!({}))), "bad_input", "remote is required");
        // cancelling with nothing waiting is harmless
        assert_eq!(run("signin.google.start", &json!({"x": 1}))["ok"], false);
        assert_eq!(run("signin.cancel", &json!({}))["result"]["cancelled"], false);
        for (n, tier) in [("google.drives", "read"), ("google.folders", "read"), ("drive.add_google", "confirm"), ("signin.google.start", "run"), ("signin.cancel", "run")] {
            let l = list_json(); let e = l.as_array().unwrap().iter().find(|a| a["name"] == n).unwrap();
            assert_eq!(e["tier"], tier, "{n}");
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    fn sandbox_home(tag: &str) -> std::path::PathBuf {
        std::env::set_var("JM_KEYCHAIN_SERVICE", format!("jm-test-{}", std::process::id()));
        let home = std::env::temp_dir().canonicalize().unwrap().join(format!("jm-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var("HOME", &home);
        crate::ensure_dirs();
        home
    }
    fn decide(name: &str, args: Value, level: Level) -> Tier { effective_tier(lookup(name).unwrap(), &args, level) }

    /// Level × action (plan section 9). No rclone here: a mount.change whose connection cannot be read counts as a
    /// different place (asks), which is the safe side; place_differs is tested on its own below.
    #[test] fn place_words_name_the_whole_place() {
        let w = place_words("sftp", &json!({"host": "127.0.0.1", "port": "2300", "user": "u"}));
        assert!(w.contains("127.0.0.1:2300") && w.contains("u"), "{w}");
        let w = place_words("smb", &json!({"host": "nas.local", "share": "Photos"}));
        assert!(w.contains("nas.local/Photos"), "{w}");
        assert!(!place_words("ftp", &json!({"host": "h", "port": ""})).contains("h:"));
    }
    #[test] fn decision_table() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = sandbox_home("decide");
        crate::write_json(&crate::mounts_file(), &json!([
            {"id": "m1", "name": "G", "dir": "/x/G", "remote": "r1"},
            {"id": "m2", "name": "S", "dir": "/x/S", "remote": "r2", "provider": "sftp"}])).unwrap();
        use Level::*;
        use Tier::{Confirm as C, Read as Rd, Run as Ru};
        // (action, args, off, ask, trusted)
        let rows: Vec<(&str, Value, [Tier; 3])> = vec![
            ("status", json!({}), [Rd, Rd, Rd]),
            ("drive.list", json!({}), [Rd, Rd, Rd]),
            ("drive.connect", json!({"id": "m1"}), [Ru, Ru, Ru]),
            ("drive.test", json!({"type": "sftp", "params": {}}), [Ru, Ru, Ru]),
            ("drive.rename", json!({"id": "m1", "name": "x"}), [Ru, Ru, Ru]),
            ("template.save", json!({"template": {}}), [Ru, Ru, Ru]),
            ("settings.set", json!({"settings": {"keepMountsOnQuit": false, "blockJunk": false}}), [Ru, Ru, Ru]),
            ("settings.set", json!({"settings": {"aiAccess": "off"}}), [Ru, Ru, Ru]),
            ("drive.add", json!({"name": "n", "type": "sftp", "params": {}}), [C, C, Ru]),
            ("drive.add_google", json!({"name": "n", "remote": "jm-drive1"}), [C, C, Ru]),
            ("drive.remove", json!({"id": "m1"}), [C, C, Ru]),
            ("drive.clear_cache", json!({"id": "m1"}), [C, C, Ru]),
            ("upload.start", json!({"path": "/x", "template": "t1"}), [C, C, Ru]),
            ("template.delete", json!({"id": "t1"}), [C, C, Ru]),
            ("history.clear", json!({}), [C, C, Ru]),
            // sharing: giving access asks always, taking it away never
            ("share.change", json!({"path": "/x/G/f", "action": "public"}), [C, C, C]),
            ("share.change", json!({"path": "/x/G/f", "action": "add", "email": "a@b.c"}), [C, C, C]), // not on the list
            ("share.change", json!({"path": "/x/G/f", "action": "unlimit"}), [C, C, C]),
            ("share.change", json!({"path": "/x/G/f", "action": "role", "role": "writer"}), [C, C, C]),
            ("share.change", json!({"path": "/x/G/f", "action": "role", "role": "reader"}), [Ru, Ru, Ru]),
            ("share.change", json!({"path": "/x/G/f", "action": "remove", "perm_id": "p"}), [Ru, Ru, Ru]),
            ("share.change", json!({"path": "/x/G/f", "action": "limit"}), [Ru, Ru, Ru]),
            // links: Google's own link changes nothing; elsewhere it is a public link
            ("link.get", json!({"path": "/x/G/f"}), [Ru, Ru, Ru]),
            ("link.get", json!({"path": "/x/S/f"}), [C, C, C]),
            // drive.change: a password given always asks; an unknown drive is refused by the handler
            ("drive.change", json!({"id": "m2", "params": {}, "secrets": {"pass": {"from": "user"}}}), [C, C, C]),
            ("drive.change", json!({"id": "m2", "params": {"host": "h"}}), [C, C, C]),
            ("drive.change", json!({"id": "nope", "params": {}}), [Ru, Ru, Ru]),
            // no Google key yet: setting one runs
            ("key.google.set", json!({"client_id": "1-a.apps.googleusercontent.com", "client_secret": {"from": "user"}}), [Ru, Ru, Ru]),
        ];
        for (n, a, want) in &rows {
            assert!(check_input(lookup(n).unwrap(), a).is_ok(), "{n} {a}");
            for (l, w) in [Off, Ask, Trusted].into_iter().zip(want) { assert_eq!(decide(n, a.clone(), l), *w, "{n} {a} at {l:?}"); }
        }
        // a key that is already set: replacing asks at every level
        crate::save_google_key("1-a.apps.googleusercontent.com".into(), "TESTCS-x".into()).unwrap();
        for l in [Off, Ask, Trusted] { assert_eq!(decide("key.google.set", rows.last().unwrap().1.clone(), l), C, "{l:?}"); }
        // aiAccess through the door: only "off", never anything that raises it
        for v in [json!("ask"), json!("trusted"), json!(true), json!(false), json!("on"), json!(1)] {
            let r = run("settings.set", &json!({"settings": {"aiAccess": v.clone()}}));
            assert_eq!(code(&r), "refused", "{v}: {r}");
        }
        crate::write_json(&crate::app_file(), &json!({"aiAccess": "trusted"})).unwrap();
        let r = run("settings.set", &json!({"settings": {"aiAccess": "off"}}));
        assert_eq!((r["ok"].as_bool(), r["result"]["aiAccess"].as_str()), (Some(true), Some("off")), "{r}");
        assert_eq!(crate::read_json(&crate::app_file()).unwrap()["aiAccess"], "off");
        // sharing rules (user 2026-12-14): approved people and view-only links run at trusted only
        let ap = vec!["Anna@Example.com".to_string()];
        let sa = |a: Value, l: Level, links: bool, used: u32| share_asks(&a, l, &ap, links, used, 20);
        let sl = |a: Value, used: u32, limit: u32| share_asks(&a, Trusted, &ap, true, used, limit);
        let add = |e: &str, r: &str| json!({"path": "/x/G/f", "action": "add", "email": e, "role": r});
        let public = |r: &str| json!({"path": "/x/G/f", "action": "public", "role": r});
        for r in ["reader", "commenter", "writer"] {
            assert!(!sa(add("anna@example.com", r), Trusted, true, 0), "approved {r}");
            assert!(!sa(add(" ANNA@example.com ", r), Trusted, true, 0), "case/space {r}");
            assert!(sa(add("anna@example.com", r), Ask, true, 0) && sa(add("anna@example.com", r), Off, true, 0), "only trusted {r}");
            assert!(sa(add("bob@example.com", r), Trusted, true, 0), "not approved {r}");
        }
        for r in ["owner", "organizer", "fileOrganizer", ""] { assert!(sa(add("anna@example.com", r), Trusted, true, 0), "role {r}"); }
        assert!(sa(add("anna@example.com.evil.io", "reader"), Trusted, true, 0));
        assert!(sa(add("", "reader"), Trusted, true, 0));
        assert!(!sa(public("reader"), Trusted, true, 0));
        assert!(!sa(public("reader"), Trusted, true, 19));
        assert!(sa(public("reader"), Trusted, true, 20), "the 21st asks");
        assert!(sa(public("reader"), Trusted, false, 0), "switch off");
        // a custom limit; 0 asks every time; the limit never lets a non-reader link or an Ask level through
        assert!(!sl(public("reader"), 49, 50) && sl(public("reader"), 50, 50) && !sl(public("reader"), 0, 1000));
        assert!(sl(public("reader"), 0, 0), "0 = every link asks");
        assert!(sl(public("writer"), 0, 50) && share_asks(&public("reader"), Ask, &ap, true, 0, 50));
        assert_eq!((limit_of(&json!(null)), limit_of(&json!("5")), limit_of(&json!(0)), limit_of(&json!(35)), limit_of(&json!(5000)), limit_of(&json!(-3))), (20, 20, 0, 35, 1000, 0));
        assert!(sa(public("reader"), Ask, true, 0) && sa(public("reader"), Off, true, 0));
        for r in ["writer", "commenter", ""] { assert!(sa(public(r), Trusted, true, 0), "public {r}"); }
        assert!(sa(json!({"path": "/x/G/f", "action": "unlimit"}), Trusted, true, 0));
        assert!(!sa(json!({"path": "/x/G/f", "action": "remove", "perm_id": "p"}), Trusted, true, 0));
        assert!(!sa(json!({"path": "/x/G/f", "action": "limit"}), Off, true, 99));
        // the day counter: today's count, another day counts 0; the real file round-trips
        assert_eq!((used_on(&json!({"day": "2026-12-14", "n": 20}), "2026-12-14"), used_on(&json!({"day": "2026-12-13", "n": 20}), "2026-12-14"), used_on(&json!({}), "2026-12-14")), (20, 0, 0));
        assert_eq!(view_links_today(), 0);
        for _ in 0..3 { count_view_link(); }
        assert_eq!(view_links_today(), 3);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(links_file()).unwrap().permissions().mode() & 0o777, 0o600);
        // through effective_tier with the real settings: the list and the switch come from app.json
        crate::write_json(&crate::app_file(), &json!({"aiAccess": "trusted", "aiApprovedPeople": ["anna@example.com"], "aiViewLinks": true})).unwrap();
        assert_eq!(decide("share.change", add("ANNA@example.com", "writer"), Trusted), Ru);
        assert_eq!(decide("share.change", add("bob@example.com", "reader"), Trusted), C);
        assert_eq!(decide("share.change", public("reader"), Trusted), Ru);
        for _ in 0..17 { count_view_link(); }
        assert_eq!(decide("share.change", public("reader"), Trusted), C, "20 used");
        crate::write_json(&crate::app_file(), &json!({"aiAccess": "trusted", "aiViewLinks": true, "aiLinksPerDay": 25})).unwrap();
        assert_eq!(decide("share.change", public("reader"), Trusted), Ru, "20 used of 25");
        crate::write_json(&crate::app_file(), &json!({"aiAccess": "trusted", "aiViewLinks": true, "aiLinksPerDay": 0})).unwrap();
        assert_eq!(decide("share.change", public("reader"), Trusted), C, "limit 0");
        crate::write_json(&crate::app_file(), &json!({"aiAccess": "trusted", "aiViewLinks": false})).unwrap();
        assert_eq!(decide("share.change", public("reader"), Trusted), C, "switch off");
        // the door never changes the list or the switch
        for (k, v) in [("aiApprovedPeople", json!(["x@y.z"])), ("aiViewLinks", json!(true)), ("aiViewLinks", json!(false)), ("aiApprovedPeople", json!([])), ("aiLinksPerDay", json!(1000)), ("aiLinksPerDay", json!(0))] {
            let r = run("settings.set", &json!({"settings": {k: v}}));
            assert_eq!(code(&r), "refused", "{k}: {r}");
        }
        assert!(crate::read_json(&crate::app_file()).unwrap()["aiApprovedPeople"].is_null());
        // a bad share action is refused before anyone would be asked
        assert_eq!(check("share.change", &json!({"path": "/x/G/f", "action": "everyone"})).unwrap_err()["code"], "bad_input");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test] fn log_lines_are_scrubbed_and_tailed() {
        for (raw, bad) in [
            ("2026/12/14 NOTICE: sftp: pass=hunter2 ok", "hunter2"), ("password: \"hun ter2\" next", "hun ter2"), ("Password=hunter2&x=1", "hunter2"),
            ("{\"access_token\":\"tok-AT-1\",\"refresh_token\": \"1//xyz\",\"expiry\":\"t\"}", "tok-AT-1"), ("client_secret: CS-VALUE-1", "CS-VALUE-1"),
            ("GET /x?access_token=abc123&y=1", "abc123"), ("Authorization: Bearer abc.def-ghi", "abc.def"), ("authorization=Basic dXNlcjpwdw==", "dXNlcjpwdw"),
            ("\"Authorization\": \"Bearer q w\"", "Bearer q"), ("sent header Bearer abcdefgh1234 done", "abcdefgh1234"), ("key_file_pass: s3cret!", "s3cret"),
        ] {
            let c = scrub_line(raw);
            assert!(!c.contains(bad) && c.contains("[secret]"), "{raw} -> {c}");
        }
        assert_eq!(scrub_line("INFO  : a.jpg: Copied (new) pass=x"), "INFO  : a.jpg: Copied (new) pass=[secret]");
        assert_eq!(scrub_line("--pass XXXX transfers: 3 passed: 2"), "--pass XXXX transfers: 3 passed: 2");
        assert_eq!(scrub_line(&"é".repeat(2500)).chars().count(), LOG_LINE_MAX + 1);
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("jm-logtail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.log");
        std::fs::write(&p, "one\nTwo ERROR x\n\nthree token=abc\nfour error y\nfive\n").unwrap();
        assert_eq!(log_tail(&p, 100, ""), ["one", "Two ERROR x", "three token=[secret]", "four error y", "five"]);
        assert_eq!(log_tail(&p, 2, ""), ["four error y", "five"], "the last two");
        assert_eq!(log_tail(&p, 100, "ErRoR"), ["Two ERROR x", "four error y"], "filter, any case");
        assert_eq!(log_tail(&p, 1, "error"), ["four error y"], "filter then last");
        assert!(log_tail(&p, 100, "abc").is_empty(), "filter sees the scrubbed line, not the secret");
        assert!(log_tail(&dir.join("none.log"), 5, "").is_empty(), "missing file");
        // a file bigger than the read window: only its end, the cut first line dropped
        let big: String = (0..300_000).map(|i| format!("line {i:06}\n")).collect();
        std::fs::write(&p, &big).unwrap();
        let t = log_tail(&p, 500, "");
        assert_eq!((t.len(), t[0].as_str(), t[499].as_str()), (500, "line 299500", "line 299999"));
        assert!(!log_tail(&p, 500, "line 000000").iter().any(|l| l == "line 000000"), "the start is beyond the window");
        assert_eq!(logs_read(&json!({"kind": "other"})).err().unwrap().0, "bad_input");
        assert_eq!(logs_read(&json!({"kind": "drive"})).err().unwrap().0, "bad_input", "no id");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// drive.change asks for a different server, port, user, folder, share, key file or domain; same place, other spelling: no.
    #[test] fn drive_change_same_or_different_place() {
        let now = json!({"kind": "sftp", "folder": "photos/2026", "params": {"host": "nas.local", "port": "22", "user": "bob", "key_file": "", "share": "", "domain": ""}});
        let same = |p: Value, f: &str| !place_differs("sftp", Some(&now), &p, f);
        assert!(same(json!({"host": "NAS.local", "user": "bob"}), "photos/2026/"), "same place, other spelling");
        assert!(!same(json!({"host": "nas.local", "user": "bob"}), "/photos/2026"), "from the top of the server, not from home");
        assert!(same(json!({"host": "nas.local", "port": "22", "user": "bob", "tls": true}), "photos/2026"), "other harmless detail");
        assert!(!same(json!({"host": "other", "user": "bob"}), "photos/2026"));
        assert!(!same(json!({"host": "nas.local", "port": "2222", "user": "bob"}), "photos/2026"));
        assert!(!same(json!({"host": "nas.local", "user": "eve"}), "photos/2026"));
        assert!(!same(json!({"host": "nas.local", "user": "bob"}), "photos"));
        assert!(!same(json!({"host": "nas.local", "user": "bob", "key_file": "/k"}), "photos/2026"), "a new key");
        assert!(place_differs("sftp", None, &json!({"host": "nas.local", "user": "bob"}), "photos/2026"), "unknown now = different");
        let smb = json!({"kind": "smb", "folder": "a", "params": {"host": "h", "port": "445", "user": "u", "share": "s", "domain": "W"}});
        assert!(!place_differs("smb", Some(&smb), &json!({"host": "h", "user": "u", "share": "s", "domain": "W"}), "a"));
        assert!(place_differs("smb", Some(&smb), &json!({"host": "h", "user": "u", "share": "t", "domain": "W"}), "a"));
        assert!(place_differs("smb", Some(&smb), &json!({"host": "h", "user": "u", "share": "s", "domain": "X"}), "a"));
        let dav = json!({"kind": "webdav", "folder": "", "params": {"url": "https://x/dav", "user": "u"}});
        assert!(!place_differs("webdav", Some(&dav), &json!({"url": "HTTPS://x/dav/", "user": "u"}), ""));
        assert!(place_differs("webdav", Some(&dav), &json!({"url": "https://y/dav", "user": "u"}), ""));
    }

    /// template.delete and history.clear keep a copy (mode 600) before deleting; copies older than 30 days go.
    #[test] fn trash_copy_and_30_day_cleanup() {
        use std::os::unix::fs::PermissionsExt;
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = sandbox_home("trash");
        crate::write_json(&crate::mounts_file(), &json!([{"id": "m1", "name": "G", "dir": "/x/G", "remote": "r1"}])).unwrap();
        crate::write_json(&crate::app_file(), &json!({"aiAccess": "trusted"})).unwrap();
        crate::write_json(&crate::data_dir().join("config/templates.json"), &json!([{"id": "t7", "name": "Keep me", "mountId": "m1"}])).unwrap();
        let tid = "t7".to_string();
        std::fs::write(crate::history_file(), "{\"ts\":1,\"name\":\"a.jpg\"}\nnot json\n").unwrap();
        std::fs::write(&crate::deletion_files("m1")[0], "{\"ts\":2,\"name\":\"gone.jpg\"}\n").unwrap();
        let files = || { let mut v: Vec<_> = std::fs::read_dir(trash_dir()).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default(); v.sort(); v };
        assert_eq!(code(&run("template.delete", &json!({"id": "nope"}))), "bad_input");
        assert!(files().is_empty(), "nothing to keep, nothing kept");
        assert_eq!(run("template.delete", &json!({"id": tid}))["ok"], true);
        assert!(!uploads::load_templates().iter().any(|t| t["id"] == tid.as_str()));
        assert_eq!(run("history.clear", &json!({}))["ok"], true);
        assert!(std::fs::read_to_string(crate::history_file()).unwrap().is_empty());
        let f = files();
        assert_eq!(f.len(), 2, "{f:?}");
        for p in &f { assert_eq!(std::fs::metadata(p).unwrap().permissions().mode() & 0o777, 0o600, "{p:?}"); }
        let by = |end: &str| crate::read_json(f.iter().find(|p| p.to_string_lossy().ends_with(end)).unwrap()).unwrap();
        assert_eq!(by(&format!("-template-{tid}.json"))["template"]["name"], "Keep me");
        let h = by("-history.json");
        assert_eq!((h["history"][0]["name"].as_str(), h["history"][1].as_str(), h["deletions"]["m1"][0]["name"].as_str()), (Some("a.jpg"), Some("not json"), Some("gone.jpg")));
        // same second, same name: a second copy gets its own file
        std::fs::write(crate::history_file(), "{\"ts\":3}\n").unwrap();
        assert_eq!(run("history.clear", &json!({}))["ok"], true);
        assert_eq!(files().len(), 3);
        // 30 days: older ones go, younger ones and files of others stay
        let t = unix_now();
        let old = trash_dir().join(format!("{}-history.json", t - TRASH_KEEP_SECS - 10));
        let young = trash_dir().join(format!("{}-history.json", t - TRASH_KEEP_SECS + 3600));
        let other = trash_dir().join("notes.txt");
        for p in [&old, &young, &other] { std::fs::write(p, "{}").unwrap(); }
        trash_tidy_at(t);
        assert!(!old.exists() && young.exists() && other.exists());
        assert_eq!(files().len(), 5);
        trash_tidy_at(t + TRASH_KEEP_SECS + 60);
        assert_eq!(files(), vec![other.clone()], "all of ours are past 30 days now");
        // no copy possible: nothing is deleted
        std::fs::remove_dir_all(trash_dir()).unwrap();
        std::fs::write(trash_dir(), "a file where the folder should be").unwrap();
        std::fs::write(crate::history_file(), "{\"ts\":4}\n").unwrap();
        assert_eq!(code(&run("history.clear", &json!({}))), "failed");
        assert_eq!(std::fs::read_to_string(crate::history_file()).unwrap(), "{\"ts\":4}\n");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Dummy key, throwaway HOME, no browser (debug hook): the job waits for the user, then a cancel ends it cleanly: no
    /// remote, no rclone left. Run by hand: `cargo test google_sign_in_job -- --ignored`.
    #[test] #[ignore] fn google_sign_in_job() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("JM_KEYCHAIN_SERVICE", format!("jm-test-{}", std::process::id()));
        std::env::set_var("JM_SIGNIN_NO_BROWSER", "1");
        let real = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join("Library/Application Support/j-mount/bin/rclone");
        let home = std::env::temp_dir().canonicalize().unwrap().join(format!("jm-gjob-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var("HOME", &home);
        crate::ensure_dirs();
        std::fs::copy(&real, crate::rclone()).expect("a copy of rclone (the program only)");
        crate::save_google_key("1234-dummy.apps.googleusercontent.com".into(), "test-dummy-secret".into()).unwrap();
        let job = crate::aichan::spawn_job("sign-in", "running", |_| run("signin.google.start", &json!({})));
        let w = crate::aichan::job_wait(&job, std::time::Duration::from_secs(5));
        assert_eq!(w["result"]["state"], "waiting_user", "{w}");
        assert!(w["result"]["what"].as_str().unwrap().contains("browser"));
        // a second one is refused while one waits
        assert_eq!(code(&run("signin.google.start", &json!({}))), "failed");
        let c = run("signin.cancel", &json!({}));
        assert_eq!(c["result"]["cancelled"], true, "{c}");
        let done = crate::aichan::job_wait(&job, std::time::Duration::from_secs(10));
        assert_eq!(done["ok"], false, "{done}");
        assert_eq!(done["code"], "denied", "{done}");
        let remotes = crate::rclone_cmd(&["listremotes"]).unwrap();
        assert!(!remotes.contains("jm-drive"), "no half-made remote: {remotes}");
        let left = std::process::Command::new("pgrep").args(["-f", "rclone authorize drive"]).output().unwrap();
        assert!(String::from_utf8_lossy(&left.stdout).trim().is_empty(), "no rclone left");
        let _ = std::fs::remove_dir_all(&home);
    }
}
