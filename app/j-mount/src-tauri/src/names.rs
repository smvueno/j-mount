// Reading names: finding dates and bits of a name, and learning a rule from what the user dragged over. Pure logic, no I/O.
// The only implementation; the pages ask it through commands. Positions count characters of the NFC form of a name.
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

pub type Span = (usize, usize);
pub fn nfc(s: &str) -> String { s.nfc().collect() }

/// A name as characters, next to its "plain" form of the same length (full-width letters and spaces made normal).
struct Name { c: Vec<char>, n: Vec<char> }
fn plain(c: char) -> char {
    match c { '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c), '\u{3000}' => ' ', '–' | '—' | '−' => '-', _ => c }
}
fn name(s: &str) -> Name { let c: Vec<char> = s.nfc().collect(); let n = c.iter().map(|c| plain(*c)).collect(); Name { c, n } }
pub fn plain_text(s: &str) -> String { s.nfc().map(plain).collect() }
pub fn slice(s: &str, a: Span) -> String { s.nfc().skip(a.0).take(a.1.saturating_sub(a.0)).collect() }

fn is_sep(c: char) -> bool { c.is_whitespace() || "_+-.,・、。/|~〜&@#:;".contains(c) }
const PAIRS: [&str; 8] = ["()", "[]", "{}", "「」", "『』", "【】", "〔〕", "《》"];
fn is_br(c: char) -> bool { PAIRS.iter().any(|p| p.contains(c)) }
fn is_jp(c: char) -> bool {
    matches!(c as u32, 0x3005..=0x3007 | 0x3041..=0x3096 | 0x309D..=0x309F | 0x30A1..=0x30FA | 0x30FC..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFF66..=0xFF9F | 0x20000..=0x3FFFF)
}
fn is_latin(c: char) -> bool { c.is_ascii_alphabetic() || ('\u{C0}'..='\u{24F}').contains(&c) && c.is_alphabetic() }

// ---------- dates ----------
#[derive(Clone, Debug, PartialEq)]
pub struct Date { pub at: Span, pub y: i32, pub m: Option<u32>, pub d: Option<u32> }
impl Date {
    pub fn iso(&self) -> String {
        let mut s = format!("{:04}", self.y);
        if let Some(m) = self.m { s += &format!("-{m:02}"); if let Some(d) = self.d { s += &format!("-{d:02}"); } }
        s
    }
}
fn valid(y: i32, m: Option<u32>, d: Option<u32>) -> bool {
    let Some(m) = m else { return d.is_none() };
    let days = match m { 2 => if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) { 29 } else { 28 }, 4 | 6 | 9 | 11 => 30, 1..=12 => 31, _ => return false };
    d.map(|d| (1..=days).contains(&d)).unwrap_or(true)
}
fn patterns() -> &'static [(u8, Regex)] {
    static P: OnceLock<Vec<(u8, Regex)>> = OnceLock::new();
    P.get_or_init(|| [
        (0, r"(20\d\d)\s*年\s*(\d{1,2})\s*月(?:\s*(\d{1,2})\s*日)?"),
        (1, r"(令和|平成)\s*(元|\d{1,2})\s*年(?:\s*(\d{1,2})\s*月(?:\s*(\d{1,2})\s*日)?)?"),
        (2, r"(20\d\d)([-_. ]?)(0[1-9]|1[0-2])([-_. ]?)(0[1-9]|[12]\d|3[01])"),
        (2, r"(20\d\d)([-_.])(\d{1,2})([-_.])(\d{1,2})"),
        (3, r"(\d{1,2})([-_.])(\d{1,2})([-_.])(20\d\d)"),
        (4, r"(?i)(?:(\d{1,2})\.?\s*)?(jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?|sep(?:t(?:ember)?)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)\.?\s*(20\d\d)"),
        (5, r"(\d\d)(0[1-9]|1[0-2])(0[1-9]|[12]\d|3[01])"),
        (6, r"(20\d\d)[-_.](0[1-9]|1[0-2])"),
        (7, r"(20\d\d)年?"),
    ].into_iter().map(|(k, r)| (k, Regex::new(r).unwrap())).collect())
}
fn find_date_in(n: &[char]) -> Option<Date> {
    let text: String = n.iter().collect();
    let idx = |b: usize| text[..b].chars().count();
    for (kind, re) in patterns() {
        let mut from = 0;
        while let Some(c) = re.captures_at(&text, from) {
            let w = c.get(0).unwrap();
            from = w.start() + text[w.start()..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            let (i, j) = (idx(w.start()), idx(w.end()));
            let (before, after) = (if i > 0 { n.get(i - 1) } else { None }, n.get(j));
            // a date never starts or ends in the middle of a longer number
            if before.map(|c| c.is_ascii_digit()).unwrap_or(false) && n[i].is_ascii_digit() { continue; }
            if after.map(|c| c.is_ascii_digit()).unwrap_or(false) && n[j - 1].is_ascii_digit() { continue; }
            if *kind == 4 && before.map(|c| c.is_alphanumeric()).unwrap_or(false) { continue; }
            let g = |k: usize| c.get(k).and_then(|m| m.as_str().parse::<u32>().ok());
            let t = |k: usize| c.get(k).map(|m| m.as_str()).unwrap_or("");
            let (y, m, d) = match kind {
                0 => (g(1), g(2), g(3)),
                1 => (Some(if t(1) == "令和" { 2018 } else { 1988 } + if t(2) == "元" { 1 } else { g(2).unwrap_or(0) }), g(3), g(4)),
                2 => { if t(2) != t(4) { continue; } (g(1), g(3), g(5)) }
                3 => { if t(2) != t(4) { continue; } if g(3) > Some(12) { (g(5), g(1), g(3)) } else { (g(5), g(3), g(1)) } } // day first, unless that cannot be
                4 => { let low = t(2).to_lowercase(); let m = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"].iter().position(|x| low.starts_with(x)).map(|p| p as u32 + 1); (g(3), m, g(1)) }
                5 => { if !(15..=39).contains(&g(1).unwrap_or(0)) { continue; } (g(1).map(|y| y + 2000), g(2), g(3)) }
                6 => (g(1), g(2), None),
                _ => (g(1), None, None),
            };
            let Some(y) = y.map(|y| y as i32) else { continue };
            if valid(y, m, d) { return Some(Date { at: (i, j), y, m, d }); }
        }
    }
    None
}
/// The date in a name: a full date wins over a lone year; of the same kind, the first one.
pub fn find_date(s: &str) -> Option<Date> { find_date_in(&name(s).n) }

// ---------- rules ----------
/// How to find one bit of a name. `k` says which way; the other fields belong to some of the ways.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Rule {
    pub k: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub c: Option<char>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub d: Option<char>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub b: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub w: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub n: Option<usize>,
}
fn rk(k: &str) -> Rule { Rule { k: k.into(), ..Default::default() } }
fn rc(k: &str, c: char) -> Rule { Rule { k: k.into(), c: Some(c), ..Default::default() } }

const HON: [(&str, bool); 9] = [("御中", false), ("様", false), ("殿", false), ("ちゃん", true), ("さま", true), ("さん", true), ("くん", true), ("先生", true), ("家", true)]; // true: only at the end of a word
/// (start of the name, start of the ending, end of the ending)
fn honorific(nd: &[char]) -> Option<(usize, usize, usize)> {
    for (i, j) in runs(nd, |c| !is_sep(c) && !is_br(c) && !c.is_ascii_digit() && c != '\0') {
        for p in i + 1..j {
            for (h, end_only) in HON {
                let h: Vec<char> = h.chars().collect();
                if nd[p..j].starts_with(&h) && (!end_only || p + h.len() == j) { return Some((i, p, p + h.len())); }
            }
        }
    }
    None
}
fn runs(n: &[char], f: impl Fn(char) -> bool) -> Vec<Span> {
    let (mut v, mut i) = (vec![], 0);
    while i < n.len() { if f(n[i]) { let s = i; while i < n.len() && f(n[i]) { i += 1; } v.push((s, i)); } else { i += 1; } }
    v
}
fn words(n: &[char]) -> Vec<Span> { runs(n, |c| !is_sep(c) && !is_br(c)) }
fn trim(n: &[char], a: Span, f: impl Fn(char) -> bool) -> Option<Span> {
    let (mut i, mut j) = a;
    while i < j && f(n[i]) { i += 1; } while j > i && f(n[j - 1]) { j -= 1; }
    if i < j { Some((i, j)) } else { None }
}
fn span_in(r: &Rule, s: &Name) -> Option<Span> {
    let n = &s.n; let len = n.len(); let date = find_date_in(n);
    if len == 0 { return None; }
    let mut nd = n.clone(); if let Some(d) = &date { for c in &mut nd[d.at.0..d.at.1] { *c = '\0'; } } // the date never counts as a number or text
    let sp = |i, j| trim(n, (i, j), |c| c == ' ');
    let first = |c: Option<char>| c.and_then(|c| n.iter().position(|x| *x == c));
    let last = |c: Option<char>| c.and_then(|c| n.iter().rposition(|x| *x == c));
    match r.k.as_str() {
        "whole" => Some((0, len)),
        "dateEndPlus" => {
            // a date right behind a "+" wins, even over an earlier date
            let plus = (0..len).filter(|i| n[*i] == '+').find(|i| find_date_in(&n[i + 1..]).map(|d| d.at.0 == 0).unwrap_or(false));
            plus.or(date.map(|d| d.at.0)).map(|i| (i, len))
        }
        "dateEnd" => date.map(|d| (d.at.0, len)),
        "date" => date.map(|d| d.at),
        "beforeDate" => date.and_then(|d| trim(n, (0, d.at.0), is_sep)),
        "afterDate" => date.and_then(|d| trim(n, (d.at.1, len), is_sep)),
        "name" => honorific(&nd).map(|h| (h.0, h.1)),
        "nameHon" => honorific(&nd).map(|h| (h.0, h.2)),
        "in" => { let b: Vec<char> = r.b.as_deref()?.chars().collect(); if b.len() != 2 { return None; }
            let i = n.iter().position(|x| *x == b[0])?; let j = n[i + 1..].iter().position(|x| *x == b[1])? + i + 1; sp(i + 1, j) }
        "code" => runs(&nd, |c| c.is_ascii_alphabetic()).into_iter().filter(|(i, j)| j - i <= 6).find_map(|(i, j)| {
            let k = if nd.get(j) == Some(&'-') { j + 1 } else { j };
            let e = k + nd[k.min(len)..].iter().take_while(|c| c.is_ascii_digit()).count();
            if e >= k + 2 { Some((i, e)) } else { None } }),
        "num" => runs(&nd, |c| c.is_ascii_digit()).into_iter().find(|(i, j)| j - i >= 3),
        "jp" => runs(&nd, is_jp).into_iter().next(),
        "en" => { let w = runs(&nd, |c| is_latin(c) || c == '\'' || c == '’'); let mut it = w.into_iter().filter(|(i, _)| is_latin(nd[*i])); let mut a = it.next()?;
            for b in it { if b.0 == a.1 + 1 && nd[a.1] == ' ' { a.1 = b.1; } else { break; } } Some(a) }
        "before" => first(r.c).and_then(|i| sp(0, i)),
        "after" => first(r.c).and_then(|i| sp(i + 1, len)),
        "beforeLast" => last(r.c).and_then(|i| sp(0, i)),
        "afterLast" => last(r.c).and_then(|i| sp(i + 1, len)),
        "between" => { let i = first(r.c)?; let d = r.d?; let j = n[i + 1..].iter().position(|x| *x == d)? + i + 1; sp(i + 1, j) }
        "next" => { let want = r.w.as_deref()?.to_lowercase(); let w = words(n); let k = w.iter().position(|(i, j)| n[*i..*j].iter().collect::<String>().to_lowercase() == want)?; w.get(k + 1).copied() }
        "word" => words(n).get(r.n?.checked_sub(1)?).copied(),
        _ => None,
    }
}
pub fn span(r: &Rule, s: &str) -> Option<Span> { span_in(r, &name(s)) }

/// A rule in plain words.
pub fn say(r: &Rule) -> String {
    let q = |c: Option<char>| match c { Some(' ') => "space".to_string(), Some(c) => format!("“{c}”"), None => "?".into() };
    match r.k.as_str() {
        "whole" => "The whole name".into(), "dateEndPlus" => "From the date to the end, with a + in front".into(), "dateEnd" => "From the date to the end".into(),
        "date" => "The date".into(), "beforeDate" => "Everything before the date".into(), "afterDate" => "Everything after the date".into(),
        "name" => "The name before 様, さん, 御中 …".into(), "nameHon" => "The name with its 様, さん, 御中 …".into(),
        "in" => format!("Inside the brackets {}", r.b.as_deref().unwrap_or("")), "code" => "The code (letters and numbers)".into(), "num" => "The number".into(),
        "jp" => "The first Japanese text".into(), "en" => "The first English text".into(),
        "before" => format!("Everything before the first {}", q(r.c)), "after" => format!("Everything after the first {}", q(r.c)),
        "beforeLast" => format!("Everything before the last {}", q(r.c)), "afterLast" => format!("Everything after the last {}", q(r.c)),
        "between" => format!("Between the first {} and the next {}", q(r.c), q(r.d)), "next" => format!("The word after “{}”", r.w.as_deref().unwrap_or("")),
        "word" => format!("Word number {}", r.n.unwrap_or(0)), _ => "?".into(),
    }
}

// ---------- learning ----------
/// Every rule that gives exactly this place in this name, the most meaningful first.
pub fn readings(s: &str, at: Span) -> Vec<Rule> {
    let nm = name(s); let n = &nm.n;
    let mut seps: Vec<char> = vec![]; for c in n.iter().filter(|c| is_sep(**c)) { if !seps.contains(c) { seps.push(*c); } }
    let mut all: Vec<Rule> = ["whole", "date", "dateEndPlus", "dateEnd", "beforeDate", "afterDate", "name", "nameHon"].iter().map(|k| rk(k)).collect();
    all.extend(PAIRS.iter().map(|b| Rule { b: Some(b.to_string()), ..rk("in") }));
    all.extend([rk("code"), rk("num")]);
    all.extend(seps.iter().map(|c| rc("before", *c))); all.extend(seps.iter().map(|c| rc("after", *c)));
    for c in &seps { if n.iter().filter(|x| *x == c).count() > 1 { all.push(rc("beforeLast", *c)); all.push(rc("afterLast", *c)); } }
    for c in &seps { for d in &seps { all.push(Rule { d: Some(*d), ..rc("between", *c) }); } }
    all.extend([rk("jp"), rk("en")]);
    let w = words(n);
    for (i, j) in &w { if !n[*i..*j].iter().any(|c| c.is_ascii_digit()) { all.push(Rule { w: Some(n[*i..*j].iter().collect()), ..rk("next") }); } }
    all.extend((1..=w.len()).map(|i| Rule { n: Some(i), ..rk("word") }));
    all.retain(|r| span_in(r, &nm) == Some(at));
    if all.iter().any(|r| r.k == "dateEnd") { all.retain(|r| r.k != "dateEndPlus"); }
    all
}
/// Rules that fit every example. When no single rule does: pairs of rules, tried in order, one per style of name.
pub fn solve(exs: &[(String, Span)]) -> Vec<Vec<Rule>> {
    let Some(e0) = exs.first() else { return vec![] };
    let fit = |r: &Rule, e: &(String, Span)| span(r, &e.0) == Some(e.1);
    let a = readings(&e0.0, e0.1);
    let one: Vec<Vec<Rule>> = a.iter().filter(|r| exs.iter().all(|e| fit(r, e))).map(|r| vec![r.clone()]).collect();
    if !one.is_empty() || exs.len() < 2 { return one; }
    let mut two = vec![];
    for r in &a {
        let (good, rest): (Vec<_>, Vec<_>) = exs.iter().partition(|e| fit(r, e));
        for x in readings(&rest[0].0, rest[0].1) {
            if !rest.iter().all(|e| fit(&x, e)) { continue; }
            if !rest.iter().any(|e| span(r, &e.0).is_some()) { two.push(vec![r.clone(), x]); }
            else if !good.iter().any(|e| span(&x, &e.0).is_some()) { two.push(vec![x, r.clone()]); }
        }
    }
    two
}

// ---------- name parts ----------
#[derive(Clone, Debug, Serialize, Deserialize, Default)] pub struct Bit { pub rules: Vec<Rule> }
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Tidy { #[serde(default)] pub date: bool, #[serde(default)] pub hon: bool, #[serde(default)] pub width: bool }
fn space() -> String { " ".into() }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Keep { #[serde(default)] pub bits: Vec<Bit>, #[serde(default = "space")] pub join: String, #[serde(default)] pub tidy: Tidy }

pub fn bit_at(b: &Bit, s: &str) -> Option<Span> { b.rules.iter().find_map(|r| span(r, s)) }
fn iso_in(s: &str) -> String { match find_date(s) { Some(d) => { let c: Vec<char> = s.nfc().collect(); c[..d.at.0].iter().collect::<String>() + &d.iso() + &c[d.at.1..].iter().collect::<String>() } None => nfc(s) } }
fn no_hon(s: &str) -> String { for (h, _) in HON { if let Some(x) = s.strip_suffix(h) { if !x.trim().is_empty() { return x.trim().to_string(); } } } s.to_string() }
fn tidy(v: &str, t: &Tidy) -> String {
    let mut v = v.to_string();
    if t.width { v = plain_text(&v); } if t.date { v = iso_in(&v); } if t.hon { v = no_hon(&v); }
    v
}
/// What a name part keeps of a name, and how many of its bits are missing. None: nothing was found.
pub fn keep(k: &Keep, s: &str) -> (Option<String>, usize) {
    if k.bits.is_empty() { return (Some(tidy(&nfc(s), &k.tidy)), 0); }
    let v: Vec<String> = k.bits.iter().filter_map(|b| bit_at(b, s)).map(|a| tidy(&slice(s, a), &k.tidy)).collect();
    let missing = k.bits.len() - v.len();
    (if v.is_empty() { None } else { Some(v.join(&k.join)) }, missing)
}

// ---------- for the pages ----------
/// Things worth offering with one click.
pub fn found(s: &str) -> Vec<Value> {
    let mut list: Vec<(Rule, &str)> = vec![(rk("date"), "Date"), (rk("name"), "Customer name")];
    list.extend(PAIRS.iter().map(|b| (Rule { b: Some(b.to_string()), ..rk("in") }, "In brackets")));
    list.extend([(rk("code"), "Code"), (rk("num"), "Number"), (rk("jp"), "Japanese text"), (rk("en"), "English text")]);
    let mut seen: Vec<Span> = vec![]; let mut out = vec![];
    for (r, l) in list { if let Some(a) = span(&r, s) { if !seen.contains(&a) { seen.push(a); out.push(json!({"rule": r, "label": l, "at": a, "text": slice(s, a)})); } } }
    out
}
/// Everything the name part page shows: {exs:[{name, at:[[i,j]|null per bit]}], bits, join, tidy, others:[name]}.
/// Bits are matched again to the examples; a bit keeps its rule while it still fits.
pub fn learn(q: &Value) -> Value {
    let mut k: Keep = serde_json::from_value(q.clone()).unwrap_or(Keep { bits: vec![], join: space(), tidy: Tidy::default() });
    let exs: Vec<(String, Vec<Option<Span>>)> = q["exs"].as_array().map(|a| a.iter().map(|e| (e["name"].as_str().unwrap_or("").to_string(), serde_json::from_value(e["at"].clone()).unwrap_or_default())).collect()).unwrap_or_default();
    let mut bits = vec![];
    for (i, b) in k.bits.iter_mut().enumerate() {
        let marked: Vec<(String, Span)> = exs.iter().filter_map(|(n, at)| at.get(i).copied().flatten().map(|a| (n.clone(), a))).collect();
        let sets = solve(&marked);
        if !sets.is_empty() && !sets.contains(&b.rules) { b.rules = sets[0].clone(); }
        let mut show: Vec<&Vec<Rule>> = sets.iter().take(12).collect();
        if let Some(mine) = sets.iter().find(|s| **s == b.rules) { if !show.contains(&mine) { show.push(mine); } }
        bits.push(json!({"rules": b.rules, "ok": !sets.is_empty(), "options": show.iter().map(|s| json!({"rules": s, "label": s.iter().map(say).collect::<Vec<_>>().join(", or else: ")})).collect::<Vec<_>>()}));
    }
    let others: Vec<String> = q["others"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(nfc)).collect()).unwrap_or_default();
    let names: Vec<String> = exs.iter().map(|e| nfc(&e.0)).chain(others.into_iter().filter(|o| !exs.iter().any(|e| nfc(&e.0) == *o))).collect();
    let raw: Vec<String> = names.iter().flat_map(|n| if k.bits.is_empty() { vec![n.clone()] } else { k.bits.iter().filter_map(|b| bit_at(b, n)).map(|a| slice(n, a)).collect() }).collect();
    let change = |f: &dyn Fn(&str) -> String| raw.iter().find(|v| f(v) != **v).map(|v| json!({"from": v, "to": f(v)})).unwrap_or(Value::Null);
    let results: Vec<Value> = names.iter().map(|n| { let (v, miss) = keep(&k, n); json!({"name": n, "value": v.clone().unwrap_or_else(|| n.clone()), "whole": v.is_none(), "missing": if v.is_some() { miss } else { 0 }}) }).collect();
    json!({"bits": bits, "results": results, "tidy": {"date": change(&iso_in), "hon": change(&no_hon), "width": change(&plain_text)}})
}

#[cfg(test)]
mod tests {
    use super::*;
    fn d(s: &str) -> Option<String> { find_date(s).map(|d| d.iso()) }
    fn cut(r: Rule, s: &str) -> Option<String> { span(&r, s).map(|a| slice(s, a)) }
    fn x(s: &str, t: &str) -> (String, Span) { let i = s[..s.find(t).unwrap()].chars().count(); (s.into(), (i, i + t.chars().count())) }
    fn one(r: Rule) -> Bit { Bit { rules: vec![r] } }
    #[test] fn dates() {
        for (s, w) in [("Tanaka+2026-03-14 Kyoto", "2026-03-14"), ("20260314_x", "2026-03-14"), ("田中2026年3月14日", "2026-03-14"), ("２０２６年３月１４日", "2026-03-14"),
            ("令和8年3月14日 a", "2026-03-14"), ("令和元年5月", "2019-05"), ("平成30年", "2018"), ("14.03.2026 x", "2026-03-14"), ("03-14-2026", "2026-03-14"), ("14 Mar 2026", "2026-03-14"),
            ("March 2026", "2026-03"), ("260314 Kyoto", "2026-03-14"), ("2026-03 x", "2026-03"), ("Session 2024_05_01", "2024-05-01"), ("2026.3.4", "2026-03-04"), ("2024春", "2024"),
            ("Summary 2026", "2026"), ("Marathon 2026", "2026"), ("2026-02-31 x", "2026-02"), ("Shoot 2024-08 Osaka", "2024-08")] { assert_eq!(d(s).as_deref(), Some(w), "{s}"); }
        for s in ["DSC04210", "Job 1042", "IMG_120231", "Wedding Smith", "12024", ""] { assert_eq!(d(s), None, "{s}"); }
    }
    #[test] fn rules_find_bits() {
        let br = |b: &str| Rule { b: Some(b.into()), ..rk("in") };
        for (r, s, w) in [(rk("name"), "田中様_七五三", "田中"), (rk("name"), "2026年3月14日 山本さん 入学式", "山本"), (rk("name"), "株式会社山田御中", "株式会社山田"), (rk("name"), "七五三 田中様撮影", "田中"),
            (rk("name"), "佐藤家　ファミリー", "佐藤"), (rk("nameHon"), "a_田中様_b", "田中様"), (br("()"), "佐藤（七五三）x", "七五三"), (br("「」"), "「春」の会", "春"), (br("【】"), "a【A社】b", "A社"),
            (rk("code"), "2026-03-14 PT-1042 x", "PT-1042"), (rk("num"), "2026-03-14 No.1042", "1042"), (rk("jp"), "2026年3月14日 京都タワー Photo", "京都タワー"), (rk("en"), "田中 Family Photo 2026", "Family Photo"),
            (rc("before", '_'), "ＡＢＣ＿田中", "ＡＢＣ"), (rk("jp"), "カ\u{3099}イト\u{3099} x", "ガイド"),
            (rk("dateEndPlus"), "Tanaka+2026-03-14 Kyoto", "+2026-03-14 Kyoto"), (rk("dateEndPlus"), "Session 2024_05_01 Family", "2024_05_01 Family"), (rk("dateEndPlus"), "2019 old+2026 new", "+2026 new"),
            (rk("dateEndPlus"), "京都撮影+2026-04-01 田中様", "+2026-04-01 田中様"), (rk("dateEndPlus"), "清水寺2024春", "2024春"), (rk("beforeDate"), "Tanaka+2026-03-14", "Tanaka")] {
            assert_eq!(cut(r.clone(), s).as_deref(), Some(w), "{r:?} {s}"); }
        for (r, s) in [(rk("name"), "さんぽ道"), (rk("name"), "家族写真"), (rk("dateEndPlus"), "Wedding Smith"), (rk("in"), "x"), (rk("code"), "Job"), (rk("num"), "2026-03-14")] { assert_eq!(cut(r, s), None, "{s}"); }
    }
    #[test] fn every_rule_survives_odd_names() {
        let odd = ["", " ", "+", "()", "（", "様", "a", "2026", "++2026--", "\0", "👨‍👩‍👧 2026年", "。。。", "-", "家", "A-", "ﾀﾅｶ様"];
        for s in odd { let nm = nfc(s); let len = nm.chars().count();
            for i in 0..len { for j in i + 1..=len { for r in readings(s, (i, j)) { assert_eq!(span(&r, s), Some((i, j))); let _ = say(&r); } } }
            let _ = found(s); let _ = learn(&json!({"exs": [{"name": s, "at": [[0, len]]}], "bits": [{"rules": []}], "others": odd})); }
        let _ = learn(&json!({})); let _ = learn(&json!({"exs": [{"name": "a", "at": [[0, 99]]}], "bits": [{"rules": [{"k": "nope"}]}]}));
    }
    #[test] fn learning() {
        assert_eq!(solve(&[x("Job 1042 Smith", "1042")])[0], vec![rk("num")]);
        assert_eq!(solve(&[x("Tanaka+2026-03-14 Kyoto", "+2026-03-14 Kyoto")])[0], vec![rk("dateEndPlus")]);
        let two = solve(&[x("田中様_七五三", "田中"), x("七五三（高橋）2025.10.5", "高橋")]);
        assert_eq!(two[0], vec![rk("name"), Rule { b: Some("()".into()), ..rk("in") }]);
        assert!(solve(&[]).is_empty());
    }
    #[test] fn keeping_bits() {
        let k = Keep { bits: vec![one(rc("before", '+')), one(rk("afterDate"))], join: space(), tidy: Tidy::default() };
        assert_eq!(keep(&k, "Tanaka+2026-03-14 Kyoto"), (Some("Tanaka Kyoto".into()), 0));
        assert_eq!(keep(&k, "Session 2024_05_01 Family"), (Some("Family".into()), 1));
        assert_eq!(keep(&k, "Wedding Smith").0, None);
        let k = Keep { bits: vec![one(rk("date")), one(rk("nameHon"))], join: "_".into(), tidy: Tidy { date: true, hon: true, width: false } };
        assert_eq!(keep(&k, "田中様_七五三_令和8年3月14日").0.unwrap(), "2026-03-14_田中");
        assert_eq!(keep(&Keep { bits: vec![], join: space(), tidy: Tidy { width: true, ..Default::default() } }, "ＡＢＣ").0.unwrap(), "ABC");
    }
    #[test] fn learn_reports_for_the_page() {
        let v = learn(&json!({"exs": [{"name": "田中様_七五三_2026年3月14日", "at": [[0, 2], [8, 18]]}], "bits": [{"rules": []}, {"rules": []}], "others": ["鈴木様_お宮参り_2025年11月2日", "Wedding"]}));
        assert_eq!(v["bits"][0]["rules"][0]["k"], "name"); assert_eq!(v["bits"][1]["rules"][0]["k"], "date");
        assert_eq!(v["results"][1]["value"], "鈴木 2025年11月2日"); assert_eq!(v["results"][2]["whole"], true); assert_eq!(v["tidy"]["date"]["to"], "2026-03-14");
    }
}
