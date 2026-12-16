//! A yes/no question in J-MOUNT's own window (docs/plans/2026-12-16-questions-in-own-window.md).
//! Replaces osascript dialogs: those belong to osascript (no Dock icon, may open behind other windows).
//! Modelled on the "from the user" part of secrets.rs. One question at a time; Cancel, closing the window,
//! no answer in time, no app or any error = no.

use serde_json::{json, Value};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};
use tauri::Manager;

/// The question window's name in the window table (main.rs).
const WIN: &str = "ask";

struct Pending { req: String, heading: String, text: String, yes: String, answer: Option<bool> }
static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
static ANSWERED: Condvar = Condvar::new();
static ONE_ASK: Mutex<()> = Mutex::new(());


/// Ask the user in J-MOUNT's own window. True only for an explicit yes. Blocks (call it off the main thread).
/// Without the app (unit tests) no window opens and only `answer` can reply.
pub fn ask(heading: &str, text: &str, yes: &str, max: Duration) -> bool {
    let _one = ONE_ASK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(req) = crate::safe::random_hex(16) else { return false };
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(Pending { req: req.clone(), heading: heading.to_string(), text: text.to_string(), yes: yes.to_string(), answer: None });
    let app = crate::APP.get();
    if let Some(app) = app {
        if crate::open_named(app, WIN, &format!("req={req}")).is_err() {
            *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return false;
        }
    }
    let end = Instant::now() + max;
    let mut g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let got = loop {
        if let Some(a) = g.as_ref().and_then(|p| p.answer) { break a; }
        let now = Instant::now();
        if now >= end { break false; }
        // the window was closed without an answer (its close button)
        if app.is_some_and(|a| a.get_webview_window(WIN).is_none()) { break false; }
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
    got
}

/// The reply to the question `req`. A reply to an older question is ignored.
fn answer(req: &str, yes: bool) -> Result<(), String> {
    let mut g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    match g.as_mut() {
        Some(p) if p.req == req && p.answer.is_none() => { p.answer = Some(yes); ANSWERED.notify_all(); Ok(()) }
        _ => Err("This question is no longer open.".into()),
    }
}

/// What the question window shows. Only the question window may ask.
#[tauri::command]
pub fn ask_prompt(window: tauri::WebviewWindow, req: String) -> Result<Value, String> {
    if window.label() != WIN { return Err("Not this window.".into()); }
    let g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    match g.as_ref() {
        Some(p) if p.req == req => Ok(json!({"heading": p.heading, "text": p.text, "yes": p.yes})),
        _ => Err("This question is no longer open.".into()),
    }
}
/// The question window's reply: yes or no (Cancel). Only the question window may answer.
#[tauri::command]
pub fn ask_answer(window: tauri::WebviewWindow, req: String, yes: bool) -> Result<(), String> {
    if window.label() != WIN { return Err("Not this window.".into()); }
    answer(&req, yes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::tests::HOME_LOCK;

    fn wait_question(max: Duration) -> Option<(String, String, String, String)> {
        let t = Instant::now();
        while t.elapsed() < max {
            if let Some(p) = PENDING.lock().unwrap().as_ref() { return Some((p.req.clone(), p.heading.clone(), p.text.clone(), p.yes.clone())); }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }
    fn reply(yes: bool) { let (req, ..) = wait_question(Duration::from_secs(10)).expect("a question"); answer(&req, yes).unwrap(); }

    #[test] fn asks_and_answers() {
        let _g = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // yes
        let t = std::thread::spawn(|| {
            let (_, h, x, y) = wait_question(Duration::from_secs(10)).unwrap();
            assert_eq!((h.as_str(), x.as_str(), y.as_str()), ("Head", "Body", "Connect"));
            reply(true);
        });
        assert!(ask("Head", "Body", "Connect", Duration::from_secs(10)));
        t.join().unwrap();
        assert!(PENDING.lock().unwrap().is_none(), "the question is closed");
        // cancel; a stale req is refused; answered once only
        let t = std::thread::spawn(|| {
            let (req, ..) = wait_question(Duration::from_secs(10)).unwrap();
            assert!(answer("0000", true).is_err());
            answer(&req, false).unwrap();
            assert!(answer(&req, true).is_err(), "answered once only");
        });
        assert!(!ask("Head", "Body", "Connect", Duration::from_secs(10)));
        t.join().unwrap();
        // no answer in time = no
        assert!(!ask("Head", "Body", "Connect", Duration::from_millis(200)));
        assert!(answer("anything", true).is_err(), "no open question");
    }
}
