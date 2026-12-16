// The Keychain safe: rclone encrypts config/rclone.conf as a whole, the password lives in the login Keychain.
// Every rclone process gets it through RCLONE_PASSWORD_COMMAND (rclone runs it only when the file is encrypted).
use crate::{load_all, rclone_cmd, rconf, remove_check_inner, supervisor_running, toggle_mount, disconnect_wait};
use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const ACCOUNT: &str = "j-mount";
const HEADER: &str = "# Encrypted rclone configuration File";
const SECURITY: &str = "/usr/bin/security";
const MISSING: &str = "The Keychain has no entry for J-MOUNT.";
/// Two protect runs at once (a double click) would race on the config file.
static BUSY: AtomicBool = AtomicBool::new(false);

/// The Keychain item's service name; tests use their own (`JM_KEYCHAIN_SERVICE`). No spaces: rclone splits the command on them.
pub fn service() -> String {
    std::env::var("JM_KEYCHAIN_SERVICE").ok().filter(|s| !s.is_empty() && !s.contains(char::is_whitespace)).unwrap_or_else(|| "j-mount-sign-ins".into())
}

/// The user's real login Keychain, named explicitly: `security` finds no default Keychain when HOME is something else
/// (a test's throwaway home), and the home comes from the passwd database, never from $HOME. None when the path has spaces.
fn keychain() -> Option<String> {
    let home = unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if pw.is_null() { return None; }
        std::ffi::CStr::from_ptr((*pw).pw_dir).to_string_lossy().into_owned()
    };
    Some(format!("{home}/Library/Keychains/login.keychain-db")).filter(|p| !p.contains(char::is_whitespace))
}

fn lookup_args() -> Vec<String> {
    ["find-generic-password", "-s", &service(), "-a", ACCOUNT, "-w"].iter().map(|s| s.to_string()).chain(keychain()).collect()
}

/// What rclone runs to get the password. It carries no secret: only where to look.
pub fn password_command() -> String { format!("{SECURITY} {}", lookup_args().join(" ")) }

/// First thing in main(): every child (rclone, the supervisors, scripts) inherits this. A missing key fails at once
/// instead of rclone asking on a terminal that is not there.
pub fn init_env() {
    std::env::set_var("RCLONE_PASSWORD_COMMAND", password_command());
    std::env::set_var("RCLONE_ASK_PASSWORD", "false");
}

/// rclone's header, first line only: the file itself is never read into memory here.
pub fn is_encrypted() -> bool { is_encrypted_file(&rconf()) }
fn is_encrypted_file(p: &PathBuf) -> bool {
    let mut line = String::new();
    std::fs::File::open(p).map(std::io::BufReader::new).ok().map_or(false, |mut r| r.read_line(&mut line).is_ok() && line.trim_end() == HEADER)
}

/// Run `security`, killed after 10 s (a Keychain that wants a password would wait forever). The key goes in on stdin, never in arguments.
fn security(args: &[String], stdin: Option<&str>) -> Result<String, String> {
    let mut c = Command::new(SECURITY).args(args).stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    if let (Some(text), Some(mut i)) = (stdin, c.stdin.take()) { i.write_all(text.as_bytes()).map_err(|e| e.to_string())?; }
    let start = Instant::now();
    let status = loop {
        match c.try_wait().map_err(|e| e.to_string())? {
            Some(s) => break s,
            None if start.elapsed() > Duration::from_secs(10) => { let _ = c.kill(); let _ = c.wait(); return Err("The Keychain did not answer.".into()); }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let mut out = String::new();
    if let Some(mut o) = c.stdout.take() { let _ = o.read_to_string(&mut out); }
    // exit 44 = "the item is not there"; anything else (locked, not ready yet) is not an answer about the item
    if status.success() { Ok(out.trim().to_string()) } else if status.code() == Some(44) { Err(MISSING.into()) } else { Err("The Keychain refused.".into()) }
}

/// `security -i` reads its commands from stdin, so the key never shows in `ps`.
fn store_call(key: &str) -> (Vec<String>, String) {
    (vec!["-i".into()], format!("add-generic-password -a {ACCOUNT} -s {} -w {key} -U {}\n", service(), keychain().unwrap_or_default()))
}

pub fn has_key() -> bool { security(&lookup_args(), None).is_ok() }

/// `on` (encrypted, key there), `off` (not encrypted), `locked` (encrypted and the Keychain says the key is gone),
/// `busy` (encrypted, the Keychain did not answer: locked or not ready yet, which passes by itself).
pub fn state() -> &'static str {
    if !is_encrypted() { return "off"; }
    match security(&lookup_args(), None) { Ok(_) => "on", Err(e) if e == MISSING => "locked", Err(_) => "busy" }
}

/// A run that was cut off (app killed, power lost) can leave the plain safety copy behind: finish what it was doing.
pub fn tidy() {
    let (conf, copy) = (rconf(), rconf().with_file_name("rclone.conf.before-safe"));
    if !copy.exists() { return; }
    // encrypted but the key never made it: the copy is the only readable version, put it back. Otherwise it is not needed.
    if state() == "locked" { let _ = std::fs::rename(&copy, &conf); } else if state() != "busy" { let _ = std::fs::remove_file(&copy); }
}

/// Delete the Keychain item (uninstall with "delete data"; tests).
pub fn forget_key() {
    let args: Vec<String> = ["delete-generic-password", "-s", &service(), "-a", ACCOUNT].iter().map(|s| s.to_string()).chain(keychain()).collect();
    let _ = security(&args, None);
}

pub fn random_hex(bytes: usize) -> Result<String, String> {
    let mut b = vec![0u8; bytes];
    std::fs::File::open("/dev/urandom").and_then(|mut u| u.read_exact(&mut b)).map_err(|e| e.to_string())?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Encrypt the sign-in file with a new key kept in the Keychain. Nothing may be connected. Any failure puts the old file back
/// byte for byte and deletes the key.
pub fn protect() -> Result<(), String> { protect_with(&|| Ok(())) }

/// `check` runs after the file is encrypted and before it counts as done (a test makes it fail).
fn protect_with(check: &dyn Fn() -> Result<(), String>) -> Result<(), String> {
    if BUSY.swap(true, Ordering::SeqCst) { return Err("Protecting is already running.".into()); }
    let r = protect_run(check);
    BUSY.store(false, Ordering::SeqCst);
    r
}

fn protect_run(check: &dyn Fn() -> Result<(), String>) -> Result<(), String> {
    if state() != "off" { return Err("The sign-ins cannot be protected now.".into()); }
    if load_all().iter().any(|m| supervisor_running(m["id"].as_str().unwrap_or(""))) { return Err("Disconnect your mounts first.".into()); }
    // an upload started from the app reads the sign-ins on its own
    if Command::new("pgrep").args(["-f", "rclone (copy|move) "]).stdout(Stdio::null()).status().map(|s| s.success()).unwrap_or(false) { return Err("An upload is running. Let it finish, then try again.".into()); }
    let (conf, copy) = (rconf(), rconf().with_file_name("rclone.conf.before-safe"));
    let before = rclone_cmd(&["listremotes"]).map_err(|_| "Your sign-ins could not be read, so nothing was changed.")?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::copy(&conf, &copy).and_then(|_| std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o600))).map_err(|_| "A safety copy of the sign-ins could not be made, so nothing was changed.")?;
    let done = (|| {
        let key = random_hex(32)?;
        let (args, input) = store_call(&key);
        security(&args, Some(&input))?;
        if security(&lookup_args(), None)? != key { return Err("The Keychain did not keep the key.".to_string()); }
        rclone_cmd(&["config", "encryption", "set"])?;
        if !is_encrypted() || rclone_cmd(&["listremotes"])? != before { return Err("The sign-ins were not readable after encrypting.".to_string()); }
        check()
    })();
    if done.is_err() {
        // rename is atomic: the old file is whole again or the copy is still there to be found
        if std::fs::rename(&copy, &conf).is_err() { return Err("Protecting failed and the old sign-ins could not be put back. Your sign-ins are in rclone.conf.before-safe next to rclone.conf.".into()); }
        forget_key();
        return Err("Your sign-ins could not be protected. Nothing was changed.".into());
    }
    let _ = std::fs::remove_file(&copy);
    let _ = std::fs::set_permissions(&conf, std::fs::Permissions::from_mode(0o600));
    Ok(())
}

#[tauri::command]
pub fn safe_status() -> Value { json!({"state": state()}) }

/// The button: refuse while files wait to upload; disconnect the connected mounts, protect, connect them again (also when it failed).
#[tauri::command]
pub async fn safe_protect() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(|| {
        let ids: Vec<String> = load_all().iter().filter_map(|m| m["id"].as_str().map(String::from)).collect();
        for id in &ids {
            let c = remove_check_inner(id)?;
            if ["uploading", "queued", "dirty"].iter().any(|k| c[k].as_u64().unwrap_or(0) > 0) { return Err("Some files are still uploading. Let them finish, then try again.".to_string()); }
        }
        let was: Vec<String> = ids.into_iter().filter(|id| supervisor_running(id)).collect();
        let r = (|| { for id in &was { disconnect_wait(id.clone())?; } protect() })();
        for id in &was { let _ = toggle_mount(id.clone(), true); }
        r
    }).await.map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_dir;
        #[test] fn password_command_has_no_secret_and_no_spaces_in_service() {
        std::env::remove_var("JM_KEYCHAIN_SERVICE");
        assert_eq!(service(), "j-mount-sign-ins");
        let c = password_command();
        assert!(c.starts_with("/usr/bin/security find-generic-password -s j-mount-sign-ins -a j-mount -w "), "{c}");
        assert!(c.ends_with("/Library/Keychains/login.keychain-db"), "the login Keychain is named explicitly: {c}");
        std::env::set_var("JM_KEYCHAIN_SERVICE", "has space"); assert_eq!(service(), "j-mount-sign-ins");
        std::env::set_var("JM_KEYCHAIN_SERVICE", "jm-test-1"); assert!(password_command().contains("-s jm-test-1 "));
        std::env::remove_var("JM_KEYCHAIN_SERVICE");
    }
    #[test] fn is_encrypted_reads_the_header() {
        let d = std::env::temp_dir().join(format!("jm-safe-hdr-{}", std::process::id())); std::fs::create_dir_all(&d).unwrap();
        let (enc, plain, none) = (d.join("enc"), d.join("plain"), d.join("none"));
        std::fs::write(&enc, format!("{HEADER}\n\nRCLONE_ENCRYPT_V0:\nabc\n")).unwrap();
        std::fs::write(&plain, "[jm-a]\ntype = alias\n# Encrypted rclone configuration File\n").unwrap();
        assert!(is_encrypted_file(&enc) && !is_encrypted_file(&plain) && !is_encrypted_file(&none));
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn key_goes_in_on_stdin() {
        let key = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let (args, input) = store_call(key);
        assert_eq!(args, ["-i"]);
        assert!(!args.concat().contains(&key[..8]));
        assert!(input.contains(key) && input.starts_with("add-generic-password -a j-mount -s "));
        assert!(!lookup_args().iter().any(|a| a.contains(&key[..8])), "reading the key shows no key either");
    }
    #[test] fn second_protect_at_once_is_refused() {
        BUSY.store(true, Ordering::SeqCst);
        assert_eq!(protect().unwrap_err(), "Protecting is already running.");
        BUSY.store(false, Ordering::SeqCst);
    }
    /// Removes the test's Keychain item and disconnects its mount on every way out, a panic included.
    struct Cleanup(&'static str);
    impl Drop for Cleanup { fn drop(&mut self) { let _ = toggle_mount(self.0.into(), false); forget_key(); } }
    fn run<F: std::future::Future>(f: F) -> F::Output { tauri::async_runtime::block_on(f) }
    /// The whole flow in a throwaway home: a webdav sign-in (password marker) and a mount on a local folder. Only the Keychain item
    /// `jm-test-<pid>` is added to and deleted from the user's existing login Keychain. Needs a rclone with the password command (JM_RCLONE).
    /// Run: JM_RCLONE=<path to rclone> cargo test e2e_safe -- --ignored --nocapture   (one e2e test at a time: they set HOME)
    #[test] #[ignore] fn e2e_safe() {
        let rclone_bin = std::env::var("JM_RCLONE").expect("set JM_RCLONE");
        let tmp = std::env::temp_dir().join("jm-safe-e2e"); let _ = std::fs::create_dir_all(&tmp);
        let home = tmp.canonicalize().unwrap().join(format!("s{}", std::process::id()));
        std::env::set_var("HOME", &home);
        std::env::set_var("JM_KEYCHAIN_SERVICE", format!("jm-test-{}", std::process::id()));
        let _cleanup = Cleanup("jmt7");
        crate::ensure_dirs(); init_env();
        std::os::unix::fs::symlink(&rclone_bin, crate::rclone()).unwrap();
        std::fs::write(rconf(), "").unwrap();
        let (remote, id) = (home.join("remote"), "jmt7"); std::fs::create_dir_all(&remote).unwrap();
        let dir = crate::mounts_dir().join("SafeTest"); let mdir = dir.to_string_lossy().to_string();
        let conf = |flags: &str| crate::write_json(&crate::mounts_file(), &json!([{"id": id, "name": "SafeTest", "provider": "alias", "dir": mdir, "remote": "jm-al", "rc_port": 5597,
            "settings": {"minFreeGB": 1, "connectAtLogin": false, "extraFlags": flags}}])).unwrap();
        let wait = |what: &str, f: &dyn Fn() -> bool| { for _ in 0..90 { if f() { return; } std::thread::sleep(Duration::from_secs(1)); } panic!("timed out: {what}"); };
        let arrives = |name: &str, body: &[u8]| std::fs::read(remote.join(name)).map(|b| b == body).unwrap_or(false);
        conf("--vfs-write-back 1h"); // files stay un-uploaded until the mount disconnects, so there is a dirty file to refuse on
        crate::conn::create_remote("jm-web1", "webdav", &json!({"url": "http://127.0.0.1:9", "vendor": "other", "user": "bob", "pass": "marker-5512"})).unwrap();
        crate::conn::create_remote("jm-al", "alias", &json!({"remote": remote.to_string_lossy()})).unwrap();
        assert_eq!(state(), "off", "a mount exists, so nothing is protected by itself");
        let plain = std::fs::read(rconf()).unwrap();
        let before = rclone_cmd(&["listremotes"]).unwrap();
        assert!(before.contains("jm-web1:") && before.contains("jm-al:"));

        // 1) a file waiting in the cache: the button refuses and nothing changes
        toggle_mount(id.into(), true).unwrap(); wait("mount", &|| crate::is_mounted(&mdir));
        std::fs::write(dir.join("waiting.txt"), b"waiting").unwrap();
        wait("dirty", &|| crate::cache_meta(&data_dir().join(format!("cache/{id}"))).0 == 1);
        let e = run(safe_protect()).unwrap_err(); println!("refused: {e}");
        assert_eq!(e, "Some files are still uploading. Let them finish, then try again.");
        assert_eq!(std::fs::read(rconf()).unwrap(), plain); assert_eq!(state(), "off");
        assert!(crate::supervisor_running(id), "a refused protect leaves the mount connected");
        disconnect_wait(id.into()).unwrap(); wait("unmount", &|| !crate::is_mounted(&mdir));

        // 2) a failure after the key is stored and the file encrypted: the old file is back byte for byte, the key is gone
        let e = protect_with(&|| Err("injected".into())).unwrap_err(); println!("injected: {e}");
        assert_eq!(std::fs::read(rconf()).unwrap(), plain, "old file back, byte for byte");
        assert!(!is_encrypted() && !has_key() && !rconf().with_file_name("rclone.conf.before-safe").exists());

        // 3) the flow: connected mount, nothing waiting (it uploads when the mount connects again)
        conf(""); toggle_mount(id.into(), true).unwrap(); wait("mount 2", &|| crate::is_mounted(&mdir));
        wait("waiting file uploaded", &|| arrives("waiting.txt", b"waiting") && crate::cache_meta(&data_dir().join(format!("cache/{id}"))).0 == 0);
        run(safe_protect()).expect("protect");
        let stored = std::fs::read_to_string(rconf()).unwrap();
        assert_eq!(stored.lines().next().unwrap(), HEADER);
        assert!(!stored.contains("marker-5512") && !stored.contains("[jm"), "no sign-in text in the file");
        assert_eq!(rclone_cmd(&["listremotes"]).unwrap(), before);
        assert_eq!(state(), "on"); assert!(!rconf().with_file_name("rclone.conf.before-safe").exists());
        wait("drive back", &|| crate::is_mounted(&mdir));
        std::fs::write(dir.join("after.txt"), b"after").unwrap();
        wait("new file arrives", &|| arrives("after.txt", b"after"));
        // no secret in anyone's arguments: rclone's own list, and the Keychain command, show no key
        let key = security(&lookup_args(), None).unwrap();
        let ps = String::from_utf8_lossy(&Command::new("ps").args(["-axww", "-o", "command"]).output().unwrap().stdout).to_string();
        assert!(!ps.contains(&key[..16]), "the key must not be in any process's arguments");

        // 4) a further sign-in goes into the encrypted file and it stays encrypted; a refresh-like update too
        crate::conn::create_remote("jm-web2", "webdav", &json!({"url": "http://127.0.0.1:9", "user": "carol", "pass": "marker-5512"})).unwrap();
        rclone_cmd(&["config", "update", "jm-web1", "user", "alice", "--non-interactive"]).unwrap();
        let stored = std::fs::read_to_string(rconf()).unwrap();
        assert!(stored.starts_with(HEADER) && !stored.contains("marker-5512") && rclone_cmd(&["listremotes"]).unwrap().contains("jm-web2:"));

        // 5) the Keychain entry gone: locked, rclone fails at once, a mount does not start, nothing hangs
        disconnect_wait(id.into()).unwrap(); wait("unmount 2", &|| !crate::is_mounted(&mdir));
        forget_key();
        assert_eq!(state(), "locked");
        let t0 = Instant::now();
        assert!(rclone_cmd(&["listremotes"]).is_err() && t0.elapsed() < Duration::from_secs(10), "fails fast");
        assert!(toggle_mount(id.into(), true).unwrap_err().contains("Keychain entry is missing"));
        assert!(!crate::supervisor_running(id));
        println!("sandbox: {}", home.display());
    }
}
