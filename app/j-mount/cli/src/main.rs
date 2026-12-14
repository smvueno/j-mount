//! `jmount`: the small program AI clients and scripts use to talk to a running J-MOUNT.
//! One request line goes to the app's Unix socket, one answer line comes back.
//! Rules: arguments (and so secrets) only come through stdin, never argv; the app is the only
//! thing that decides anything, this program just carries the line.

mod mcp;

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const MAX_ANSWER: u64 = 8 * 1024 * 1024; // an answer line larger than this is refused
const READ_TIMEOUT: Duration = Duration::from_secs(60); // the app answers waiting jobs within 50 s
const START_WAIT: Duration = Duration::from_secs(20);

const HELP: &str = "jmount: talk to a running J-MOUNT (AI access must be on in App settings)\n\n\
  jmount call <action>   read the arguments as JSON on stdin (empty = {}), print the answer line\n\
  jmount list            print the list of actions\n\
  jmount mcp             MCP server over stdio for AI clients (claude mcp add jmount -- <path>/jmount mcp)\n\
  jmount --help\n\n\
Exit code 0 when the answer says ok:true, 1 otherwise.\n\
Env: JMOUNT_CLIENT (name shown in the app, default \"cli\"), JMOUNT_SOCKET (socket path override).\n";

fn socket_path() -> PathBuf {
    if let Ok(p) = std::env::var("JMOUNT_SOCKET") {
        return PathBuf::from(p);
    }
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join("Library/Application Support/j-mount/run/ai.sock")
}

/// The .app folder this binary lives in (`X.app/Contents/MacOS/jmount`), if any.
fn app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    let ok = macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && app.extension()? == "app";
    ok.then(|| app.to_path_buf())
}

fn err_line(code: &str, msg: &str) -> String {
    json!({"ok": false, "code": code, "error": msg}).to_string()
}

fn off_answer() -> String {
    err_line("off", "J-MOUNT is not answering: turn on AI access in J-MOUNT's App settings (and make sure the app is open).")
}

/// Make sure the socket exists: start the app we live in if needed and wait for it.
fn ensure_socket(sock: &Path, bundle: Option<&Path>) -> bool {
    if UnixStream::connect(sock).is_ok() {
        return true;
    }
    // Not inside an app bundle (tests, a dev build): never start anything.
    let Some(app) = bundle else { return false };
    let _ = std::process::Command::new("open").arg("-g").arg(app).status();
    let start = Instant::now();
    while start.elapsed() < START_WAIT {
        if UnixStream::connect(sock).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    false
}

/// Send one request, return (answer line, ok).
fn call(action: &str, args_text: &str, client: &str, sock: &Path, bundle: Option<&Path>) -> (String, bool) {
    let args: Value = if args_text.trim().is_empty() {
        json!({})
    } else {
        match serde_json::from_str(args_text) {
            Ok(v) => v,
            Err(_) => return (err_line("bad_input", "The arguments on stdin are not valid JSON."), false),
        }
    };
    call_value(action, args, client, sock, bundle)
}

fn call_value(action: &str, args: Value, client: &str, sock: &Path, bundle: Option<&Path>) -> (String, bool) {
    if !ensure_socket(sock, bundle) {
        return (off_answer(), false);
    }
    let req = json!({"v": 1, "action": action, "args": args, "client": client}).to_string();
    match exchange(sock, &req) {
        Ok(line) => {
            let ok = serde_json::from_str::<Value>(&line)
                .map(|v| v["ok"] == true)
                .unwrap_or(false);
            (line, ok)
        }
        Err(e) => (err_line("failed", &e), false),
    }
}

fn exchange(sock: &Path, req: &str) -> Result<String, String> {
    let mut s = UnixStream::connect(sock).map_err(|_| "Could not connect to J-MOUNT.".to_string())?;
    s.set_read_timeout(Some(READ_TIMEOUT)).ok();
    s.write_all(req.as_bytes())
        .and_then(|_| s.write_all(b"\n"))
        .map_err(|_| "Could not send the request to J-MOUNT.".to_string())?;
    let mut buf = Vec::new();
    (&s).take(MAX_ANSWER + 1)
        .read_until_newline(&mut buf)
        .map_err(|_| "J-MOUNT did not answer in time.".to_string())?;
    if buf.len() as u64 > MAX_ANSWER {
        return Err("The answer from J-MOUNT is too large.".into());
    }
    let text = String::from_utf8(buf).map_err(|_| "The answer from J-MOUNT is not text.".to_string())?;
    let line = text.trim_end_matches(['\n', '\r']);
    if line.is_empty() {
        return Err("J-MOUNT closed the connection without an answer.".into());
    }
    Ok(line.to_string())
}

/// Read bytes up to and including the first newline (or end of stream).
trait ReadLine {
    fn read_until_newline(&mut self, buf: &mut Vec<u8>) -> std::io::Result<()>;
}
impl<R: Read> ReadLine for R {
    fn read_until_newline(&mut self, buf: &mut Vec<u8>) -> std::io::Result<()> {
        let mut b = [0u8; 8192];
        loop {
            let n = self.read(&mut b)?;
            if n == 0 {
                return Ok(());
            }
            buf.extend_from_slice(&b[..n]);
            if b[..n].contains(&b'\n') {
                return Ok(());
            }
        }
    }
}

/// Returns (text for stdout, exit code).
fn run(args: &[String], stdin: &mut dyn Read, sock: &Path, bundle: Option<&Path>) -> (String, i32) {
    let client = std::env::var("JMOUNT_CLIENT").unwrap_or_else(|_| "cli".into());
    let finish = |(line, ok): (String, bool)| (line, if ok { 0 } else { 1 });
    match args.first().map(String::as_str) {
        Some("call") if args.len() == 2 => {
            let mut text = String::new();
            if stdin.read_to_string(&mut text).is_err() {
                return finish((err_line("bad_input", "The arguments on stdin are not text."), false));
            }
            finish(call(&args[1], &text, &client, sock, bundle))
        }
        Some("call") => (err_line("bad_input", "Usage: jmount call <action> (arguments as JSON on stdin)."), 1),
        Some("list") if args.len() == 1 => finish(call("actions.list", "", &client, sock, bundle)),
        Some("mcp") if args.len() == 1 => {
            // MCP is served from main(): it owns stdin and stdout for the whole run.
            (err_line("failed", "jmount mcp must be started as the program itself."), 1)
        }
        Some("--help") | Some("-h") | Some("help") | None => (HELP.trim_end().to_string(), 0),
        _ => (format!("{}\n{}", err_line("bad_input", "Unknown command."), HELP.trim_end()), 1),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() == 1 && args[0] == "mcp" {
        let stdin = std::io::stdin();
        let mut out = std::io::stdout().lock();
        mcp::serve(&mut stdin.lock(), &mut out, &socket_path(), app_bundle().as_deref());
        return;
    }
    let (out, code) = run(&args, &mut std::io::stdin(), &socket_path(), app_bundle().as_deref());
    println!("{out}");
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc;

    /// Pretend app: answers one request with `answer`, sends the request line it saw back.
    fn fake_app(name: &str, answer: &'static str) -> (PathBuf, mpsc::Receiver<String>) {
        let dir = std::env::temp_dir().join(format!("jmount-test-{}-{}", std::process::id(), name));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("ai.sock");
        let l = UnixListener::bind(&sock).unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            // ensure_socket makes a probe connection first: skip connections that send nothing.
            for stream in l.incoming() {
                let mut s = stream.unwrap();
                let mut line = String::new();
                BufReader::new(s.try_clone().unwrap()).read_line(&mut line).unwrap();
                if line.is_empty() {
                    continue;
                }
                tx.send(line).unwrap();
                s.write_all(answer.as_bytes()).unwrap();
                s.write_all(b"\n").unwrap();
                break;
            }
        });
        (sock, rx)
    }

    fn go(args: &[&str], stdin: &str, sock: &Path) -> (String, i32) {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        run(&a, &mut stdin.as_bytes(), sock, None)
    }

    #[test]
    fn ok_answer_exit_0_and_request_shape() {
        let (sock, rx) = fake_app("ok", r#"{"ok":true,"result":{"x":1}}"#);
        let (out, code) = go(&["call", "status"], r#"{"a":"b"}"#, &sock);
        assert_eq!(code, 0);
        assert_eq!(out, r#"{"ok":true,"result":{"x":1}}"#);
        let req: Value = serde_json::from_str(&rx.recv().unwrap()).unwrap();
        assert_eq!(req["v"], 1);
        assert_eq!(req["action"], "status");
        assert_eq!(req["args"], json!({"a": "b"}));
        assert!(req["client"].is_string());
    }

    #[test]
    fn error_answer_exit_1() {
        let (sock, _rx) = fake_app("err", r#"{"ok":false,"code":"refused","error":"No."}"#);
        let (out, code) = go(&["call", "drive.remove"], "{}", &sock);
        assert_eq!(code, 1);
        assert!(out.contains("refused"));
    }

    #[test]
    fn empty_stdin_is_empty_object() {
        let (sock, rx) = fake_app("empty", r#"{"ok":true,"result":null}"#);
        let (_, code) = go(&["call", "status"], "", &sock);
        assert_eq!(code, 0);
        let req: Value = serde_json::from_str(&rx.recv().unwrap()).unwrap();
        assert_eq!(req["args"], json!({}));
    }

    #[test]
    fn list_calls_actions_list() {
        let (sock, rx) = fake_app("list", r#"{"ok":true,"result":[]}"#);
        let (_, code) = go(&["list"], "", &sock);
        assert_eq!(code, 0);
        let req: Value = serde_json::from_str(&rx.recv().unwrap()).unwrap();
        assert_eq!(req["action"], "actions.list");
    }

    #[test]
    fn missing_socket_without_bundle_is_off() {
        let sock = std::env::temp_dir().join("jmount-test-nonexistent/ai.sock");
        let (out, code) = go(&["call", "status"], "", &sock);
        assert_eq!(code, 1);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["ok"], false);
        assert_eq!(v["code"], "off");
    }

    #[test]
    fn bad_json_and_mcp_and_unknown() {
        let sock = Path::new("/nonexistent/ai.sock");
        let (out, code) = go(&["call", "status"], "{nope", sock);
        assert_eq!(code, 1);
        assert!(out.contains("bad_input"));
        assert_eq!(go(&["--help"], "", sock).1, 0);
        assert_eq!(go(&["frob"], "", sock).1, 1);
    }
}
