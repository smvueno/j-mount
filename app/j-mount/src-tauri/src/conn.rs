// What kind of storage a mount is, and what that storage can do. Google Drive is the default for every entry
// that says nothing. See docs/connections.md.
use crate::{data_dir, mounts_file, rc_body, rclone, rclone_cmd, rconf, read_json, write_json};
use serde_json::{json, Value};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// rclone's backend name of a mount; `drive` (Google) when it is missing.
pub fn provider(m: &Value) -> &str { m["provider"].as_str().filter(|s| !s.is_empty()).unwrap_or("drive") }

pub fn service_name(provider: &str) -> &'static str {
    match provider {
        "drive" => "Google Drive", "sftp" => "SFTP server", "ftp" => "FTP server", "webdav" => "WebDAV server", "smb" => "Windows share",
        "s3" => "S3 storage", "dropbox" => "Dropbox", "onedrive" => "OneDrive", "box" => "Box", "pcloud" => "pCloud", _ => "the server",
    }
}

/// Shortcut files carry "GDrive" for Google and the app's name for everything else.
pub fn shortcut_prefix(provider: &str) -> &'static str { if provider == "drive" { "GDrive - " } else { "J-MOUNT - " } }

pub fn default_caps(provider: &str) -> Value {
    if provider == "drive" { json!({"link": true, "people": true, "hashes": ["md5", "sha1", "sha256"], "poll": true}) }
    else { json!({"link": false, "people": false, "hashes": [], "poll": false}) }
}

/// Caps from the JSON of `rclone backend features <remote>:` (keys `Hashes`, `Features.PublicLink`, `Features.ChangeNotify`).
pub fn caps_from_features(provider: &str, features: &Value) -> Value {
    if provider == "drive" { return default_caps("drive"); }
    json!({"link": features["Features"]["PublicLink"].as_bool().unwrap_or(false), "people": false,
           "hashes": features["Hashes"].as_array().cloned().unwrap_or_default(), "poll": features["Features"]["ChangeNotify"].as_bool().unwrap_or(false)})
}

/// Stored caps, or what the type is known to do until they are filled.
pub fn caps(m: &Value) -> Value { if m["caps"].is_object() { m["caps"].clone() } else { default_caps(provider(m)) } }

/// A mount as it goes into mounts.json: what load_all() derives (`service`, caps that are only the default) is not kept.
pub fn for_storage(m: &Value) -> Value {
    let (mut m, plain) = (m.clone(), default_caps(provider(m)));
    if let Some(o) = m.as_object_mut() { o.remove("service"); if o.get("caps") == Some(&plain) { o.remove("caps"); } }
    m
}

/// Sharing with named people is Google's permission system.
pub fn need_people(m: &Value) -> Result<(), String> {
    if caps(m)["people"].as_bool().unwrap_or(false) { Ok(()) } else { Err("Sharing with people works on Google Drive only.".into()) }
}

/// For a non-Google drive without stored caps: ask rclone what the service can do and keep the answer. Failure leaves them unset.
pub fn fill_caps(id: &str) {
    let raw = || read_json(&mounts_file()).and_then(|v| v.as_array().cloned());
    let Some(m) = raw().and_then(|a| a.into_iter().find(|m| m["id"] == id)) else { return };
    let (p, remote) = (provider(&m).to_string(), m["remote"].as_str().unwrap_or("").to_string());
    if p == "drive" || m["caps"].is_object() || remote.is_empty() { return; }
    let Some(f) = rclone_cmd(&["backend", "features", &format!("{remote}:")]).ok().and_then(|o| serde_json::from_str::<Value>(&o).ok()) else { return };
    // rclone can take seconds: read the list again so a change saved meanwhile (settings, a new mount) is not written over
    let Some(mut all) = raw() else { return };
    let Some(m) = all.iter_mut().find(|m| m["id"] == id) else { return };
    m["caps"] = caps_from_features(&p, &f);
    let _ = write_json(&mounts_file(), &json!(all));
}

// ---------- making a remote without a secret in any process's arguments ----------
/// The whole argument list of the helper. Nothing else may be passed: user and password travel in the environment.
fn rcd_args(port: u16) -> Vec<String> { vec!["rcd".into(), "--rc-addr".into(), format!("127.0.0.1:{port}")] }

/// The rc password (config/rc.secret); made here when no mount has been connected yet.
fn rc_secret() -> Result<String, String> {
    let f = data_dir().join("config/rc.secret");
    if let Some(s) = std::fs::read_to_string(&f).ok().filter(|s| !s.trim().is_empty()) { return Ok(s.trim().to_string()); }
    let s = crate::safe::random_hex(24)?;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::create_dir_all(data_dir().join("config"));
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&f)
        .and_then(|mut o| std::io::Write::write_all(&mut o, s.as_bytes())).map_err(|e| e.to_string())?;
    Ok(s)
}

/// The helper is killed and collected on every way out of create_remote, a panic included.
struct Rcd(Child);
impl Drop for Rcd { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }

/// Make (or replace) a remote in the project's rclone.conf through a short-lived `rclone rcd` on 127.0.0.1: values go in
/// the request body, rclone obscures the passwords itself. `kept` are secrets already in rclone's stored (obscured) form: they are
/// copied as they are. The very first sign-in of a new install is Keychain-protected.
pub fn create_remote(name: &str, kind: &str, params: &Value) -> Result<(), String> { create_with(name, kind, params, &json!({})) }
fn create_with(name: &str, kind: &str, params: &Value, kept: &Value) -> Result<(), String> {
    let secret = rc_secret()?;
    let fresh = crate::load_all().is_empty() && crate::safe::state() == "off";
    let port = (5700u16..5720).find(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok()).ok_or("No free port to talk to rclone.")?;
    let child = Command::new(rclone()).args(rcd_args(port)).env("RCLONE_CONFIG", rconf()).env("RCLONE_RC_USER", "jm").env("RCLONE_RC_PASS", &secret)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    let _helper = Rcd(child);
    let start = Instant::now();
    while rc_body(port as u64, "rc/noop", json!({}), 500).is_none() {
        if start.elapsed() > Duration::from_secs(5) { return Err("rclone did not start.".into()); }
        std::thread::sleep(Duration::from_millis(100));
    }
    let opts = |o: Value| json!({"name": name, "type": kind, "parameters": params, "opt": o});
    let mut made = rc_body(port as u64, "config/create", opts(json!({"obscure": true, "nonInteractive": true})), 30_000).is_some();
    if made && kept.as_object().map_or(false, |o| !o.is_empty()) {
        made = rc_body(port as u64, "config/update", json!({"name": name, "parameters": kept, "opt": {"noObscure": true, "nonInteractive": true}}), 30_000).is_some();
    }
    drop(_helper); // it must not hold the file while it is encrypted
    if !made { return Err("rclone could not save this connection.".into()); }
    // a brand-new install (no mount yet) is protected from its first sign-in on; a failure leaves the sign-in unprotected, which the settings show
    if fresh { let _ = crate::safe::protect(); }
    Ok(())
}

// ---------- servers: the remote(s) behind one mount ----------
fn text(p: &Value, k: &str) -> String { p[k].as_str().unwrap_or("").trim().to_string() }

/// The fields of the server types that hold a secret (never shown, never trimmed, kept in rclone's obscured form).
const SECRET_KEYS: [&str; 2] = ["pass", "key_file_pass"];
/// The secret fields one type takes (`remote_params` reads exactly these): what AI access accepts in `secrets`.
pub fn secret_fields(kind: &str) -> &'static [&'static str] {
    match kind { "sftp" => &SECRET_KEYS, "ftp" | "webdav" | "smb" => &SECRET_KEYS[..1], _ => &[] }
}
fn default_port(kind: &str) -> &'static str { match kind { "sftp" => "22", "ftp" => "21", "smb" => "445", _ => "" } }

/// What the page collected → rclone's parameters. Passwords are not trimmed; empty values are left out.
pub fn remote_params(kind: &str, p: &Value) -> Result<Value, String> {
    let need = |k: &str, label: &str| Some(text(p, k)).filter(|v| !v.is_empty()).ok_or_else(|| format!("Fill in {label}."));
    let host = || need("host", "Server").and_then(|h| if h.starts_with('-') || h.contains(char::is_whitespace) { Err("Check the server address.".into()) } else { Ok(h) });
    let port = || Some(text(p, "port")).filter(|v| !v.is_empty()).unwrap_or_else(|| default_port(kind).into());
    let pass = p["pass"].as_str().unwrap_or("");
    let mut v = match kind {
        "sftp" => {
            let key = text(p, "key_file");
            if key.is_empty() && pass.is_empty() { return Err("Fill in Password.".into()); }
            json!({"host": host()?, "port": port(), "user": need("user", "User name")?, "pass": pass, "key_file": key, "key_file_pass": p["key_file_pass"].as_str().unwrap_or("")})
        }
        "ftp" => json!({"host": host()?, "port": port(), "user": need("user", "User name")?, "pass": pass, "explicit_tls": if p["tls"].as_bool().unwrap_or(false) { "true" } else { "" }}),
        "webdav" => json!({"url": need("url", "Address").and_then(|u| if u.starts_with("http://") || u.starts_with("https://") { Ok(u) } else { Err("The address starts with http:// or https://.".into()) })?, "vendor": Some(text(p, "vendor")).filter(|v| !v.is_empty()).unwrap_or_else(|| "other".into()), "user": text(p, "user"), "pass": pass}),
        "smb" => { need("share", "Share name")?; json!({"host": host()?, "port": port(), "user": need("user", "User name")?, "pass": pass, "domain": text(p, "domain")}) }
        _ => return Err("This kind of mount is not supported.".into()),
    };
    v.as_object_mut().unwrap().retain(|_, x| x.as_str() != Some(""));
    Ok(v)
}

/// "" or the path the mount's top points at (smb: the share first). Slashes at the end are dropped, the inside is kept.
/// sftp and ftp: a leading slash is kept, it means "from the top of the server"; without it the path starts in the sign-in's home folder.
pub fn sub_path(kind: &str, p: &Value, folder: &str) -> String {
    let from_top = folder.trim().starts_with('/');
    let folder = folder.trim().trim_matches('/');
    match kind {
        "smb" => { let share = text(p, "share"); let share = share.trim_matches('/'); if folder.is_empty() { share.into() } else { format!("{share}/{folder}") } }
        "sftp" | "ftp" => if from_top { format!("/{folder}") } else { folder.into() },
        _ => String::new(),
    }
}

/// What names the place: the same key means the same mount (host lower-cased, as servers ignore case).
pub fn target_key(kind: &str, p: &Value, folder: &str) -> String {
    if kind == "webdav" { return format!("webdav|{}|{}", text(p, "url").to_lowercase().trim_end_matches('/'), text(p, "user")); }
    let port = Some(text(p, "port")).filter(|v| !v.is_empty()).unwrap_or_else(|| default_port(kind).into());
    format!("{kind}|{}|{port}|{}|{}", text(p, "host").to_lowercase(), text(p, "user"), sub_path(kind, p, folder))
}

fn known_hosts(remote: &str) -> std::path::PathBuf { data_dir().join("config/known_hosts").join(remote) }

/// First free `jm-<kind><n>` (the `-base` partner counts too).
fn free_name(kind: &str) -> String {
    let all = rclone_cmd(&["listremotes"]).unwrap_or_default();
    let taken = |n: &str| all.lines().any(|l| l.trim_end_matches(':') == n || l.trim_end_matches(':') == format!("{n}-base"));
    (1..1000).map(|n| format!("jm-{kind}{n}")).find(|n| !taken(n)).unwrap_or_else(|| format!("jm-{kind}999"))
}

/// Put a server's keys in this mount's own known-hosts file (mode 600); rclone then refuses a changed key.
fn write_identity(remote: &str, keys: &[u8]) -> Option<String> {
    if keys.is_empty() { return None; }
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let f = known_hosts(remote);
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(f.parent()?).ok()?;
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&f).and_then(|mut o| std::io::Write::write_all(&mut o, keys)).ok()?;
    Some(f.to_string_lossy().into())
}

/// Server identity, trust on first use: the keys the server shows now go in this mount's own file.
fn pin_host_key(remote: &str, host: &str, port: &str) -> Option<String> {
    let out = Command::new("ssh-keyscan").args(["-T", "8", "-p", port, host]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let keys: String = String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.starts_with('#')).map(|l| format!("{l}\n")).collect();
    write_identity(remote, keys.as_bytes())
}

/// Delete a mount's remote, its `-base` partner and its host-key file (local config only). The caller checks no mount uses it.
pub fn forget_remote(remote: &str) {
    for r in [remote.to_string(), format!("{remote}-base")] { let _ = rclone_cmd(&["config", "delete", &r]); }
    let _ = std::fs::remove_file(known_hosts(remote));
    PASSED.lock().unwrap().retain(|(r, _, _)| r != remote);
}

/// Secrets left empty are kept: `stored` is the mount's current remote (`{}` for a new mount). → (rclone's parameters without the kept
/// secrets, the kept secrets as stored). A password only counts for the way of signing in that is chosen (SFTP: password or key).
fn with_kept(kind: &str, p: &Value, stored: &Value) -> Result<(Value, Value), String> {
    let (mut typed, mut kept, key) = (p.clone(), json!({}), !text(p, "key_file").is_empty());
    for (k, used) in [("pass", !key), ("key_file_pass", key)] {
        let have = stored[k].as_str().unwrap_or("");
        if used && p[k].as_str().unwrap_or("").is_empty() && !have.is_empty() { typed[k] = json!(have); kept[k] = json!(have); }
    }
    let mut v = remote_params(kind, &typed)?;
    for k in kept.as_object().unwrap().keys() { v.as_object_mut().unwrap().remove(k); }
    Ok((v, kept))
}

/// Make the remote(s) of one attempt: one remote of the real type, or (a folder inside the server) an alias on a `-base` remote. Nothing is left on failure.
/// `stored`: the mount's current remote when its details are being changed (kept secrets; the same server keeps its pinned identity).
fn make_remote(kind: &str, p: &Value, folder: &str, stored: &Value) -> Result<String, String> {
    let (mut params, kept) = with_kept(kind, p, stored)?;
    let (sub, remote) = (sub_path(kind, p, folder), free_name(kind));
    let real = if sub.is_empty() { remote.clone() } else { format!("{remote}-base") };
    let made = (|| {
        if kind == "sftp" {
            let (host, port) = (params["host"].as_str().unwrap_or("").to_string(), params["port"].as_str().unwrap_or("22").to_string());
            let same = stored["host"].as_str() == Some(&host) && stored["port"].as_str().unwrap_or("22") == port;
            let known = stored["known_hosts_file"].as_str().filter(|_| same).and_then(|f| std::fs::read(f).ok()).and_then(|k| write_identity(&remote, &k))
                .or_else(|| pin_host_key(&remote, &host, &port));
            if let Some(f) = known { params["known_hosts_file"] = json!(f); }
        }
        create_with(&real, kind, &params, &kept)?;
        if sub.is_empty() { Ok(()) } else { create_remote(&remote, "alias", &json!({"remote": format!("{real}:{sub}")})) }
    })();
    match made { Ok(()) => Ok(remote), Err(e) => { forget_remote(&remote); Err(e) } }
}

/// rclone's error line → one plain sentence for the page.
pub fn friendly(err: &str) -> String {
    let e = err.to_lowercase();
    let has = |l: &[&str]| l.iter().any(|s| e.contains(s));
    if has(&["knownhosts", "host key"]) { "The server's identity has changed since it was added. Check with whoever runs it.".into() }
    // the sign-in worked, listing the folder did not
    else if has(&["error in listjson"]) && has(&["permission denied"]) { "This user name is not allowed to open that folder.".into() }
    else if has(&["unable to authenticate", "530 \"", ": 530 ", "530 login", "incorrect password", "login incorrect", "401 unauthorized", "logon failure", "permission denied", "no supported methods remain"]) { "Could not sign in: wrong user name or password".into() }
    // macOS blocks a first connection inside the local network until its "find devices on your local network" question is answered
    else if has(&["no route to host", "host is down"]) { "Could not reach the server. If macOS just asked about devices on your local network, allow it and connect again.".into() }
    else if has(&["no such host"]) { "Could not find the server. Check the address.".into() }
    else if has(&["connection refused", "i/o timeout", "deadline exceeded", "network is unreachable"]) { "Could not reach the server. Check the address and port.".into() }
    // a plain web server at that address: it answers, but not as WebDAV (hosting accounts often serve WebDAV on their own port)
    else if has(&["501 not implemented", "405 method not allowed"]) { "This address does not answer as WebDAV on this port. Try another port: hosting accounts often use 2078.".into() }
    else if has(&["directory not found"]) { "That folder does not exist on the server.".into() }
    else { format!("Could not connect: {}", ["last error was: ", "NewFs: ", "\": "].iter().fold(err, |t, cut| t.rsplit(cut).next().unwrap_or(t)).trim()) }
}

// ---------- the commands of the "Add a mount" window ----------
/// Remotes whose connection test passed and that no mount uses yet: (remote, kind, target key).
static PASSED: Mutex<Vec<(String, String, String)>> = Mutex::new(Vec::new());

/// Remotes `jm-<kind><n>` (and `-base`) that no mount uses: left by a window closed or an app quit between test and Add.
fn drop_unused(kind: &str) {
    // a mount list that cannot be read is not an empty one: without it nobody knows which sign-ins are in use
    if mounts_file().exists() && read_json(&mounts_file()).and_then(|v| v.as_array().cloned()).is_none() { return; }
    let used: Vec<String> = crate::load_all().iter().filter_map(|m| m["remote"].as_str().map(String::from)).collect();
    let prefix = format!("jm-{kind}");
    for l in rclone_cmd(&["listremotes"]).unwrap_or_default().lines() {
        let name = l.trim_end_matches(':');
        let top = name.strip_suffix("-base").unwrap_or(name);
        if top.strip_prefix(&prefix).map_or(false, |n| n.starts_with(|c: char| c.is_ascii_digit())) && !used.iter().any(|u| u == top) { forget_remote(top); }
    }
}

/// Make a throwaway sign-in from these details and list its top folders. Ok → (remote, number of folders); Err → one sentence, nothing left behind.
const LIST_DIRS: [&str; 11] = ["--dirs-only", "--no-modtime", "--no-mimetype", "--contimeout", "10s", "--timeout", "20s", "--retries", "1", "--low-level-retries", "1"];
fn list_dirs(at: &str) -> Result<Vec<String>, String> {
    let out = rclone_cmd(&[&["lsjson", at], &LIST_DIRS[..]].concat()).map_err(|e| friendly(&e))?;
    let mut names: Vec<String> = serde_json::from_str::<Vec<Value>>(&out).unwrap_or_default().iter().filter_map(|d| d["Name"].as_str().map(String::from)).collect();
    names.sort_by_key(|n| (n.starts_with('.'), n.to_lowercase())); // hidden folders last
    Ok(names)
}
fn probe(kind: &str, p: &Value, folder: &str, stored: &Value) -> Result<(String, usize), String> {
    let remote = make_remote(kind, p, folder, stored)?;
    match list_dirs(&format!("{remote}:")) {
        Ok(names) => Ok((remote, names.len())),
        Err(e) => { forget_remote(&remote); Err(e) }
    }
}

/// Try the connection: make the remote(s), list the top folders. Ok → {remote, folders}; Err → one sentence, nothing left behind.
#[tauri::command]
pub async fn conn_test(kind: String, params: Value, folder: String) -> Result<Value, String> {
    remote_params(&kind, &params)?;
    drop_unused(&kind);
    let (remote, folders) = probe(&kind, &params, &folder, &json!({}))?;
    PASSED.lock().unwrap().push((remote.clone(), kind.clone(), target_key(&kind, &params, &folder)));
    Ok(json!({"remote": remote, "folders": folders}))
}

/// The same for a mount whose connection is being changed: secrets left empty are the saved ones. Only for looking at its folders
/// (`conn_folders`); the page drops the sign-in with `wizard_cancel` and saves through `conn_update`.
#[tauri::command(async)]
pub fn conn_test_saved(id: String, params: Value, folder: String) -> Result<Value, String> {
    let m = crate::find(&id).ok_or("Unknown mount")?;
    let kind = provider(&m);
    if kind == "drive" { return Err("A Google Drive mount has no server details.".into()); }
    let (old, _) = layout(&config_dump()?, m["remote"].as_str().unwrap_or("")).ok_or("This mount's sign-in is missing.")?;
    drop_unused(kind);
    let (remote, folders) = probe(kind, &params, &folder, &old)?;
    PASSED.lock().unwrap().push((remote.clone(), kind.to_string(), target_key(kind, &params, &folder)));
    Ok(json!({"remote": remote, "folders": folders}))
}

/// The folders directly inside `folder` (same meaning as everywhere: a leading slash = from the top of the server) of a sign-in
/// that passed its test and is no mount yet.
#[tauri::command(async)]
pub fn conn_folders(remote: String, params: Value, folder: String) -> Result<Vec<String>, String> {
    let kind = PASSED.lock().unwrap().iter().find(|(r, _, _)| *r == remote).map(|(_, k, _)| k.clone()).ok_or("Check the connection first.")?;
    let base = format!("{remote}-base");
    let real = if config_dump()?[&base].is_object() { base } else { remote };
    list_dirs(&format!("{real}:{}", sub_path(&kind, &params, &folder)))
}

/// What the service can do, asked of the (new) sign-in; the type's defaults when it does not answer.
fn caps_of(kind: &str, remote: &str) -> Value {
    rclone_cmd(&["backend", "features", &format!("{remote}:")]).ok().and_then(|o| serde_json::from_str::<Value>(&o).ok())
        .map(|f| caps_from_features(kind, &f)).unwrap_or_else(|| default_caps(kind))
}

/// Add the mount whose test passed. Err "DUPLICATE:<name>" when the same place is already a mount.
#[tauri::command]
pub async fn conn_create(name: String, remote: String, force: Option<bool>) -> Result<String, String> {
    let (kind, key) = PASSED.lock().unwrap().iter().find(|(r, _, _)| *r == remote).map(|(_, k, t)| (k.clone(), t.clone())).ok_or("Check the connection first.")?;
    crate::dup_check(&key, force)?;
    let id = crate::add_mount(&name, json!({"provider": kind, "remote": remote, "targetKey": key, "caps": caps_of(&kind, &remote)}))?;
    PASSED.lock().unwrap().retain(|(r, _, _)| *r != remote);
    Ok(id)
}

// ---------- changing a mount's connection ----------
fn config_dump() -> Result<Value, String> {
    serde_json::from_str(&rclone_cmd(&["config", "dump"])?).map_err(|_| "rclone's settings could not be read.".to_string())
}

/// A drive's remote in `config dump`: (the real remote's settings, the folder inside it). The alias, when there is one, is followed.
fn layout(dump: &Value, remote: &str) -> Option<(Value, String)> {
    let top = dump[remote].as_object()?;
    if top["type"] != "alias" { return Some((dump[remote].clone(), String::new())); }
    let (base, path) = top["remote"].as_str()?.split_once(':')?;
    dump[base].is_object().then(|| (dump[base].clone(), path.to_string()))
}

/// What the "Change connection" form shows, from the mount's real remote and its folder (smb: share/folder). Never a password or key password.
pub fn info_from_dump(kind: &str, real: &Value, path: &str) -> Value {
    let s = |k: &str| real[k].as_str().unwrap_or("").to_string();
    let (share, folder) = if kind == "smb" { path.split_once('/').unwrap_or((path, "")) } else { ("", path) };
    let port = Some(s("port")).filter(|v| !v.is_empty()).unwrap_or_else(|| default_port(kind).into());
    json!({"kind": kind, "folder": folder, "usesKey": !s("key_file").is_empty(), "hasPass": !s("pass").is_empty() || !s("key_file_pass").is_empty(),
           "params": {"host": s("host"), "port": port, "user": s("user"), "key_file": s("key_file"), "tls": s("explicit_tls") == "true",
                      "url": s("url"), "vendor": s("vendor"), "share": share, "domain": s("domain")}})
}

#[tauri::command(async)]
pub fn conn_info(id: String) -> Result<Value, String> {
    let m = crate::find(&id).ok_or("Unknown mount")?;
    let kind = provider(&m);
    if kind == "drive" { return Err("A Google Drive mount has no server details.".into()); }
    let (real, path) = layout(&config_dump()?, m["remote"].as_str().unwrap_or("")).ok_or("This mount's sign-in is missing.")?;
    let mut i = info_from_dump(kind, &real, &path);
    i["name"] = m["name"].clone();
    Ok(i)
}

/// A drive's sign-in as stored: (name ending, rclone's entry, host-key file) of its `-base` and its own remote.
type Snap = Vec<(&'static str, Value, Option<Vec<u8>>)>;
fn snapshot(dump: &Value, from: &str) -> Snap {
    ["-base", ""].into_iter().filter(|s| dump[format!("{from}{s}")].is_object())
        .map(|s| { let e = dump[format!("{from}{s}")].clone(); let hosts = e["known_hosts_file"].as_str().and_then(|f| std::fs::read(f).ok()); (s, e, hosts) }).collect()
}

/// Make a snapshot's sign-in again under another (or the same) name, secrets exactly as stored.
fn restore_as(snap: &Snap, from: &str, to: &str) -> Result<(), String> {
    for (end, entry, hosts) in snap {
        let (mut p, mut kept) = (entry.clone(), json!({}));
        let kind = p.as_object_mut().and_then(|o| o.remove("type")).and_then(|t| t.as_str().map(String::from)).unwrap_or_default();
        for k in SECRET_KEYS { if let Some(v) = p.as_object_mut().and_then(|o| o.remove(k)) { kept[k] = v; } }
        if kind == "alias" { p["remote"] = json!(p["remote"].as_str().unwrap_or("").replace(&format!("{from}-base:"), &format!("{to}-base:"))); }
        match hosts.as_deref().and_then(|h| write_identity(to, h)) { Some(f) => p["known_hosts_file"] = json!(f), None => { p.as_object_mut().map(|o| o.remove("known_hosts_file")); } }
        create_with(&format!("{to}{end}"), &kind, &p, &kept)?;
    }
    Ok(())
}

/// Change the server, port, user, password or key, and folder of a server mount. The new details are tried on a throwaway sign-in first;
/// then the mount's own sign-in is rebuilt under the same name (its cache belongs to that name) and the old one is put back on any failure.
/// Ok {moved}. Err "MOVE" (a different place: ask, then again with confirm_move), "DUPLICATE:<name>", or one sentence.
#[tauri::command(async)]
pub fn conn_update(id: String, params: Value, folder: String, confirm_move: Option<bool>) -> Result<Value, String> {
    let m = crate::find(&id).ok_or("Unknown mount")?;
    let kind = provider(&m).to_string();
    if kind == "drive" { return Err("A Google Drive mount has no server details.".into()); }
    let (remote, mdir) = (m["remote"].as_str().unwrap_or("").to_string(), m["dir"].as_str().unwrap_or("").to_string());
    let dump = config_dump()?;
    let (old, _) = layout(&dump, &remote).ok_or("This mount's sign-in is missing.")?;
    let key = target_key(&kind, &params, &folder);
    let moved = m["targetKey"].as_str() != Some(key.as_str());
    let (tmp, _) = probe(&kind, &params, &folder, &old)?;
    let done = (|| {
        if moved {
            crate::dup_check(&key, None)?;
            let c = crate::remove_check_inner(&id)?;
            if ["uploading", "queued", "dirty"].iter().any(|k| c[k].as_u64().unwrap_or(0) > 0) { return Err("Some files are still uploading to the old place. Let them finish first.".to_string()); }
            if confirm_move != Some(true) { return Err("MOVE".into()); }
        }
        let (was, new) = (snapshot(&dump, &remote), snapshot(&config_dump()?, &tmp));
        let was_on = crate::stop_and_wait(&id, &mdir, "Nothing was changed.").map_err(|e| { let _ = crate::toggle_mount(id.clone(), true); e })?;
        let swapped = (|| {
            forget_remote(&remote);
            restore_as(&new, &tmp, &remote)?;
            if moved { crate::clear_cache_now(&id)?; }
            // the list is read again: a setting saved while the mount disconnected must not be written over
            let mut all = crate::load_all();
            for x in all.iter_mut().filter(|x| x["id"] == id.as_str()) { x["targetKey"] = json!(key); x["caps"] = caps_of(&kind, &remote); }
            write_json(&mounts_file(), &json!(all))
        })();
        if let Err(e) = swapped { forget_remote(&remote); let _ = restore_as(&was, &remote, &remote); if was_on { let _ = crate::toggle_mount(id.clone(), true); } return Err(e); }
        if was_on { crate::toggle_mount(id.clone(), true)?; }
        Ok(json!({"moved": moved}))
    })();
    forget_remote(&tmp);
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn missing_provider_is_drive() {
        assert_eq!(provider(&json!({})), "drive"); assert_eq!(provider(&json!({"provider": ""})), "drive"); assert_eq!(provider(&json!({"provider": "sftp"})), "sftp");
        assert_eq!(caps(&json!({"id": "m2"})), default_caps("drive"));
        assert_eq!(caps(&json!({"provider": "sftp"})), json!({"link": false, "people": false, "hashes": [], "poll": false}));
    }
    #[test] fn drive_caps_need_no_rclone() {
        assert_eq!(default_caps("drive"), json!({"link": true, "people": true, "hashes": ["md5", "sha1", "sha256"], "poll": true}));
        assert_eq!(caps_from_features("drive", &json!({})), default_caps("drive"));
    }
    #[test] fn features_map_to_caps() {
        let f = json!({"Hashes": ["md5"], "Features": {"PublicLink": false, "ChangeNotify": false}});
        assert_eq!(caps_from_features("sftp", &f), json!({"link": false, "people": false, "hashes": ["md5"], "poll": false}));
        let f = json!({"Hashes": ["md5"], "Features": {"PublicLink": true, "ChangeNotify": true}});
        assert_eq!(caps_from_features("dropbox", &f), json!({"link": true, "people": false, "hashes": ["md5"], "poll": true}));
    }
    #[test] fn service_names() { assert_eq!(service_name("sftp"), "SFTP server"); assert_eq!(service_name("drive"), "Google Drive"); assert_eq!(service_name("zzz"), "the server"); }
    #[test] fn service_is_never_written() {
        let m = for_storage(&json!({"id": "m3", "provider": "sftp", "service": "SFTP server", "caps": default_caps("sftp")}));
        assert!(m.get("service").is_none() && m.get("caps").is_none(), "derived values are not stored");
        let m = for_storage(&json!({"id": "m3", "provider": "sftp", "service": "SFTP server", "caps": {"link": true, "people": false, "hashes": [], "poll": false}}));
        assert!(m.get("service").is_none() && m["caps"]["link"] == true, "filled caps are kept");
    }
    #[test] fn people_sharing_refused_off_google() {
        assert!(need_people(&json!({"id": "m2"})).is_ok() && need_people(&json!({"provider": "drive"})).is_ok());
        assert_eq!(need_people(&json!({"provider": "sftp"})).unwrap_err(), "Sharing with people works on Google Drive only.");
        assert!(need_people(&json!({"provider": "sftp", "caps": {"people": true}})).is_ok());
    }
    #[test] fn shortcut_prefix_by_type() { assert_eq!(shortcut_prefix("drive"), "GDrive - "); assert_eq!(shortcut_prefix("sftp"), "J-MOUNT - "); }
    #[test] fn remote_params_per_kind() {
        let sftp = remote_params("sftp", &json!({"host": " h.example ", "user": "bob", "pass": " p w ", "key_file": ""})).unwrap();
        assert_eq!(sftp, json!({"host": "h.example", "port": "22", "user": "bob", "pass": " p w "}));
        let key = remote_params("sftp", &json!({"host": "h", "port": "2222", "user": "bob", "key_file": "/k", "key_file_pass": "kp"})).unwrap();
        assert_eq!(key, json!({"host": "h", "port": "2222", "user": "bob", "key_file": "/k", "key_file_pass": "kp"}));
        assert_eq!(remote_params("ftp", &json!({"host": "h", "user": "u", "pass": "p", "tls": true})).unwrap(), json!({"host": "h", "port": "21", "user": "u", "pass": "p", "explicit_tls": "true"}));
        assert_eq!(remote_params("ftp", &json!({"host": "h", "user": "u", "pass": "p", "tls": false})).unwrap(), json!({"host": "h", "port": "21", "user": "u", "pass": "p"}));
        assert_eq!(remote_params("webdav", &json!({"url": "https://x/dav", "user": "u", "pass": "p"})).unwrap(), json!({"url": "https://x/dav", "vendor": "other", "user": "u", "pass": "p"}));
        assert_eq!(remote_params("webdav", &json!({"url": "https://x", "vendor": "nextcloud"})).unwrap(), json!({"url": "https://x", "vendor": "nextcloud"}));
        assert_eq!(remote_params("smb", &json!({"host": "nas", "share": "s", "user": "u", "pass": "p", "domain": "WORK"})).unwrap(), json!({"host": "nas", "port": "445", "user": "u", "pass": "p", "domain": "WORK"}));
    }
    #[test] fn remote_params_missing_field() {
        let err = |k: &str, p: Value| remote_params(k, &p).unwrap_err();
        assert_eq!(err("sftp", json!({"user": "u", "pass": "p"})), "Fill in Server.");
        assert_eq!(err("sftp", json!({"host": "h", "pass": "p"})), "Fill in User name.");
        assert_eq!(err("sftp", json!({"host": "h", "user": "u"})), "Fill in Password.");
        assert_eq!(err("ftp", json!({"host": "h"})), "Fill in User name.");
        assert_eq!(err("webdav", json!({"url": " "})), "Fill in Address.");
        assert_eq!(err("smb", json!({"host": "h", "user": "u"})), "Fill in Share name.");
        assert_eq!(err("smb", json!({"share": "s", "user": "u"})), "Fill in Server.");
        assert_eq!(err("sftp", json!({"host": "-oProxyCommand=x", "user": "u", "pass": "p"})), "Check the server address.");
        assert_eq!(err("webdav", json!({"url": "dav.example.com/x"})), "The address starts with http:// or https://.");
        assert!(err("s3", json!({})).contains("not supported"));
    }
    #[test] fn sub_path_trims() {
        let smb = json!({"share": "s"});
        // a leading slash is a place on the whole server, none is inside the sign-in's home folder: two different places
        assert_eq!(sub_path("sftp", &json!({}), "/a b/日本/"), "/a b/日本");
        assert_eq!(sub_path("sftp", &json!({}), "a b/日本/"), "a b/日本");
        assert_eq!(sub_path("sftp", &json!({}), " / "), "/");
        assert_eq!(sub_path("ftp", &json!({}), "//var//"), "/var");
        assert_eq!(sub_path("ftp", &json!({}), " "), "");
        assert_eq!(sub_path("smb", &smb, ""), "s");
        assert_eq!(sub_path("smb", &json!({"share": "/s/"}), "/x//y/"), "s/x//y");
        assert_eq!(sub_path("webdav", &json!({"url": "https://x"}), "ignored"), "");
    }
    #[test] fn target_key_same_place_same_key() {
        let a = json!({"host": "NAS.Local", "user": "bob"});
        assert_eq!(target_key("sftp", &a, "写真 A/"), target_key("sftp", &json!({"host": "nas.local", "port": "22", "user": "bob", "pass": "other"}), "写真 A"));
        assert_ne!(target_key("sftp", &a, "a"), target_key("sftp", &a, "b"));
        assert_ne!(target_key("sftp", &a, ""), target_key("sftp", &a, "/"), "home is not the whole server");
        assert_ne!(target_key("sftp", &a, ""), target_key("ftp", &a, ""));
        assert_eq!(target_key("sftp", &a, "a"), "sftp|nas.local|22|bob|a");
        assert_eq!(target_key("webdav", &json!({"url": "HTTPS://X/Dav/", "user": "u"}), ""), target_key("webdav", &json!({"url": "https://x/dav", "user": "u", "pass": "z"}), ""));
        assert_ne!(target_key("smb", &json!({"host": "h", "share": "a", "user": "u"}), ""), target_key("smb", &json!({"host": "h", "share": "b", "user": "u"}), ""));
    }
    /// The strings are what rclone 1.76.1 printed (last line) against `rclone serve sftp|ftp|webdav`, closed ports and a made-up host.
    #[test] fn friendly_sentences() {
        let signin = "Could not sign in: wrong user name or password";
        assert_eq!(friendly("2026/12/13 00:40:41 CRITICAL: Failed to create file system for \"jm-sftp1:\": NewFs: couldn't connect SSH: ssh: handshake failed: ssh: unable to authenticate, attempted methods [none password], no supported methods remain"), signin);
        assert_eq!(friendly("NewFs: failed to make FTP connection to \"127.0.0.1:52212\": 530 \"Incorrect password, not logged in\""), signin);
        assert_eq!(friendly("NOTICE: Failed to lsjson with 2 errors: last error was: error in ListJSON: couldn't list files: 401 Unauthorized: 401 Unauthorized"), signin);
        assert_eq!(friendly("error: logon failure: unknown user name or bad password"), signin);
        let find = "Could not find the server. Check the address.";
        assert_eq!(friendly("NewFs: couldn't connect SSH: dial tcp: lookup nohost.invalid: no such host"), find);
        assert_eq!(friendly("couldn't list files: Propfind \"http://nohost.invalid/\": dial tcp: lookup nohost.invalid: no such host"), find);
        let reach = "Could not reach the server. Check the address and port.";
        assert_eq!(friendly("NewFs: couldn't connect SSH: dial tcp 127.0.0.1:1: connect: connection refused"), reach);
        assert_eq!(friendly("dial tcp 10.0.0.9:22: i/o timeout"), reach);
        assert_eq!(friendly("context deadline exceeded"), reach);
        assert_eq!(friendly("error in ListJSON: couldn't list files: 501 Not Implemented"), "This address does not answer as WebDAV on this port. Try another port: hosting accounts often use 2078.");
        // seen by the user 2026-12-13, first SMB connection before macOS's local-network question was answered
        assert_eq!(friendly("2026/12/13 00:49:57 CRITICAL: Failed to create file system for \"jm-smb1:\": couldn't connect SMB: dial tcp [fe80::6ebf:b5ff:fe04:1fee%en0]:445: connect: no route to host"),
            "Could not reach the server. If macOS just asked about devices on your local network, allow it and connect again.");
        assert_eq!(friendly("2026/12/13 00:49:57 CRITICAL: Failed to create file system for \"jm-smb1:\": something odd"), "Could not connect: something odd");
        assert_eq!(friendly("dial tcp: connect: network is unreachable"), reach);
        assert_eq!(friendly("NewFs: couldn't connect SSH: ssh: handshake failed: knownhosts: key mismatch"), "The server's identity has changed since it was added. Check with whoever runs it.");
        assert_eq!(friendly("NOTICE: Failed to lsjson with 2 errors: last error was: error in ListJSON: directory not found"), "That folder does not exist on the server.");
        // OpenSSH's sftp-server, a folder this user may not read: signed in fine, so not the sign-in sentence
        assert_eq!(friendly("NOTICE: Failed to lsjson with 2 errors: last error was: error in ListJSON: error listing \"\": permission denied"), "This user name is not allowed to open that folder.");
        assert_eq!(friendly("NOTICE: Failed to lsjson with 2 errors: last error was: something odd"), "Could not connect: something odd");
    }
    #[test] fn info_maps_back_to_the_form() {
        let sftp = json!({"type": "sftp", "host": "h", "port": "2222", "user": "u", "pass": "OBSCURED", "key_file": "/k", "key_file_pass": "OBS2", "known_hosts_file": "/x"});
        let i = info_from_dump("sftp", &sftp, "a/b");
        assert_eq!(i["params"], json!({"host": "h", "port": "2222", "user": "u", "key_file": "/k", "tls": false, "url": "", "vendor": "", "share": "", "domain": ""}));
        assert_eq!((&i["folder"], &i["usesKey"], &i["hasPass"]), (&json!("a/b"), &json!(true), &json!(true)));
        assert!(!i.to_string().contains("OBS"), "no password reaches the page");
        let i = info_from_dump("sftp", &json!({"type": "sftp", "host": "h", "user": "u"}), "");
        assert_eq!((i["params"]["port"].clone(), i["folder"].clone(), i["usesKey"].clone(), i["hasPass"].clone()), (json!("22"), json!(""), json!(false), json!(false)));
        let i = info_from_dump("ftp", &json!({"type": "ftp", "host": "h", "user": "u", "pass": "P", "explicit_tls": "true"}), "x/y");
        assert_eq!((i["params"]["tls"].clone(), i["params"]["port"].clone(), i["folder"].clone(), i["hasPass"].clone()), (json!(true), json!("21"), json!("x/y"), json!(true)));
        let i = info_from_dump("webdav", &json!({"type": "webdav", "url": "https://x/dav", "vendor": "nextcloud", "user": "u"}), "");
        assert_eq!((i["params"]["url"].clone(), i["params"]["vendor"].clone(), i["folder"].clone(), i["hasPass"].clone()), (json!("https://x/dav"), json!("nextcloud"), json!(""), json!(false)));
        let smb = json!({"type": "smb", "host": "nas", "user": "u", "pass": "P", "domain": "W"});
        let i = info_from_dump("smb", &smb, "Photos/a/b");
        assert_eq!((i["params"]["share"].clone(), i["folder"].clone(), i["params"]["port"].clone(), i["params"]["domain"].clone()), (json!("Photos"), json!("a/b"), json!("445"), json!("W")));
        let i = info_from_dump("smb", &smb, "Photos");
        assert_eq!((i["params"]["share"].clone(), i["folder"].clone()), (json!("Photos"), json!("")));
    }
    #[test] fn layout_follows_the_alias() {
        let d = json!({"jm-sftp1": {"type": "alias", "remote": "jm-sftp1-base:a b/c"}, "jm-sftp1-base": {"type": "sftp", "host": "h"}, "jm-ftp1": {"type": "ftp", "host": "f"}, "jm-lost": {"type": "alias", "remote": "gone:x"}});
        assert_eq!(layout(&d, "jm-sftp1"), Some((json!({"type": "sftp", "host": "h"}), "a b/c".to_string())));
        assert_eq!(layout(&d, "jm-ftp1"), Some((json!({"type": "ftp", "host": "f"}), String::new())));
        assert_eq!(layout(&d, "jm-lost"), None); assert_eq!(layout(&d, "nope"), None);
    }
    #[test] fn empty_secrets_are_kept_for_the_chosen_sign_in() {
        let stored = json!({"pass": "OBS-P", "key_file_pass": "OBS-K"});
        let (v, kept) = with_kept("sftp", &json!({"host": "h", "user": "u"}), &stored).unwrap();
        assert_eq!((v, kept), (json!({"host": "h", "port": "22", "user": "u"}), json!({"pass": "OBS-P"})));
        let (v, kept) = with_kept("sftp", &json!({"host": "h", "user": "u", "key_file": "/k"}), &stored).unwrap();
        assert_eq!((v, kept), (json!({"host": "h", "port": "22", "user": "u", "key_file": "/k"}), json!({"key_file_pass": "OBS-K"})));
        let (v, kept) = with_kept("ftp", &json!({"host": "h", "user": "u", "pass": "new"}), &stored).unwrap();
        assert_eq!((v["pass"].clone(), kept), (json!("new"), json!({})));
        assert_eq!(with_kept("sftp", &json!({"host": "h", "user": "u"}), &json!({})).unwrap_err(), "Fill in Password.");
        assert_eq!(with_kept("webdav", &json!({"url": "http://x"}), &json!({"pass": "OBS-P"})).unwrap().1, json!({"pass": "OBS-P"}));
    }
    #[test] fn secret_fields_match_remote_params() {
        assert_eq!(secret_fields("sftp"), ["pass", "key_file_pass"]);
        for k in ["ftp", "webdav", "smb"] { assert_eq!(secret_fields(k), ["pass"]); }
        assert!(secret_fields("drive").is_empty() && secret_fields("s3").is_empty());
        // every secret field reaches rclone as given (not trimmed)
        let p = json!({"host": "h", "user": "u", "share": "s", "url": "http://x", "pass": " a b ", "key_file": "/k", "key_file_pass": " c "});
        for k in ["sftp", "ftp", "webdav", "smb"] {
            let v = remote_params(k, &p).unwrap();
            for f in secret_fields(k) { assert_eq!(v[*f], p[*f], "{k} {f}"); }
        }
    }
    #[test] fn rcd_args_carry_no_secret() {
        let (secret, params) = ("s3cr3t-rc-pass", json!({"pass": "marker-9731", "user": "bob", "token": "{\"access_token\":\"x\"}"}));
        let a = rcd_args(5701);
        assert_eq!(a, ["rcd", "--rc-addr", "127.0.0.1:5701"]);
        for v in params.as_object().unwrap().values() { assert!(!a.iter().any(|x| Some(x.as_str()) == v.as_str())); }
        assert!(!a.iter().any(|x| x.contains(secret)));
    }
    /// A pretend server (`rclone serve`) on 127.0.0.1, killed by pid when dropped (also when the test fails).
    struct Server(Child);
    impl Drop for Server { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }
    fn run<F: std::future::Future>(f: F) -> F::Output { tauri::async_runtime::block_on(f) }
    fn serve(kind: &str, root: &std::path::Path, user: &str, pass: &str) -> (Server, u16) {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port(); // the listener is closed again here
        serve_at(kind, root, user, pass, port)
    }
    fn serve_at(kind: &str, root: &std::path::Path, user: &str, pass: &str, port: u16) -> (Server, u16) {
        let c = Command::new(rclone()).args(["serve", kind, &root.to_string_lossy(), "--addr", &format!("127.0.0.1:{port}"), "--user", user, "--pass", pass])
            .env("RCLONE_CONFIG", rconf()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let s = Server(c);
        for _ in 0..50 { if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() { return (s, port); } std::thread::sleep(Duration::from_millis(100)); }
        panic!("{kind} server did not start");
    }
    /// SFTP, FTP and WebDAV against pretend servers in a throwaway home: right and wrong password, nothing left behind, duplicates,
    /// a folder inside the server (alias + base) through a real mount, and removal. SMB cannot be served by rclone (unit tests only).
    /// Run: JM_RCLONE=<path to rclone> cargo test e2e_servers -- --ignored --nocapture   (one e2e test at a time: they set HOME)
    #[test] #[ignore] fn e2e_servers() {
        let rclone_bin = std::env::var("JM_RCLONE").expect("set JM_RCLONE");
        let tmp = std::env::temp_dir().join("jm-conn-e2e"); let _ = std::fs::create_dir_all(&tmp);
        let home = tmp.canonicalize().unwrap().join(format!("s{}", std::process::id()));
        std::env::set_var("HOME", &home);
        crate::ensure_dirs();
        std::os::unix::fs::symlink(&rclone_bin, rclone()).unwrap();
        std::fs::write(rconf(), "").unwrap();
        // ids count up from m2, and the real app's supervisors (m2, m3 … of the user's drives) would be mistaken for this test's drives: take m2..m9 first
        write_json(&mounts_file(), &json!((2..10).map(|n| json!({"id": format!("m{n}"), "name": format!("placeholder{n}"), "dir": home.join(format!("placeholder{n}")).to_string_lossy(), "rc_port": 5578 + n, "remote": ""})).collect::<Vec<_>>())).unwrap();
        let top = home.join("served"); for d in ["写真 A", "other"] { std::fs::create_dir_all(top.join(d)).unwrap(); }
        let left = || rclone_cmd(&["listremotes"]).unwrap().lines().filter(|l| l.starts_with("jm-")).count();
        let hosts = || std::fs::read_dir(data_dir().join("config/known_hosts")).map(|d| d.count()).unwrap_or(0);
        let mut ids = vec![];
        for kind in ["sftp", "ftp", "webdav"] {
            let (l0, h0) = (left(), hosts()); // what earlier drives of this test own
            let (_srv, port) = serve(kind, &top, "tester", "test-pw-1");
            let params = |pass: &str| if kind == "webdav" { json!({"url": format!("http://127.0.0.1:{port}"), "vendor": "other", "user": "tester", "pass": pass}) }
                else { json!({"host": "127.0.0.1", "port": port.to_string(), "user": "tester", "pass": pass}) };
            // 1) wrong password: the sign-in sentence, nothing left; right password: two folders
            let e = run(conn_test(kind.into(), params("wrong"), "".into())).unwrap_err();
            println!("{kind} wrong password -> {e}");
            assert_eq!(e, "Could not sign in: wrong user name or password");
            assert_eq!((left(), hosts()), (l0, h0), "{kind}: nothing may be left after a failed test");
            let t = run(conn_test(kind.into(), params("test-pw-1"), "".into())).expect("test");
            println!("{kind} ok -> {t}");
            assert_eq!(t["folders"], 2);
            // 2) create: type, caps and key stored; the same place again asks
            let id = run(conn_create(format!("{kind} drive"), t["remote"].as_str().unwrap().into(), None)).expect("create");
            let m = crate::find(&id).unwrap();
            println!("{kind} entry: provider={} caps={} key={}", m["provider"], m["caps"], m["targetKey"]);
            assert_eq!(m["provider"], kind); assert!(m["caps"].is_object() && m["caps"]["people"] == false); assert!(m["targetKey"].as_str().unwrap().starts_with(kind));
            assert_eq!(m["targetKey"], target_key(kind, &params(""), ""));
            let again = run(conn_test(kind.into(), params("test-pw-1"), "".into())).unwrap();
            let d = run(conn_create("twin".into(), again["remote"].as_str().unwrap().into(), None)).unwrap_err();
            assert_eq!(d, format!("DUPLICATE:{kind} drive"));
            crate::wizard_cancel(again["remote"].as_str().unwrap().into());
            assert_eq!(left(), l0 + 1, "{kind}: only the mount's own remote remains");
            ids.push(id);
            // "/" is the whole server
            if kind != "webdav" {
                let t = run(conn_test(kind.into(), params("test-pw-1"), "/".into())).expect("whole server");
                assert_eq!(t["folders"], 2, "{kind}: the top of the server");
                // browsing: from the top and from home, down one folder, and a folder that is not there
                let r = t["remote"].as_str().unwrap().to_string();
                std::fs::create_dir_all(top.join("other/in side/.hid")).unwrap(); std::fs::create_dir_all(top.join("other/in side/B")).unwrap();
                let ls = |f: &str| conn_folders(r.clone(), params(""), f.into());
                assert_eq!(ls("/").unwrap(), ["other", "写真 A"]); assert_eq!(ls("").unwrap(), ["other", "写真 A"]);
                assert_eq!(ls("/other").unwrap(), ["in side"]); assert_eq!(ls("other/in side").unwrap(), ["B", ".hid"], "hidden folders last");
                assert_eq!(ls("/nope").unwrap_err(), "That folder does not exist on the server.");
                assert!(conn_folders("jm-nope1".into(), params(""), "/".into()).is_err(), "only a sign-in that passed its test");
                forget_remote(t["remote"].as_str().unwrap());
            }
            // 3) sftp: a folder inside the server, through a real mount
            if kind == "sftp" {
                let t = run(conn_test("sftp".into(), params("test-pw-1"), "/写真 A/".into())).expect("folder test");
                assert_eq!(t["folders"], 0);
                assert_eq!(left(), l0 + 3, "the first drive + alias + base");
                assert_eq!(hosts(), h0 + 2, "one known_hosts file per sftp remote");
                let id = run(conn_create("In folder".into(), t["remote"].as_str().unwrap().into(), None)).expect("create folder drive");
                let m = crate::find(&id).unwrap(); let dir = m["dir"].as_str().unwrap().to_string();
                assert_eq!(m["targetKey"], format!("sftp|127.0.0.1|{port}|tester|/写真 A"));
                assert_eq!(conn_info(id.clone()).unwrap()["folder"], "/写真 A", "the form shows the full path again");
                let wait = |what: &str, f: &dyn Fn() -> bool| { for _ in 0..90 { if f() { return; } std::thread::sleep(Duration::from_secs(1)); } panic!("timed out: {what}"); };
                crate::toggle_mount(id.clone(), true).unwrap();
                wait("mount", &|| crate::is_mounted(&dir));
                std::fs::write(std::path::PathBuf::from(&dir).join("hello.txt"), b"hello").unwrap();
                wait("file arrives", &|| std::fs::read(top.join("写真 A/hello.txt")).map(|b| b == b"hello").unwrap_or(false));
                crate::disconnect_wait(id.clone()).unwrap(); wait("unmount", &|| !crate::is_mounted(&dir));
                crate::remove_mount(id, "DELETE".into()).unwrap();
                assert_eq!((left(), hosts()), (l0 + 1, h0 + 1), "removing the folder drive removes its alias, base and host-key file");
            }
        }
        // 4) a closed port: a plain sentence, soon
        let t0 = Instant::now();
        let e = run(conn_test("sftp".into(), json!({"host": "127.0.0.1", "port": "1", "user": "u", "pass": "p"}), "".into())).unwrap_err();
        println!("closed port -> {e} ({:?})", t0.elapsed());
        assert_eq!(e, "Could not reach the server. Check the address and port."); assert!(t0.elapsed() < Duration::from_secs(15));
        for id in ids { crate::remove_mount(id, "DELETE".into()).unwrap(); }
        assert_eq!((left(), hosts()), (0, 0), "nothing of any mount may be left");
        println!("sandbox: {}", home.display());
    }
    /// Changing a server mount's connection, against pretend SFTP servers in a throwaway home: a wrong password changes nothing, an empty password
    /// keeps the saved one, a new password for the same place keeps a file that was waiting in the cache, a different folder asks first and
    /// clears the cache, and a different place is refused while a file waits. The mount keeps its remote name throughout.
    /// Run: JM_RCLONE=<path to rclone> cargo test e2e_edit_connection -- --ignored --nocapture   (one e2e test at a time: they set HOME)
    #[test] #[ignore] fn e2e_edit_connection() {
        struct Down(String); // the drive's supervisor is asked to stop on every way out, a failed assert included
        impl Drop for Down { fn drop(&mut self) { let _ = crate::toggle_mount(self.0.clone(), false); } }
        let rclone_bin = std::env::var("JM_RCLONE").expect("set JM_RCLONE");
        let tmp = std::env::temp_dir().join("jm-conn-e2e"); let _ = std::fs::create_dir_all(&tmp);
        let home = tmp.canonicalize().unwrap().join(format!("e{}", std::process::id()));
        std::env::set_var("HOME", &home);
        crate::ensure_dirs();
        std::os::unix::fs::symlink(&rclone_bin, rclone()).unwrap();
        std::fs::write(rconf(), "").unwrap();
        // m2..m9 first, so this test's drive gets an id and an rc port that no real mount of the user's uses (as in e2e_servers)
        write_json(&mounts_file(), &json!((2..10).map(|n| json!({"id": format!("m{n}"), "name": format!("placeholder{n}"), "dir": home.join(format!("placeholder{n}")).to_string_lossy(), "rc_port": 5578 + n, "remote": ""})).collect::<Vec<_>>())).unwrap();
        let top = home.join("served");
        for (d, t) in [("写真 A", "A"), ("other", "other")] { std::fs::create_dir_all(top.join(d)).unwrap(); std::fs::write(top.join(d).join("marker.txt"), t).unwrap(); }
        let (s1, p1) = serve("sftp", &top, "tester", "pw1");
        let (_s2, p2) = serve("sftp", &top, "tester", "pw1");
        let page = |port: u16, pass: &str| json!({"host": "127.0.0.1", "port": port.to_string(), "user": "tester", "pass": pass});
        let wait = |what: &str, f: &dyn Fn() -> bool| { for _ in 0..90 { if f() { return; } std::thread::sleep(Duration::from_secs(1)); } panic!("timed out: {what}"); };
        let t = run(conn_test("sftp".into(), page(p1, "pw1"), "写真 A".into())).expect("test");
        let id = run(conn_create("Edit drive".into(), t["remote"].as_str().unwrap().into(), None)).expect("create");
        let _down = Down(id.clone());
        let (m, cache) = (crate::find(&id).unwrap(), data_dir().join(format!("cache/{id}")));
        let (r, dir) = (m["remote"].as_str().unwrap().to_string(), m["dir"].as_str().unwrap().to_string());
        let sign_in = || { let d = config_dump().unwrap(); (d[&r].clone(), d[format!("{r}-base")].clone()) };
        let left = || rclone_cmd(&["listremotes"]).unwrap().lines().filter(|l| l.starts_with("jm-")).count();
        let key = || crate::find(&id).unwrap()["targetKey"].clone();
        let read = |f: &str| std::fs::read_to_string(std::path::PathBuf::from(&dir).join(f)).unwrap();
        let cached = |name: &str| String::from_utf8_lossy(&Command::new("find").args([&cache.join("vfs").to_string_lossy().to_string(), "-name", name]).output().unwrap().stdout).lines().count();
        crate::toggle_mount(id.clone(), true).unwrap();
        wait("mount", &|| crate::is_mounted(&dir));
        assert_eq!(read("marker.txt"), "A");
        let (before, key0) = (sign_in(), key());
        assert_eq!(left(), 2);
        // 0) what the form is filled with: no secret
        let i = conn_info(id.clone()).unwrap();
        println!("info: {i}");
        assert_eq!((i["params"]["port"].clone(), i["folder"].clone(), i["hasPass"].clone(), i["name"].clone()), (json!(p1.to_string()), json!("写真 A"), json!(true), json!("Edit drive")));
        assert!(!i.to_string().contains("pw1") && !i.to_string().contains(before.1["pass"].as_str().unwrap()));
        // 1) a wrong new password: one sentence, nothing changed, the mount keeps working
        let e = conn_update(id.clone(), page(p1, "wrong"), "写真 A".into(), None).unwrap_err();
        println!("wrong password -> {e}");
        assert_eq!(e, "Could not sign in: wrong user name or password");
        assert_eq!((sign_in(), key(), left()), (before.clone(), key0.clone(), 2));
        assert!(crate::is_mounted(&dir)); assert_eq!(read("marker.txt"), "A");
        // 4) an empty password keeps the saved one: the same mount, on the other server (same user and password), and back
        assert_eq!(conn_update(id.clone(), page(p2, ""), "写真 A".into(), None).unwrap_err(), "MOVE");
        assert_eq!((sign_in(), key()), (before.clone(), key0.clone()), "asking changes nothing");
        assert_eq!(conn_update(id.clone(), page(p2, ""), "写真 A".into(), Some(true)).unwrap(), json!({"moved": true}));
        assert_eq!(conn_info(id.clone()).unwrap()["params"]["port"], p2.to_string());
        // looking at the folders with the saved password; the look leaves nothing behind
        let look = conn_test_saved(id.clone(), page(p2, ""), "".into()).expect("saved password");
        let lr = look["remote"].as_str().unwrap().to_string();
        assert!(lr != r && conn_folders(lr.clone(), page(p2, ""), "/".into()).unwrap().contains(&"other".to_string()));
        crate::wizard_cancel(lr.clone());
        assert!(config_dump().unwrap()[&lr].is_null() && conn_folders(lr, page(p2, ""), "/".into()).is_err());
        assert_eq!(sign_in().1["pass"], before.1["pass"], "the kept password is the stored one, byte for byte");
        wait("mount on the other port", &|| crate::is_mounted(&dir)); assert_eq!(read("marker.txt"), "A");
        assert_eq!(conn_update(id.clone(), page(p1, ""), "写真 A".into(), Some(true)).unwrap(), json!({"moved": true}));
        wait("mount back", &|| crate::is_mounted(&dir)); assert_eq!(read("marker.txt"), "A");
        assert_eq!((key(), left(), crate::find(&id).unwrap()["remote"].clone()), (key0.clone(), 2, json!(r)));
        // 2) a new password for the same place: saved at once, and a file waiting in the cache arrives through the new sign-in
        drop(s1); let (_s1b, _) = serve_at("sftp", &top, "tester", "pw2", p1);
        std::fs::write(std::path::PathBuf::from(&dir).join("late.txt"), b"late").unwrap();
        wait("file waits in the cache", &|| crate::cache_meta(&cache).0 == 1);
        assert_eq!(conn_update(id.clone(), page(p1, "pw2"), "写真 A".into(), None).unwrap(), json!({"moved": false}));
        assert_ne!(sign_in().1["pass"], before.1["pass"]); assert_eq!(key(), key0);
        wait("the waiting file arrives", &|| std::fs::read(top.join("写真 A/late.txt")).map(|b| b == b"late").unwrap_or(false));
        wait("mount again", &|| crate::is_mounted(&dir)); wait("cache clean", &|| crate::cache_meta(&cache).0 == 0);
        // 3) another folder: asks first; then the cache is emptied and the mount shows the new folder under the same name
        assert_eq!(read("marker.txt"), "A"); assert!(cached("marker.txt") >= 1, "the cache holds a file of the old folder");
        let was = sign_in();
        assert_eq!(conn_update(id.clone(), page(p1, "pw2"), "other".into(), None).unwrap_err(), "MOVE");
        assert_eq!((sign_in(), key()), (was, key0.clone()));
        assert_eq!(conn_update(id.clone(), page(p1, "pw2"), "other".into(), Some(true)).unwrap(), json!({"moved": true}));
        assert_eq!(cached("marker.txt"), 0, "the old cache is gone");
        wait("mount other folder", &|| crate::is_mounted(&dir)); assert_eq!(read("marker.txt"), "other");
        let now = sign_in();
        assert!(now.0["remote"].as_str().unwrap().ends_with(":other") && now.0["remote"].as_str().unwrap().starts_with(&format!("{r}-base:")));
        assert_eq!((key(), left(), crate::find(&id).unwrap()["remote"].clone()), (json!(format!("sftp|127.0.0.1|{p1}|tester|other")), 2, json!(r)));
        // 5) a different place while a file waits: refused, nothing changed
        crate::disconnect_wait(id.clone()).unwrap(); wait("unmount", &|| !crate::is_mounted(&dir));
        let mut all = crate::load_all(); for x in all.iter_mut().filter(|x| x["id"] == id.as_str()) { x["settings"]["extraFlags"] = json!("--vfs-write-back 1h"); }
        write_json(&mounts_file(), &json!(all)).unwrap();
        crate::toggle_mount(id.clone(), true).unwrap(); wait("mount 2", &|| crate::is_mounted(&dir));
        std::fs::write(std::path::PathBuf::from(&dir).join("held.txt"), b"held").unwrap();
        wait("file held", &|| crate::cache_meta(&cache).0 == 1);
        let (was, k) = (sign_in(), key());
        let e = conn_update(id.clone(), page(p1, "pw2"), "写真 A".into(), Some(true)).unwrap_err();
        println!("dirty + move -> {e}");
        assert_eq!(e, "Some files are still uploading to the old place. Let them finish first.");
        assert_eq!((sign_in(), key(), left()), (was, k, 2)); assert!(crate::is_mounted(&dir)); assert_eq!(crate::cache_meta(&cache).0, 1);
        crate::disconnect_wait(id).unwrap(); wait("final unmount", &|| !crate::is_mounted(&dir));
        let _ = std::fs::remove_dir_all(&home); // the held file only ever existed in this sandbox
        println!("sandbox removed: {}", home.display());
    }
    /// Make a remote through the helper in a throwaway home and prove the password is not kept as typed and no helper is left.
    /// Run: JM_RCLONE=<path to rclone> cargo test e2e_create_remote -- --ignored --nocapture
    #[test] #[ignore] fn e2e_create_remote() {
        let rclone_bin = std::env::var("JM_RCLONE").expect("set JM_RCLONE");
        let tmp = std::env::temp_dir().join("jm-conn-e2e"); let _ = std::fs::create_dir_all(&tmp);
        let home = tmp.canonicalize().unwrap().join(format!("h{}", std::process::id()));
        std::env::set_var("HOME", &home);
        crate::ensure_dirs();
        std::os::unix::fs::symlink(&rclone_bin, rclone()).unwrap();
        std::fs::write(rconf(), "").unwrap();
        // a mount already exists, so this is not a brand-new install: the first sign-in must not touch any Keychain here
        write_json(&mounts_file(), &json!([{"id": "m2", "name": "placeholder", "dir": home.join("placeholder").to_string_lossy(), "rc_port": 5580, "remote": ""}])).unwrap();
        create_remote("jmtestweb", "webdav", &json!({"url": "http://127.0.0.1:9", "vendor": "other", "user": "bob", "pass": "marker-9731"})).expect("create");
        let shown = std::fs::read_to_string(rconf()).unwrap(); // the throwaway config of this test (`config show` hides passwords)
        let line = shown.lines().find(|l| l.starts_with("pass = ")).expect("a pass line");
        println!("stored: {line}");
        assert!(!line.contains("marker-9731"), "password must not be stored as typed");
        let obscured = line.trim_start_matches("pass = ");
        assert_eq!(rclone_cmd(&["reveal", obscured]).unwrap().trim(), "marker-9731", "it must reveal back to the typed value");
        assert!(shown.contains("user = bob") && shown.contains("type = webdav"));
        let left = Command::new("pgrep").args(["-f", &format!("{} rcd --rc-addr 127.0.0.1:57", rclone().display())]).output().unwrap();
        assert!(left.stdout.is_empty(), "no rcd helper may be left");
        println!("sandbox: {}", home.display());
    }
}
