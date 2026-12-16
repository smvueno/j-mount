//! `jmount mcp`: an MCP server over stdio (JSON-RPC 2.0, one message per line).
//! Three static tools (status, help, do); the actions live in the app (`actions.list`) and are
//! sent over the same socket call that `jmount call` uses. tools/list never needs the app.
//! Only JSON-RPC goes to stdout; anything else goes to stderr.

use crate::call_value;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::Path;

const DEFAULT_PROTOCOL: &str = "2025-06-18";

const INSTRUCTIONS: &str = "J-MOUNT manages this Mac's cloud and server mounts (add, connect, change, share, status). Three tools only.\n\
1. Start with jmount_status (drives, connected, uploading, waiting, errors, AI level).\n\
2. jmount_help lists every action; give it a group or an action name to see the inputs.\n\
3. Run an action with jmount_do {action, args}.\n\
Slow things (a sign-in in the browser, a question to the user, an upload) answer with a job: call jmount_do with action \"job.wait\" and args {job, seconds: 50} again and again until it is done.\n\
Secrets (passwords, keys): prefer {\"from\":\"user\"} (J-MOUNT asks the user in its own window) or {\"from\":\"file\",\"path\":\"...\"} (a private file in /tmp or $TMPDIR) over {\"from\":\"value\",\"value\":\"...\"}.\n\
Some actions make J-MOUNT ask the user on screen and may wait for the answer; do not retry them while a job is waiting.\n\
Files themselves are not part of this: read and write them in ~/Mounts/<mount> like any program.";

const TOOL_STATUS_DESC: &str = "Overview of J-MOUNT: mounts, which are connected, what is uploading or waiting, errors, and the AI access level. Call this first. Needs the J-MOUNT app.";
const TOOL_HELP_DESC: &str = "List the things J-MOUNT can do (one line each, grouped), or details of one. No input: all actions. {group}: only that group (the part before the first dot, e.g. drive (the mounts), share). {action}: the full description, tier and input schema of that action. Run actions with jmount_do.";
const TOOL_DO_DESC: &str = "Run one J-MOUNT action: {action, args}. Find actions and their args with jmount_help. Slow actions return a job; then call jmount_do with action \"job.wait\" and args {job, seconds: 50} until done. Some actions ask the user in J-MOUNT and may wait for them.";

struct Server<'a> {
    sock: &'a Path,
    bundle: Option<&'a Path>,
    client: String,
    /// the app was already tried to be started once in this session
    start_tried: bool,
}

fn err(id: &Value, code: i64, msg: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": msg}})
}

fn ok(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn text_result(id: &Value, text: String, is_error: bool) -> Value {
    ok(id, json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
}

/// The text of an answer that says "unavailable" in one sentence.
fn answer_error_text(answer: &Value) -> String {
    answer["error"].as_str().unwrap_or("J-MOUNT did not answer.").to_string()
}

fn static_tools() -> Value {
    json!([
        {"name": "jmount_status", "description": TOOL_STATUS_DESC,
         "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}},
        {"name": "jmount_help", "description": TOOL_HELP_DESC,
         "inputSchema": {"type": "object", "properties": {
            "action": {"type": "string", "description": "Action name, e.g. drive.remove: shows its full description and inputs."},
            "group": {"type": "string", "description": "Only this group, e.g. drive (the mount actions), share, settings."}
         }, "additionalProperties": false}},
        {"name": "jmount_do", "description": TOOL_DO_DESC,
         "inputSchema": {"type": "object", "properties": {
            "action": {"type": "string", "description": "Action name from jmount_help, e.g. drive.list."},
            "args": {"type": "object", "description": "The action's inputs, as jmount_help shows."}
         }, "required": ["action"], "additionalProperties": false}}
    ])
}

impl<'a> Server<'a> {
    /// Ask the app. The app is started at most once per session; after a failed start later
    /// calls answer "off" at once.
    fn ask(&mut self, action: &str, args: Value) -> Value {
        let bundle = if self.start_tried { None } else { self.bundle };
        let (line, _) = call_value(action, args, &self.client, self.sock, bundle);
        let a: Value = serde_json::from_str(&line).unwrap_or_else(|_| json!({"ok": false, "code": "failed", "error": "J-MOUNT sent an answer that is not JSON."}));
        if bundle.is_some() && a["code"] == "off" {
            self.start_tried = true;
        }
        a
    }

    fn call_action(&mut self, id: &Value, action: &str, args: Value) -> Value {
        let answer = self.ask(action, args);
        let mut text = answer.to_string();
        let state = answer["result"]["state"].as_str();
        if answer["ok"] == true && matches!(state, Some("waiting_user") | Some("running")) {
            if let Some(job) = answer["result"]["job"].as_str() {
                text.push_str(&format!(
                    "\n\nNot finished yet ({}). Call jmount_do with action \"job.wait\" and args {{\"job\":\"{job}\",\"seconds\":50}} and repeat until the state is done.",
                    if state == Some("waiting_user") { "waiting for the user in J-MOUNT or their browser" } else { "still running" }
                ));
            }
        }
        text_result(id, text, answer["ok"] != true)
    }

    fn help(&mut self, id: &Value, args: &Value) -> Value {
        let group = args["group"].as_str().filter(|s| !s.is_empty());
        let action = args["action"].as_str().filter(|s| !s.is_empty());
        let a = self.ask("actions.list", json!({}));
        if a["ok"] != true {
            return text_result(id, answer_error_text(&a), true);
        }
        let Some(list) = a["result"].as_array() else {
            return text_result(id, "J-MOUNT sent an action list that is not a list.".into(), true);
        };
        if let Some(name) = action {
            return match list.iter().find(|e| e["name"] == name) {
                Some(e) => {
                    let tier = e["tier"].as_str().unwrap_or("run");
                    let mut t = format!("{name} (tier: {tier})\n{}\n", e["description"].as_str().unwrap_or(""));
                    if tier == "confirm" {
                        t.push_str("The user is asked to confirm in J-MOUNT, so this may wait for them.\n");
                    }
                    let schema = if e["input"].is_object() { e["input"].clone() } else { json!({"type": "object"}) };
                    t.push_str(&format!("Input schema: {schema}"));
                    text_result(id, t, false)
                }
                None => text_result(id, format!("No action called {name}. Call jmount_help without input to see them all."), true),
            };
        }
        let mut groups: Vec<(String, Vec<String>)> = Vec::new();
        for e in list {
            let Some(name) = e["name"].as_str() else { continue };
            let g = name.split('.').next().unwrap_or(name).to_string();
            if group.is_some_and(|w| w != g) {
                continue;
            }
            let mut line = format!("{name} - {}", e["description"].as_str().unwrap_or("").lines().next().unwrap_or(""));
            if e["tier"] == "confirm" {
                line.push_str(" (may ask the user)");
            }
            match groups.iter_mut().find(|(n, _)| *n == g) {
                Some((_, v)) => v.push(line),
                None => groups.push((g, vec![line])),
            }
        }
        if groups.is_empty() {
            return text_result(id, format!("No group called {}. Call jmount_help without input to see them all.", group.unwrap_or("")), true);
        }
        let mut t = String::new();
        for (g, lines) in groups {
            t.push_str(&format!("[{g}]\n"));
            for l in lines {
                t.push_str(&l);
                t.push('\n');
            }
        }
        t.push_str("Details and inputs of one: jmount_help {action}. Run: jmount_do {action, args}.");
        text_result(id, t, false)
    }

    fn tools_call(&mut self, id: &Value, params: &Value) -> Value {
        let Some(tool) = params["name"].as_str() else {
            return err(id, -32602, "tools/call needs a tool name.");
        };
        let args = match &params["arguments"] {
            Value::Null => json!({}),
            v if v.is_object() => v.clone(),
            _ => return err(id, -32602, "arguments must be an object."),
        };
        match tool {
            "jmount_status" => self.call_action(id, "status", json!({})),
            "jmount_help" => self.help(id, &args),
            "jmount_do" => {
                let Some(action) = args["action"].as_str().filter(|s| !s.is_empty()) else {
                    return err(id, -32602, "jmount_do needs an action.");
                };
                let a = match &args["args"] {
                    Value::Null => json!({}),
                    v if v.is_object() => v.clone(),
                    _ => return err(id, -32602, "args must be an object."),
                };
                self.call_action(id, action, a)
            }
            _ => err(id, -32602, &format!("Unknown tool: {tool}")),
        }
    }

/// One incoming line -> the reply line, if there is one.
    fn handle(&mut self, line: &str) -> Option<Value> {
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => return Some(err(&Value::Null, -32700, "Parse error: not JSON.")),
        };
        let Some(method) = msg["method"].as_str() else {
            // a response or junk: nothing to answer
            return if msg.is_object() && msg.get("id").is_some() && msg.get("result").is_none() && msg.get("error").is_none() {
                Some(err(&msg["id"], -32600, "Invalid request."))
            } else {
                None
            };
        };
        let id = msg.get("id").cloned();
        let params = &msg["params"];
        let Some(id) = id else {
            // notification: never a reply
            return None;
        };
        Some(match method {
            "initialize" => {
                if let Some(n) = params["clientInfo"]["name"].as_str() {
                    if std::env::var("JMOUNT_CLIENT").is_err() {
                        self.client = n.chars().take(40).collect();
                    }
                }
                let proto = params["protocolVersion"].as_str().unwrap_or(DEFAULT_PROTOCOL);
                ok(&id, json!({
                    "protocolVersion": proto,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "jmount", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": INSTRUCTIONS
                }))
            }
            "ping" => ok(&id, json!({})),
            "tools/list" => ok(&id, json!({"tools": static_tools()})),
            "tools/call" => self.tools_call(&id, params),
            _ => err(&id, -32601, &format!("Method not found: {method}")),
        })
    }
}

/// Serve until stdin ends.
pub fn serve(input: &mut dyn BufRead, out: &mut dyn Write, sock: &Path, bundle: Option<&Path>) {
    let mut s = Server {
        sock,
        bundle,
        client: std::env::var("JMOUNT_CLIENT").unwrap_or_else(|_| "mcp".into()),
        start_tried: false,
    };
    let mut line = String::new();
    loop {
        line.clear();
        match input.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(reply) = s.handle(t) {
            if writeln!(out, "{reply}").and_then(|_| out.flush()).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    /// Pretend app: answers each request by action name from `answers`; records requests.
    fn fake_app(name: &str, answers: Vec<(&'static str, String)>) -> (PathBuf, std::sync::mpsc::Receiver<Value>) {
        let dir = std::env::temp_dir().join(format!("jmount-mcp-{}-{}", std::process::id(), name));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("ai.sock");
        let _ = std::fs::remove_file(&sock);
        let l = UnixListener::bind(&sock).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in l.incoming() {
                let mut s = stream.unwrap();
                let mut line = String::new();
                BufReader::new(s.try_clone().unwrap()).read_line(&mut line).unwrap();
                if line.is_empty() {
                    continue;
                }
                let req: Value = serde_json::from_str(&line).unwrap();
                let a = req["action"].as_str().unwrap().to_string();
                let _ = tx.send(req);
                let ans = answers.iter().find(|(n, _)| *n == a).map(|(_, v)| v.clone()).unwrap_or_else(|| r#"{"ok":false,"code":"unknown_action","error":"No."}"#.into());
                s.write_all(ans.as_bytes()).unwrap();
                s.write_all(b"\n").unwrap();
            }
        });
        (sock, rx)
    }

    fn list_answer() -> String {
        json!({"ok": true, "result": [
            {"name": "status", "tool": "jmount_status", "tier": "read", "description": "Show status.",
             "input": {"type": "object", "properties": {}, "required": [], "additionalProperties": false}},
            {"name": "drive.list", "tool": "jmount_drive_list", "tier": "read", "description": "List mounts.\nMore text.",
             "input": {"type": "object"}},
            {"name": "drive.remove", "tool": "jmount_drive_remove", "tier": "confirm", "description": "Remove a mount.",
             "input": {"type": "object", "properties": {"id": {"type": "string"}}, "required": ["id"]}},
            {"name": "share.link", "tool": "jmount_share_link", "tier": "run", "description": "Copy a link.",
             "input": {"type": "object"}}
        ]}).to_string()
    }

    fn run(sock: &Path, lines: &[&str]) -> Vec<Value> {
        let input = lines.join("\n") + "\n";
        let mut r = BufReader::new(input.as_bytes());
        let mut out = Vec::new();
        serve(&mut r, &mut out, sock, None);
        String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    fn missing() -> PathBuf {
        std::env::temp_dir().join("jmount-mcp-nonexistent/ai.sock")
    }

    fn call_line(id: u32, name: &str, args: &str) -> String {
        format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{name}","arguments":{args}}}}}"#)
    }

    fn text(v: &Value) -> String {
        v["result"]["content"][0]["text"].as_str().unwrap().to_string()
    }

    #[test]
    fn initialize_echoes_version_and_notification_is_silent() {
        let out = run(&missing(), &[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","clientInfo":{"name":"t"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
        ]);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0]["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(out[0]["result"]["capabilities"], json!({"tools": {}}));
        assert_eq!(out[0]["result"]["serverInfo"]["name"], "jmount");
        let ins = out[0]["result"]["instructions"].as_str().unwrap();
        assert!(ins.contains("job.wait") && ins.contains("jmount_status") && ins.contains("jmount_help") && ins.contains("jmount_do"));
        assert!(ins.lines().count() <= 12);
        assert_eq!(out[1]["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(out[2]["result"], json!({}));
    }

    #[test]
    fn tools_list_is_three_static_tools_without_app() {
        let out = run(&missing(), &[r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#]);
        let tools = out[0]["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["jmount_status", "jmount_help", "jmount_do"]);
        assert_eq!(tools[2]["inputSchema"]["required"], json!(["action"]));
    }

    #[test]
    fn help_all_group_action_unknown() {
        let (sock, _rx) = fake_app("help", vec![("actions.list", list_answer())]);
        let out = run(&sock, &[
            &call_line(1, "jmount_help", "{}"),
            &call_line(2, "jmount_help", r#"{"group":"drive"}"#),
            &call_line(3, "jmount_help", r#"{"action":"drive.remove"}"#),
            &call_line(4, "jmount_help", r#"{"action":"nope.x"}"#),
            &call_line(5, "jmount_help", r#"{"group":"nope"}"#),
        ]);
        let all = text(&out[0]);
        assert!(all.contains("[drive]") && all.contains("[share]") && all.contains("[status]"));
        assert!(all.contains("drive.remove - Remove a mount. (may ask the user)"));
        assert!(all.contains("drive.list - List mounts.\n") && !all.contains("More text"));
        assert_eq!(out[0]["result"]["isError"], false);
        let g = text(&out[1]);
        assert!(g.contains("drive.list") && !g.contains("share.link"));
        let d = text(&out[2]);
        assert!(d.contains("tier: confirm") && d.contains("\"required\":[\"id\"]"));
        assert_eq!(out[3]["result"]["isError"], true);
        assert_eq!(out[4]["result"]["isError"], true);
    }

    #[test]
    fn do_ok_error_unknown_and_mapping() {
        let (sock, rx) = fake_app("do", vec![
            ("drive.remove", r#"{"ok":false,"code":"refused","error":"Files are waiting."}"#.into()),
            ("drive.list", r#"{"ok":true,"result":[]}"#.into()),
        ]);
        let out = run(&sock, &[
            &call_line(1, "jmount_do", r#"{"action":"drive.list"}"#),
            &call_line(2, "jmount_do", r#"{"action":"drive.remove","args":{"id":"m2"}}"#),
            &call_line(3, "jmount_do", r#"{"action":"zzz"}"#),
            &call_line(4, "jmount_do", r#"{}"#),
            &call_line(5, "jmount_nope", r#"{}"#),
        ]);
        assert_eq!(out[0]["result"]["isError"], false);
        assert_eq!(out[1]["result"]["isError"], true);
        assert!(text(&out[1]).contains("Files are waiting."));
        assert_eq!(out[2]["result"]["isError"], true);
        assert!(text(&out[2]).contains("unknown_action"));
        assert_eq!(out[3]["error"]["code"], -32602);
        assert_eq!(out[4]["error"]["code"], -32602);
        let reqs: Vec<Value> = rx.try_iter().collect();
        assert_eq!(reqs.iter().find(|r| r["action"] == "drive.remove").unwrap()["args"], json!({"id": "m2"}));
        assert_eq!(reqs.iter().find(|r| r["action"] == "drive.list").unwrap()["args"], json!({}));
    }

    #[test]
    fn status_runs_status_action() {
        let (sock, rx) = fake_app("status", vec![("status", r#"{"ok":true,"result":{"drives":[]}}"#.into())]);
        let out = run(&sock, &[&call_line(1, "jmount_status", "{}")]);
        assert_eq!(out[0]["result"]["isError"], false);
        assert_eq!(serde_json::from_str::<Value>(&text(&out[0])).unwrap()["result"]["drives"], json!([]));
        assert_eq!(rx.try_iter().next().unwrap()["action"], "status");
    }

    #[test]
    fn job_answer_tells_ai_to_wait() {
        let (sock, _rx) = fake_app("job", vec![
            ("drive.remove", r#"{"ok":true,"result":{"state":"waiting_user","job":"j7","what":"Confirm in J-MOUNT"}}"#.into()),
        ]);
        let out = run(&sock, &[&call_line(1, "jmount_do", r#"{"action":"drive.remove","args":{"id":"m2"}}"#)]);
        assert_eq!(out[0]["result"]["isError"], false);
        let t = text(&out[0]);
        assert!(t.contains("jmount_do") && t.contains("job.wait") && t.contains("\"job\":\"j7\"") && t.contains("\"seconds\":50"));
    }

    #[test]
    fn unknown_method_and_parse_error() {
        let out = run(&missing(), &[
            r#"{"jsonrpc":"2.0","id":5,"method":"resources/list"}"#,
            "{nope",
            r#"{"jsonrpc":"2.0","method":"something/else"}"#,
        ]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["error"]["code"], -32601);
        assert_eq!(out[0]["id"], 5);
        assert_eq!(out[1]["error"]["code"], -32700);
    }

    #[test]
    fn app_unavailable_keeps_serving() {
        let out = run(&missing(), &[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
            &call_line(2, "jmount_status", "{}"),
            &call_line(3, "jmount_help", "{}"),
            &call_line(4, "jmount_do", r#"{"action":"drive.list"}"#),
            r#"{"jsonrpc":"2.0","id":5,"method":"ping"}"#,
        ]);
        assert_eq!(out.len(), 5);
        assert_eq!(out[0]["result"]["tools"].as_array().unwrap().len(), 3);
        for i in 1..=3 {
            assert_eq!(out[i]["result"]["isError"], true);
            assert!(text(&out[i]).contains("AI access"));
        }
        assert_eq!(out[4]["result"], json!({}));
    }
}
