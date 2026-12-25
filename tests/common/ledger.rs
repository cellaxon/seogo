//! What writers were told, and whether the files, the audit log and the kept
//! conflicts say the same. It reads the files itself: a mistake of seogo's own
//! readers would not be seen otherwise.
#![allow(dead_code)]

use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    /// The write was answered: it has to be there, once.
    Yes,
    /// The answer was that nothing is written, now or later.
    No,
    /// No answer that says it: it may be there, once.
    Unknown,
}

/// One write, under one request number.
#[derive(Debug, Clone)]
pub struct Entry {
    pub request: String,
    pub tool: String,
    /// The title of the wiki page it is about.
    pub page: Option<String>,
    /// Words that only this write has.
    pub marker: String,
    /// How many lines of the registry it makes with them.
    pub lines: usize,
    pub said: Said,
    /// The answer, or the last error.
    pub answer: Value,
}

/// What is left to be found of a person's edit.
#[derive(Debug, Clone)]
pub struct Edit {
    pub path: String,
    pub marker: String,
}

#[derive(Debug, Default, Clone)]
pub struct Ledger {
    pub entries: Vec<Entry>,
    pub edits: Vec<Edit>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Counts {
    pub answered: usize,
    pub refused: usize,
    pub unknown: usize,
    pub edits: usize,
    /// Answered writes that were kept aside.
    pub aside: usize,
}

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        match e.file_type() {
            Ok(t) if t.is_dir() => walk(&e.path(), out),
            _ => out.push(e.path()),
        }
    }
}

/// All files of the workspace but its local state, as text.
pub fn files(root: &Path) -> BTreeMap<String, String> {
    let mut v = Vec::new();
    walk(root, &mut v);
    v.into_iter()
        .map(|p| (p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), p))
        // (a lock of another process cannot be read)
        .filter(|(rel, _)| ![".seogo/", ".git/", "inbox/", "memories/.locks/"].iter().any(|d| rel.starts_with(d)))
        .map(|(rel, p)| (rel, String::from_utf8_lossy(&std::fs::read(p).unwrap()).into_owned()))
        .collect()
}

/// The audit entries of writes that were not taken back.
fn audit(root: &Path, bad: &mut Vec<String>) -> Vec<Value> {
    let text = std::fs::read(root.join(".seogo/local/audit.jsonl")).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let mut out: Vec<Value> = Vec::new();
    for l in text.lines().filter(|l| !l.trim().is_empty()) {
        match serde_json::from_str::<Value>(l) {
            // everything of this transaction so far; its number is used again never
            Ok(v) if v["rolled_back"] == true => out.retain(|e| e["txn"] != v["txn"]),
            // (what a sync or a receive brought and put right is no write)
            Ok(v) if v["tool"].is_string() && v["tool"] != "sync" && v["tool"] != "receive" => out.push(v),
            Ok(_) => {}
            // cut by a kill while it was written: then the write was not made
            Err(_) if l.starts_with('{') && !l.ends_with('}') => {}
            Err(e) => bad.push(format!("audit line: {e}: {l}")),
        }
    }
    out
}

/// op -> all text that was kept of it
fn aside(root: &Path) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for d in std::fs::read_dir(root.join(".seogo/local/conflicts")).into_iter().flatten().flatten() {
        let mut v = Vec::new();
        walk(&d.path(), &mut v);
        let all: String = v.iter().map(|p| String::from_utf8_lossy(&std::fs::read(p).unwrap()).into_owned()).collect::<Vec<_>>().join("\n");
        let info: Value = std::fs::read_to_string(d.path().join("info.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        for w in info["writes"].as_array().into_iter().flatten() {
            out.insert(w["op"].as_str().unwrap_or_default().to_string(), all.clone());
        }
    }
    out
}

/// The first file a write was about, as the audit log names it.
fn audited_id<'a>(by_request: &HashMap<&str, Vec<&'a Value>>, request: &str) -> &'a str {
    by_request.get(request).and_then(|e| e.first()).and_then(|e| e["targets"][0].as_str()).unwrap_or("-")
}

fn sha(text: &str) -> String {
    seogo::txn::sha256(text.as_bytes())
}

/// Lines of the workspace's lists before the first write.
#[derive(Debug, Default, Clone, Copy)]
pub struct Before {
    pub people: usize,
    /// Pages of another PC that `seogo sync` brought, with a line in the log each
    /// ([`super::other_pc`]).
    pub others: usize,
    /// git may have written the files again, with other line ends.
    pub synced: bool,
}

/// Compare. Everything has to be saved, and no seogo may run.
pub fn check(root: &Path, before: Before, ledger: &Ledger) -> (Counts, Vec<String>) {
    let mut bad = Vec::new();
    let files = files(root);
    let audit = audit(root, &mut bad);
    let aside = aside(root);
    let count = |pre: &str, m: &str| -> usize { files.iter().filter(|(p, _)| p.starts_with(pre)).map(|(_, t)| t.matches(m).count()).sum() };
    let lines = |file: &str| -> Vec<&str> { files.get(file).map(|t| t.lines().filter(|l| !l.trim().is_empty()).collect()).unwrap_or_default() };
    let (people, resources) = (lines("people.jsonl"), lines("resources.jsonl"));
    let log: Vec<&str> = lines("wiki/log.md").into_iter().filter(|l| l.starts_with("- ")).collect();
    let mut by_request: HashMap<&str, Vec<&Value>> = HashMap::new();
    for e in &audit {
        by_request.entry(e["request_id"].as_str().unwrap_or_default()).or_default().push(e);
    }
    let mut counts = Counts { edits: ledger.edits.len(), ..Default::default() };

    for e in &ledger.entries {
        let m = e.marker.as_str();
        // how often its words are where this tool puts them
        let there = match e.tool.as_str() {
            t if t.starts_with("memory_") => count("memories/", m),
            // it leaves only its line in the log, which is looked at below
            "wiki_page_move" => by_request.get(e.request.as_str()).map_or(0, Vec::len),
            t if t.starts_with("wiki_") => {
                files.iter().filter(|(p, _)| p.starts_with("wiki/") && *p != "wiki/log.md" && *p != "wiki/index.md").map(|(_, t)| t.matches(m).count()).sum()
            }
            t if t.starts_with("node_") => people.iter().filter(|l| l.contains(m)).count(),
            t if t.starts_with("resource_") => {
                let n = resources.iter().filter(|l| l.contains(m)).count();
                if n % e.lines != 0 {
                    bad.push(format!("HALF of {t} {} ({m}): {n} lines of {}", e.request, e.lines));
                }
                n / e.lines
            }
            t => panic!("{t}"),
        };
        let audited = by_request.get(e.request.as_str()).map_or(0, Vec::len);
        let op = e.answer["op"].as_str().unwrap_or("-");
        let kept = aside.get(op);
        let what = format!("{} {} ({m})", e.tool, e.request);
        match e.said {
            Said::Yes => {
                counts.answered += 1;
                let want = if let Some(text) = kept {
                    counts.aside += 1;
                    if !text.contains(m) && e.tool != "wiki_page_move" {
                        bad.push(format!("LOST {what}: kept aside without its text"));
                    }
                    0
                } else {
                    1
                };
                match there {
                    n if n < want => bad.push(format!("LOST {what}: {} {}", e.answer, if audited > 0 { "though it is in the audit log" } else { "" })),
                    n if n > want => bad.push(format!("TWICE {what}: {n} times, {want} expected")),
                    _ => {}
                }
                // the files of an owner that gave way to this one
                if let Some(old) = e.answer["archived"].as_array() {
                    // (chosen twice, it takes the place of others twice)
                    let chosen = format!("\"{} was chosen\"", audited_id(&by_request, &e.request));
                    let behind = resources.iter().skip_while(|l| !l.contains(m)).skip(1).take_while(|l| l.contains(&chosen));
                    let ids: Vec<Value> = behind.map(|l| serde_json::from_str::<Value>(l).unwrap()["id"].take()).collect();
                    let expected = if want == 1 { old.as_slice() } else { &[] };
                    if ids != expected {
                        bad.push(format!("LINES {what}: {ids:?} archived, {expected:?} expected"));
                    }
                }
                if e.answer["registered"].as_u64().is_some_and(|n| n != e.lines as u64) {
                    bad.push(format!("HALF of {what}: {}", e.answer));
                }
                if audited != want {
                    bad.push(format!("AUDIT {what}: {audited} entries, {want} expected"));
                }
                let of_op = audit.iter().filter(|a| a["op"] == *op).count();
                if op != "-" && of_op != want {
                    bad.push(format!("AUDIT {what}: {of_op} entries of {op}, {want} expected"));
                }
            }
            Said::No => {
                counts.refused += 1;
                if there + audited > 0 {
                    bad.push(format!("REFUSED {what} is there {there} times, {audited} audit entries: {}", e.answer));
                }
            }
            Said::Unknown => {
                counts.unknown += 1;
                if there > 1 || audited > 1 || there != audited {
                    bad.push(format!("TWICE {what} without an answer: {there} times, {audited} audit entries"));
                }
            }
        }
    }
    let mut once = BTreeSet::new();
    for l in resources.iter().filter(|l| !once.insert(**l)) {
        bad.push(format!("TWICE a line of resources.jsonl: {l}"));
    }
    let known: BTreeSet<&str> = ledger.entries.iter().map(|e| e.request.as_str()).collect();
    for r in by_request.keys().filter(|r| !known.contains(*r)) {
        bad.push(format!("the audit log has a write nobody asked for: {r}"));
    }

    // each wiki write has its line in the log. Two of one kind to one page (and two moves
    // from one place, when the first was kept aside) have the same line: as many
    // as there are such writes in the audit log
    let mut of_line: BTreeMap<String, Vec<&Entry>> = BTreeMap::new();
    for e in &ledger.entries {
        let Some(page) = &e.page else { continue };
        let line = match e.tool.strip_prefix("wiki_page_").unwrap_or(&e.tool) {
            "move" => format!(" from `{}`", e.answer["from"].as_str().unwrap_or(&e.marker)),
            verb => format!(" {verb} [{page}]("),
        };
        of_line.entry(line).or_default().push(e);
    }
    for (line, writes) in of_line {
        let have = log.iter().filter(|l| l.contains(&line)).count();
        let made: Vec<&&Entry> = writes.iter().filter(|e| by_request.contains_key(e.request.as_str())).collect();
        let want: usize = made.iter().map(|e| by_request[e.request.as_str()].len()).sum();
        if have != want {
            let how = if have < want { "LOST" } else { "TWICE" };
            let of: Vec<&str> = made.iter().map(|e| e.request.as_str()).collect();
            bad.push(format!(
                "{how} the line of {} in wiki/log.md: \"{}\" is there {have} times, {want} expected ({})",
                writes[0].tool,
                line.trim(),
                of.join(", ")
            ));
        }
    }

    // what a person wrote stays, once
    for e in &ledger.edits {
        let n = files.values().map(|t| t.matches(&e.marker).count()).sum::<usize>();
        if n != 1 {
            bad.push(format!("PERSON {} in {}: {n} times", e.marker, e.path));
        }
    }

    // the lists have a line for each write and none more
    let of = |pre: &str| audit.iter().filter(|e| e["tool"].as_str().unwrap().starts_with(pre)).count();
    let by_hand = ledger.edits.iter().filter(|e| e.path == "people.jsonl").count();
    // one for each file it is about; those that gave way are looked at above
    let (gave_way, of_files) = resources.iter().partition::<Vec<&str>, _>(|l| l.contains(" was chosen\""));
    let named = |e: &Value| e["targets"].as_array().map_or(0, Vec::len);
    let files_named: usize = audit.iter().filter(|e| e["tool"].as_str().unwrap().starts_with("resource_")).map(named).sum();
    if gave_way.iter().any(|l| !l.contains("\"op\":\"archive\"") && !l.contains("\"op\": \"archive\"")) {
        bad.push("LINES resources.jsonl: one that is no archive gave way".into());
    }
    for (name, have, want) in [
        ("people.jsonl", people.len(), before.people + of("node_") + by_hand),
        ("resources.jsonl", of_files.len(), files_named),
        ("wiki/log.md", log.len(), of("wiki_") + before.others),
    ] {
        if have != want {
            bad.push(format!("LINES {name}: {have}, {want} expected"));
        }
    }
    for (name, list) in [("people.jsonl", &people), ("resources.jsonl", &resources)] {
        if list.iter().collect::<BTreeSet<_>>().len() != list.len() {
            bad.push(format!("LINES {name}: one is there twice"));
        }
        let mut ids = BTreeSet::new();
        for l in list.iter() {
            match serde_json::from_str::<Value>(l) {
                Ok(v) if ["hire", "register"].contains(&v["op"].as_str().unwrap_or_default()) => {
                    if !ids.insert(v["id"].to_string()) {
                        bad.push(format!("NUMBER {} is given twice in {name}", v["id"]));
                    }
                }
                Ok(_) => {}
                Err(e) => bad.push(format!("{name}: {e}: {l}")),
            }
        }
    }
    let mut given = BTreeSet::new();
    for e in ledger.entries.iter().filter(|e| e.said == Said::Yes && e.tool == "node_create") {
        if !given.insert(e.answer["id"].to_string()) {
            bad.push(format!("NUMBER {} was answered twice", e.answer["id"]));
        }
    }

    // one page of a title, and one line of it in the index
    let mut titles: BTreeMap<&str, usize> = BTreeMap::new();
    for (p, t) in files.iter().filter(|(p, _)| p.starts_with("wiki/pages/")) {
        if let Some(h) = t.lines().find_map(|l| l.strip_prefix("# ")) {
            *titles.entry(h).or_default() += 1;
            if h.starts_with("Page ") {
                let n = lines("wiki/index.md").iter().filter(|l| l.contains(&format!("[{h}]"))).count();
                if n != 1 {
                    bad.push(format!("INDEX: {h} ({p}) is there {n} times"));
                }
            }
        }
    }
    bad.extend(titles.iter().filter(|(_, n)| **n > 1).map(|(t, n)| format!("TWICE page {t}: {n} files")));

    // a file is what the last write of it left, unless a person changed it
    let mut last: BTreeMap<&str, &Value> = BTreeMap::new();
    for f in audit.iter().flat_map(|e| e["files"].as_array().into_iter().flatten()) {
        last.insert(f["path"].as_str().unwrap_or_default(), &f["after"]);
    }
    let theirs: BTreeSet<&str> = ledger.edits.iter().map(|e| e.path.as_str()).collect();
    for (p, after) in last {
        let now = files.get(p).map(|t| sha(t));
        if !before.synced && now.as_deref() != after.as_str() && !theirs.contains(p) && p != "wiki/index.md" {
            bad.push(format!("FILE {p} is not what the last write left"));
        }
    }

    // nothing half done
    for (p, _) in files.iter().filter(|(p, _)| p.contains(".tmp") || p.contains(".seogo-")) {
        bad.push(format!("LEFT {p}"));
    }
    for d in std::fs::read_dir(root.join(".seogo/local/txn")).into_iter().flatten().flatten() {
        if d.file_name() != "accept-log" {
            bad.push(format!("LEFT {}", d.path().display()));
        }
    }
    (counts, bad)
}

impl Ledger {
    pub fn save(&self, file: &Path) {
        let e = |e: &Entry| json!({"request": e.request, "tool": e.tool, "page": e.page, "marker": e.marker, "lines": e.lines, "said": format!("{:?}", e.said), "answer": e.answer});
        let p = |e: &Edit| json!({"path": e.path, "marker": e.marker});
        let all: Vec<String> = self.entries.iter().map(e).chain(self.edits.iter().map(p)).map(|v| v.to_string()).collect();
        std::fs::write(file, all.join("\n")).unwrap();
    }
}
