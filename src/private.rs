//! Private memory: the entries of an owner whose record in `seogo.toml` says
//! `memory = "private"` stay on this PC.
//!
//! ```toml
//! records = [
//!   { id = "user", name = "The user" },
//!   { id = "user-private", name = "The user, private", memory = "private" },
//! ]
//! ```
//!
//! It is a field of a record and no key of the settings: a seogo that does not
//! know it goes on reading them. The entries are where all others are
//! (`memories/<owner>/`, or the database), and git is kept away from them twice:
//! by seogo itself (its commits, messages and pushes, and the committed copy of a
//! database), and by ignore rules, which also hold for `git add -A` and for an
//! older seogo ([`Fence`]).
//!
//! It is not a secret store: every program on this PC can read the files.

use crate::config::{Config, SourceDef};
use crate::files::fold;
use crate::memory::{MemoryItem, MemoryService};
use crate::store::{Snapshot, Workspace};
use crate::{git, txn, util};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The field of a record that says it.
pub(crate) const FIELD: &str = "memory";

/// What a private entry is called where its text is not shown.
pub(crate) const LABEL: &str = "private memory";

/// How many files a text names.
const NAMED: usize = 3;

/// How private memory gets out of git. In two commits, another PC would get the one
/// without the other: its sync goes back, and it commits new entries of that owner.
const TAKE_OUT: &str = "`git rm --cached <file>` takes a file out of git and keeps it on this computer. Commit that together with the change of seogo.toml that says `memory = \"private\"`, in one commit: with only one of the two, the sync of another computer fails or its new entries go into git. Let the other computers sync before, and get the commit with `seogo sync` there: a plain `git pull` deletes the files";

const GIT_LIMIT: std::time::Duration = std::time::Duration::from_secs(20);

/// (also in capitals: what is meant to be private must not be public by a slip)
fn says_so(v: Option<&Value>) -> bool {
    v.and_then(Value::as_str).is_some_and(|s| s.trim().eq_ignore_ascii_case("private"))
}

/// The private owners, by the settings alone: they hold too when the workspace
/// cannot be loaded.
pub(crate) fn owners(cfg: &Config) -> Vec<String> {
    let Some(m) = &cfg.memory else { return Vec::new() };
    let mut out = Vec::new();
    for t in cfg.types.iter().filter(|t| m.owner_types.contains(&t.name)) {
        for s in &t.sources {
            let SourceDef::Inline { key, records } = s else { continue };
            let private = records.iter().filter_map(Value::as_object).filter(|r| says_so(r.get(FIELD)));
            out.extend(private.filter_map(|r| crate::graph::record_key(r, key)));
        }
    }
    out
}

pub(crate) fn is_owner(owners: &[String], id: &str) -> bool {
    owners.iter().any(|o| fold(o) == fold(id))
}

/// Whether a search or a list over nodes leaves this one out: a private entry whose
/// owner the filter does not name.
pub(crate) fn hidden(cfg: &Config, owners: &[String], f: &crate::filter::Filter, n: &crate::graph::Node) -> bool {
    let owner = || n.get_str("owner");
    cfg.memory.as_ref().is_some_and(|m| m.node_type == n.ty) && is_owner(owners, &owner()) && !f.names("owner", &owner())
}

/// What an answer says when it left private entries out.
pub(crate) fn left_out_note(owners: &[String]) -> String {
    format!("private memory is left out here: memory_search or memory_list with id = {} reads it", owners.join(" or "))
}

/// The folder with a folder of entry files for each owner: the store itself, or
/// the committed copy of a database.
pub(crate) fn base(cfg: &Config) -> Option<String> {
    let m = cfg.memory.as_ref()?;
    let dir = m.export_dir().unwrap_or_else(|| m.path.replace('\\', "/"));
    Some(dir.trim_start_matches("./").trim_end_matches('/').to_string())
}

/// Whether this workspace-relative path holds private memory: a file in the folder
/// of a private owner, or the owner's single file of the earlier layout.
pub(crate) fn has(cfg: &Config, rel: &str) -> bool {
    places(cfg).iter().any(|p| below(p, rel))
}

/// The folders of the private owners.
pub(crate) fn places(cfg: &Config) -> Vec<String> {
    let Some(base) = base(cfg) else { return Vec::new() };
    owners(cfg).iter().map(|o| format!("{base}/{o}")).collect()
}

/// See [`has`], for one of [`places`].
pub(crate) fn below(place: &str, rel: &str) -> bool {
    fold(rel).strip_prefix(&fold(place)).is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || rest == ".md")
}

/// Whether a file of the workspace is what a store of memories left that is not in use any more, and
/// has something private: an entry of a private owner by its path or by what it says (`head`, the
/// beginning of it), a database of memories, or what lies beside one. It may be a copy with any name.
/// A folder with the name of an owner may as well have somebody's own texts: by its path alone only a
/// file that is named by a number is an entry.
pub(crate) fn in_older_store(owners: &[String], rel: &str, head: &[u8]) -> bool {
    if owners.is_empty() || crate::files::media(rel).is_some() {
        return false;
    }
    let of_owner = |part: &str| owners.iter().any(|o| fold(part).strip_prefix(&fold(o)).is_some_and(|rest| rest.is_empty() || rest.starts_with('.')));
    let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel));
    let name = fold(name);
    // what SQLite keeps beside a database, by the name of the database or by its own first bytes
    let beside = ["-wal", "-journal", "-shm"].iter().filter_map(|end| name.strip_suffix(end)).any(|db| db.contains(".db") || db.contains(".sqlite"));
    let log = [&b"\x37\x7f\x06\x82"[..], b"\x37\x7f\x06\x83", b"\xd9\xd5\x05\xf9\x20\xa1\x63\xd7"].iter().any(|magic| head.starts_with(magic));
    if in_locks(rel) || (number_at(name.trim_start_matches('.')) && dir.split('/').any(of_owner)) {
        return true;
    }
    if beside || log || name.ends_with(crate::memory::sqlite_mem::DAMAGED) {
        return true;
    }
    if head.starts_with(b"SQLite format 3\0") {
        return head.windows(10).any(|w| w == b" memories(");
    }
    let text = String::from_utf8_lossy(&head[..head.len().min(4096)]);
    let mut lines = text.trim_start_matches('\u{feff}').lines().map(str::trim_end);
    match lines.next() {
        Some("---") => {
            let front: Vec<&str> = lines.take_while(|l| *l != "---").collect();
            let value = |k: &str| front.iter().find_map(|l| l.strip_prefix(k)?.strip_prefix(':')).map(|v| v.trim().trim_matches('"'));
            let owner = value("owner").map(|v| v.rsplit(':').next().unwrap_or(v));
            value("format").is_some_and(|f| f.starts_with("seogo-memory/")) && owner.is_none_or(|o| is_owner(owners, o))
        }
        // (the earlier layout: one file for each owner)
        Some(l) => l.strip_prefix("# ").is_some_and(|o| is_owner(owners, o)) && String::from_utf8_lossy(head).contains("<!-- seogo "),
        None => false,
    }
}

/// Whether it lies in a folder where a store keeps what only seogo needs.
pub(crate) fn in_locks(rel: &str) -> bool {
    rel.split('/').any(|p| p == ".locks")
}

/// Whether a text begins with the number of a memory: 26 characters, or `m<day>-<16 digits>` of one
/// that `seogo migrate` took out of an earlier layout.
fn number_at(t: &str) -> bool {
    let b = t.as_bytes();
    let all = |from: usize, to: usize, of: fn(&u8) -> bool| b.get(from..to).is_some_and(|part| part.iter().all(of));
    t.get(..26).is_some_and(|n| util::is_ulid(&n.to_ascii_uppercase()))
        || (matches!(b.first(), Some(b'm' | b'M')) && all(1, 9, u8::is_ascii_digit) && b.get(9) == Some(&b'-') && all(10, 26, u8::is_ascii_hexdigit))
}

/// Whether the number of a memory is somewhere in a path: an answer does not repeat it.
pub(crate) fn has_number(rel: &str) -> bool {
    rel.char_indices().any(|(i, _)| number_at(&rel[i..]))
}

/// What tells that a text is about something private: the names of the private
/// owners and of their files. For a report that is posted where others read it.
pub(crate) struct Names {
    /// Of letters and digits alone.
    words: HashSet<String>,
    others: Vec<String>,
}

/// Stands in a report for a text that is left out of it.
pub(crate) const LEFT_OUT: &str = "(private)";

impl Names {
    /// None: this folder has no private owner.
    pub(crate) fn of(root: &Path, cfg: &Config) -> Option<Names> {
        let owners = owners(cfg);
        if owners.is_empty() {
            return None;
        }
        let mut names = Names { words: HashSet::new(), others: Vec::new() };
        for t in &cfg.types {
            for s in &t.sources {
                let SourceDef::Inline { key, records } = s else { continue };
                for r in records.iter().filter_map(Value::as_object).filter(|r| says_so(r.get(FIELD))) {
                    names.add(&crate::graph::record_key(r, key).unwrap_or_default());
                    names.add(r.get("name").and_then(Value::as_str).unwrap_or_default());
                }
            }
        }
        // (a person may have named a file there)
        for place in places(cfg) {
            for e in std::fs::read_dir(root.join(place)).into_iter().flatten().flatten() {
                let file = e.file_name().to_string_lossy().to_string();
                let stem = file.rsplit_once('.').map_or(file.as_str(), |(s, _)| s);
                names.add(if stem.chars().count() < 3 { &file } else { stem });
            }
        }
        Some(names)
    }

    pub(crate) fn add(&mut self, name: &str) {
        let name = Self::plain(name);
        if name.is_empty() {
            return;
        }
        // git writes such a name with the numbers of its bytes
        if !name.is_ascii() {
            self.others.push(name.bytes().map(|b| if b.is_ascii() { (b as char).to_string() } else { format!("\\{b:03o}") }).collect());
        }
        if name.chars().all(char::is_alphanumeric) {
            self.words.insert(name);
        } else {
            self.others.push(name);
        }
    }

    fn plain(s: &str) -> String {
        util::nfc(s.trim()).to_lowercase()
    }

    /// Whether one of them is in the text as a word of its own.
    pub(crate) fn in_text(&self, text: &str) -> bool {
        let text = Self::plain(text);
        let end = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
        text.split(|c: char| !c.is_alphanumeric()).any(|w| self.words.contains(w))
            || self
                .others
                .iter()
                .any(|n| text.match_indices(n.as_str()).any(|(i, _)| end(text[..i].chars().next_back()) && end(text[i + n.len()..].chars().next())))
    }

    /// Whether a long error was cut in the middle of one ([`crate::runs`] keeps the beginning).
    fn cut(&self, text: &str) -> bool {
        let Some(text) = text.strip_suffix("...").filter(|t| t.len() > 500) else { return false };
        let text = Self::plain(text);
        let last = text.rsplit(['/', '\\', ' ', '`', '"', '\'']).next().unwrap_or_default();
        !last.is_empty() && self.words.iter().chain(&self.others).any(|n| n.starts_with(last))
    }

    /// Leave out every text of `v` that names one. What a program reads (a code, a
    /// time) is none: a file may be called `check.md` or `2026.md`.
    pub(crate) fn leave_out(&self, v: &mut Value) {
        match v {
            Value::String(s) if util::rfc3339_secs(s).is_none() && (self.in_text(s) || self.cut(s)) => *s = LEFT_OUT.into(),
            Value::Array(a) => a.iter_mut().for_each(|v| self.leave_out(v)),
            Value::Object(o) => o.iter_mut().filter(|(k, _)| !["code", "what", "why", "state"].contains(&k.as_str())).for_each(|(_, v)| self.leave_out(v)),
            _ => {}
        }
    }
}

/// The lines for `.gitignore`.
pub(crate) fn ignore_lines(cfg: &Config) -> Vec<String> {
    let plain = |p: &str| p.chars().flat_map(|c| matches!(c, '*' | '?' | '[' | '\\').then_some('\\').into_iter().chain([c])).collect::<String>();
    places(cfg).iter().flat_map(|p| [format!("/{}/", plain(p)), format!("/{}.md", plain(p))]).collect()
}

/// What keeps the entries of private owners out of git on disk.
#[derive(Clone)]
pub(crate) struct Fence {
    root: PathBuf,
    owners: Vec<String>,
    base: String,
    /// The database, when the entries are in one.
    database: Option<String>,
}

impl Fence {
    /// None: there is no private owner.
    pub fn of(root: &Path, cfg: &Config) -> Option<Fence> {
        let owners = owners(cfg);
        let database = cfg.memory.as_ref().filter(|m| m.backend == "sqlite").map(|m| m.path.replace('\\', "/"));
        (!owners.is_empty()).then_some(Fence { root: root.to_path_buf(), owners, base: base(cfg)?, database })
    }

    /// For a store that is not (yet) the one of the settings.
    pub fn at(root: &Path, cfg: &Config, kind: &str, store: &Path) -> Option<Fence> {
        let owners = owners(cfg);
        // outside the workspace nothing goes into its git
        let store = std::path::absolute(store).ok()?;
        let rel = [root.to_path_buf(), PathBuf::from(util::display_path(root))]
            .iter()
            .find_map(|r| Some(util::rel(r, store.strip_prefix(r).ok().map(|x| r.join(x))?.as_path())))?;
        let database = (kind == "sqlite").then(|| rel.clone());
        let base = if kind == "sqlite" { crate::memory::export::dir_of(&rel) } else { rel };
        (!owners.is_empty()).then_some(Fence { root: root.to_path_buf(), owners, base, database })
    }

    pub fn has(&self, owner: &str) -> bool {
        is_owner(&self.owners, owner)
    }

    fn locks(&self) -> PathBuf {
        match &self.database {
            Some(d) => crate::memory::sqlite_mem::state_dir(&self.root.join(d)),
            None => self.root.join(&self.base).join(".locks"),
        }
    }

    /// Ids of this store that were deleted for good.
    pub fn gone(&self) -> Result<HashSet<String>, String> {
        gone(&self.locks())
    }

    /// The entries come from another store, in which these were deleted for good: here too, or an
    /// old copy could bring them back.
    pub fn take_gone(&self, ids: &HashSet<String>) -> Result<(), String> {
        if ids.is_empty() { Ok(()) } else { note_gone(&self.locks(), &ids.iter().cloned().collect::<Vec<_>>()) }
    }

    /// Put a `.gitignore` of `*` into the folder of `owner`. git reads it whatever
    /// the one of the workspace says, and it hides itself too.
    fn close(&self, owner: &str) -> Result<(), String> {
        let dir = txn::safe_path(&self.root, &format!("{}/{owner}", self.base))?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", util::display_path(&dir)))?;
        let file = dir.join(".gitignore");
        if std::fs::symlink_metadata(&file).is_ok_and(|m| !m.is_file()) {
            return Err(format!("{} is not a plain file", util::display_path(&file)));
        }
        // a line of a person may take the rule back
        let good = |t: String| t.lines().any(|l| l.trim_end() == "*") && !t.lines().any(|l| l.starts_with('!'));
        if !std::fs::read_to_string(&file).is_ok_and(good) {
            util::replace_file(&file, b"*\n")?;
        }
        Ok(())
    }

    /// Make the rule again in every folder there is.
    pub fn close_all(&self) -> Result<(), String> {
        let mut there = self.owners.iter().filter(|o| self.root.join(&self.base).join(o).is_dir());
        there.try_for_each(|o| self.close(o))
    }

    /// Before entries of `owner` are written: put the rule in place and ask git
    /// whether it holds for the files with these ids. When it does not, or git cannot
    /// say, nothing is written. For other owners it does nothing.
    pub fn before_write<'a>(&self, owner: &str, ids: impl Iterator<Item = &'a str>) -> Result<(), String> {
        if !self.has(owner) {
            return Ok(());
        }
        let ids: Vec<&str> = ids.collect();
        let gone = gone(&self.locks()).map_err(|e| format!("nothing was written: {e}"))?;
        if let Some(id) = ids.iter().find(|i| gone.contains(**i)) {
            return Err(format!("nothing was written: memory {id} was deleted for good"));
        }
        self.close(owner).map_err(|e| format!("nothing was written: this is private memory, and its folder cannot be kept out of git: {e}"))?;
        // (nor is there anything that could take it in)
        if !self.root.ancestors().any(|d| d.join(".git").exists()) {
            return Ok(());
        }
        let mut files: Vec<String> = ids.iter().map(|id| format!("{}/{owner}/{id}.md", self.base)).collect();
        files.extend(self.database.clone());
        let open =
            not_ignored(&self.root, &files).map_err(|e| format!("nothing was written: git cannot say whether this private memory stays out of it: {e}"))?;
        if open.is_empty() {
            return Ok(());
        }
        Err(format!(
            "nothing was written: this is private memory, and git would take {} in (it has it already, or a rule in .gitignore lets it in; `git check-ignore -v <file>` and `git ls-files` show which). {TAKE_OUT}",
            some(&open)
        ))
    }
}

/// Those of `files` that `git add -A` or `git commit -a` would take: no rule
/// excludes them, or git has them already.
pub(crate) fn not_ignored(root: &Path, files: &[String]) -> Result<Vec<String>, String> {
    let out = git::git_output(root, &["check-ignore", "-z", "--stdin"], &[], Some(files.join("\0").as_bytes()), GIT_LIMIT).map_err(|e| e.to_string())?;
    // 1: none of them
    if !matches!(out.code, Some(0 | 1)) {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let ignored: std::collections::HashSet<&str> = text.split('\0').collect();
    Ok(files.iter().filter(|f| !ignored.contains(f.as_str())).cloned().collect())
}

/// How long a private entry waits for the disk. It is in no log that would have it until
/// then, so it is not answered before it is in its place. Programs wait for an answer for a
/// minute or more.
const PATIENT: Duration = Duration::from_secs(30);

/// Before a private entry is written past the writes that are answered first: those
/// from before its owner was private may still wait for the same files. They are saved
/// before all others, and the lock is this thread's when they are: a server that saves
/// much else on a slow disk has it nearly all the time. The caller does not have the
/// writer lock yet; who saves them needs it.
pub(crate) fn settle(ws: &Workspace, svc: &MemoryService, owner: &str) -> Result<Option<crate::writer::Held>, String> {
    let Some(s) = ws.saver().filter(|_| is_owner(&svc.private, owner)) else { return Ok(None) };
    let place = format!("{}/{owner}", util::rel(&ws.root, svc.backend.location()));
    crate::accept::reading(PATIENT, |until| {
        let until = until.unwrap_or_else(|| Instant::now() + PATIENT);
        s.save_first(ws, |p| below(&place, p), until).map_err(|why| {
            crate::accept::not_accepted(&format!("older answered writes to this private memory could not be saved within {} s ({why})", PATIENT.as_secs()))
        })?;
        let held = crate::writer::hold(&ws.root, until.saturating_duration_since(Instant::now()));
        Ok(Some(held.map_err(|e| crate::accept::not_accepted(&e.text))?))
    })
}

/// Bring the rules in the `.gitignore` of the workspace up to date. The caller has
/// the writer lock. The change is noted like one of a write, so `seogo commit`
/// takes it: left out it would stop the next sync. A failure is only told, for the
/// folder has a rule of its own.
pub(crate) fn rules_in_place(ws: &Workspace, cfg: &Config) -> Option<String> {
    const FILE: &str = ".gitignore";
    if !ws.root.ancestors().any(|d| d.join(".git").exists()) {
        return None;
    }
    let put = || -> Result<(), String> {
        let before = std::fs::read(ws.root.join(FILE)).ok();
        let Some((_, new)) = crate::setup::ensure_blocks_in(ws, &[FILE.to_string()])?.pop() else { return Ok(()) };
        let file = txn::audit_file(FILE, before.as_deref(), Some(new.as_bytes()));
        let entry = json!({"time": util::now_rfc3339(), "actor": "seogo", "room": "", "tool": "gitignore", "targets": [FILE], "files": [file]});
        txn::append_audit(&ws.root, &cfg.write.audit_log, &entry)
    };
    put().err().map(|e| format!("the rule for private memory could not be put into {FILE} ({e}); the folder has its own, and seogo commits none of it"))
}

fn some(files: &[String]) -> String {
    let more = if files.len() > NAMED { format!(" and {} more", files.len() - NAMED) } else { String::new() };
    format!("{}{more}", files[..files.len().min(NAMED)].join(", "))
}

/// Private memory that git has: in its index.
fn in_index(root: &Path, cfg: &Config) -> Result<Vec<String>, String> {
    let Some(base) = base(cfg).filter(|_| !owners(cfg).is_empty()) else { return Ok(Vec::new()) };
    let mut v = git::git_names(root, &["--literal-pathspecs", "ls-files", "-z", "--", &base])?;
    v.retain(|p| has(cfg, p));
    Ok(v)
}

/// Why `commit` must not be pushed onto `up`: it has private memory, or one of the
/// commits before it that are not there yet does. (A database is looked at as well.)
pub(crate) fn holds_push(root: &Path, cfg: &Config, up: &str, commit: &str) -> Result<Option<String>, String> {
    let Some(base) = base(cfg).filter(|_| !owners(cfg).is_empty()) else { return Ok(None) };
    let database = cfg.memory.as_ref().filter(|m| m.backend == "sqlite").map(|m| m.path.replace('\\', "/"));
    let look: Vec<&str> = [Some(base.as_str()), database.as_deref()].into_iter().flatten().collect();
    let mine = |v: Vec<String>| -> Vec<String> { v.into_iter().filter(|p| has(cfg, p) || database.as_ref().is_some_and(|d| fold(d) == fold(p))).collect() };
    let now = mine(git::git_names(root, &[&["--literal-pathspecs", "ls-tree", "-r", "-z", "--name-only", commit, "--"], &look[..]].concat())?);
    if !now.is_empty() {
        return Ok(Some(format!("private memory is in git: {}. {TAKE_OUT}. Commits that were pushed before still have it", some(&now))));
    }
    let range = format!("{up}..{commit}");
    let args = ["--literal-pathspecs", "log", "--format=", "--name-only", "-z", "-m", "--no-renames", "--diff-filter=d", "--relative", &range, "--"];
    let mut then = mine(git::git_names(root, &[&args[..], &look[..]].concat())?.iter().map(|p| p.trim_start_matches('\n').to_string()).collect());
    then.sort();
    then.dedup();
    Ok((!then.is_empty()).then(|| {
        format!(
            "a commit that is not pushed yet has private memory: {}. It was taken out later, but the older commit would be pushed too. Make the commits anew without it: `git reset --soft {up}`, then commit again",
            some(&then)
        )
    }))
}

/// For `check` and doctor: (errors, warnings).
pub(crate) fn problems(s: &Snapshot, ws: &Workspace) -> (Vec<String>, Vec<String>) {
    let (cfg, mut errors, mut warnings) = (&s.cfg, Vec::new(), Vec::new());
    let known = owners(cfg);
    for n in s.graph.nodes.iter() {
        match n.fields.get(FIELD) {
            v if says_so(v) && !known.contains(&n.id) => errors.push(format!(
                "{} {}: memory = \"private\" has no effect there. It works for a record in seogo.toml (`records = [...]`) of a type in memory.owner_types; until then nothing is written to its memory",
                n.ty, n.id
            )),
            Some(Value::String(v)) if !says_so(n.fields.get(FIELD)) && cfg.memory.as_ref().is_some_and(|m| m.owner_types.contains(&n.ty)) => {
                warnings.push(format!("{} {}: memory = {v:?} says nothing to seogo; \"private\" keeps its memory out of git", n.ty, n.id))
            }
            _ => {}
        }
    }
    if !known.is_empty() && git::git(&ws.root, &["rev-parse", "--git-dir"]).is_ok() {
        match in_index(&ws.root, cfg) {
            Ok(v) if v.is_empty() => {}
            Ok(v) => errors.push(format!(
                "{} file(s) with private memory are in git: {}. {TAKE_OUT}. Commits that were pushed before still have it",
                v.len(),
                some(&v)
            )),
            Err(e) => warnings.push(format!("whether private memory is in git cannot be told: {e}")),
        }
        warnings.extend(open_places(&ws.root, cfg));
    }
    warnings.extend(still_closed(&ws.root, cfg));
    (errors, warnings)
}

/// A warning for owners that are not private any more, whose folder still has the
/// rule that keeps it out of git: their entries look as if they had a copy there.
fn still_closed(root: &Path, cfg: &Config) -> Option<String> {
    let base = base(cfg)?;
    let private = owners(cfg);
    let closed = |d: &Path| std::fs::read_to_string(d.join(".gitignore")).is_ok_and(|t| t.lines().any(|l| l.trim_end() == "*"));
    let folders = std::fs::read_dir(root.join(&base)).ok()?.flatten().filter(|e| closed(&e.path()));
    let mut names: Vec<String> = folders.filter_map(|e| e.file_name().into_string().ok()).filter(|n| !n.starts_with('.') && !is_owner(&private, n)).collect();
    names.sort();
    let files: Vec<String> = names.iter().map(|n| format!("{base}/{n}/.gitignore")).collect();
    (!files.is_empty()).then(|| {
        format!(
            "{} keeps memory out of git, but its owner is not private (any more), so other computers and git do not get these entries. To have them in git, delete the file; to keep them here, say memory = \"private\" in the record of the owner",
            some(&files)
        )
    })
}

/// For doctor: other PCs share this folder, and here is no private memory. git does
/// not bring it.
pub(crate) fn not_here(ws: &Workspace, cfg: &Config) -> Option<String> {
    let private = owners(cfg);
    let own = crate::pcs::own(&ws.root);
    if private.is_empty() || !crate::pcs::all(&ws.root).iter().any(|p| Some(&p.id) != own.as_ref()) {
        return None;
    }
    let items = ws.memory().ok()??.backend.all().ok()?;
    if items.iter().any(|m| is_owner(&private, &m.owner)) {
        return None;
    }
    let store = cfg.memory.as_ref().map(|m| format!("{}:{}", m.backend, m.path))?;
    Some(format!(
        "there is none on this computer, and git does not bring it. If another computer has some: run `seogo export --private-only --to markdown:<folder>` there, carry the folder here, and run `seogo migrate --from markdown:<folder> --to {store} --merge`"
    ))
}

/// A warning for folders with private memory that no rule excludes.
pub(crate) fn open_places(root: &Path, cfg: &Config) -> Option<String> {
    let there: Vec<String> = places(cfg).into_iter().filter(|p| root.join(p).is_dir()).map(|p| format!("{p}/x.md")).collect();
    if there.is_empty() {
        return None;
    }
    match not_ignored(root, &there) {
        Ok(open) if open.is_empty() => None,
        Ok(open) => Some(format!(
            "no rule keeps private memory out of git: {}. `seogo commit` leaves it out, `git add -A` would not; the next `seogo commit` or private entry makes the rule again",
            open.iter().map(|f| f.trim_end_matches("x.md")).collect::<Vec<_>>().join(", ")
        )),
        Err(e) => Some(format!("whether git ignores private memory cannot be told: {e}")),
    }
}

/// Refuse a write to an owner that is meant to be private and is not.
pub(crate) fn refuse_unkept(cfg: &Config, n: &crate::graph::Node) -> Result<(), String> {
    if says_so(n.fields.get(FIELD)) && !is_owner(&owners(cfg), &n.id) {
        return Err(format!(
            "nothing was written: {} says memory = \"private\", but that works only for a record in seogo.toml (`records = [...]`), so its memory would go into git",
            n.id
        ));
    }
    Ok(())
}

// ------------------------------------------------------------- deleting for good

/// Ids of entries that were deleted for good, one in a line, in the lock folder of
/// the store. A copy of such an entry (the mirror, a database of a server that still
/// runs, an import) must not bring it back. It has no text.
const GONE: &str = "purged";

/// What a person has to know of entries that only another store has in its list.
pub(crate) const STILL_HERE: &str = "these were deleted for good on another computer and are still here; memory_forget with purge deletes them here too";

/// [`gone`] of the store at `store`.
pub(crate) fn gone_in(kind: &str, store: &Path) -> Result<HashSet<String>, String> {
    gone(&if kind == "sqlite" { crate::memory::sqlite_mem::state_dir(store) } else { store.join(".locks") })
}

/// Add to the list of the store at `store`.
pub(crate) fn add_gone(kind: &str, store: &Path, ids: &[String]) -> Result<(), String> {
    if ids.is_empty() {
        return Ok(());
    }
    note_gone(&if kind == "sqlite" { crate::memory::sqlite_mem::state_dir(store) } else { store.join(".locks") }, ids)
}

/// Where this PC has the numbers of all its folders. A folder may be moved or gone, and a backup of
/// it is still there.
fn of_this_pc() -> PathBuf {
    crate::server::state_dir().join("backup")
}

/// What was deleted for good on this PC, in whatever folder.
pub(crate) fn gone_here() -> Result<HashSet<String>, String> {
    gone(&of_this_pc())
}

/// Remember them for this PC too. The deletion does not wait for it.
fn note_here(ids: &[String], notes: &mut Vec<String>) {
    let dir = of_this_pc();
    let done = txn::lock_file(&dir.join("purged.lock"), txn::LOCK_TIMEOUT).map_err(|e| e.to_string()).and_then(|_lock| note_gone(&dir, ids));
    if let Err(e) = done {
        notes.push(format!(
            "this computer could not write down the number for its other folders ({e}): an older backup could bring it back into another folder"
        ));
    }
}

/// Only a list that is not there is empty. Of a damaged one the lines count that can be read:
/// else nothing private could be written until somebody repairs it. One that another program
/// has open is tried again for a moment.
pub(crate) fn gone(locks: &Path) -> Result<HashSet<String>, String> {
    let file = locks.join(GONE);
    let mut tries = 0;
    let bytes = loop {
        match std::fs::read(&file) {
            Ok(b) => break b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
            Err(_) if tries < 10 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(e) => return Err(format!("the list of what was deleted for good cannot be read ({}: {e}); try again", util::display_path(&file))),
        }
    };
    Ok(String::from_utf8_lossy(&bytes).lines().filter(|l| !l.is_empty()).map(String::from).collect())
}

fn note_gone(locks: &Path, ids: &[String]) -> Result<(), String> {
    crate::memory::lock_dir(locks)?;
    let mut all: Vec<String> = gone(locks)?.into_iter().collect();
    let new: Vec<&String> = ids.iter().filter(|i| !all.contains(i)).collect();
    if new.is_empty() {
        return Ok(());
    }
    all.extend(new.into_iter().cloned());
    all.sort();
    let file = locks.join(GONE);
    util::replace_file(&file, format!("{}\n", all.join("\n")).as_bytes())?;
    // or a power failure keeps the deletion and not the note
    txn::sync_name(&file)
}

/// The entries that hold an older text of `id`, and versions that were set aside:
/// from before its owner was private an update made a new entry each time.
fn family(all: &[MemoryItem], id: &str) -> Vec<MemoryItem> {
    let Some(first) = all.iter().find(|m| m.id == id) else { return Vec::new() };
    let mut out = vec![first.clone()];
    let mut at = 0;
    while at < out.len() {
        let m = out[at].clone();
        let from = ["update-of:", "undo-of:", "conflict-of:"].iter().find_map(|p| m.source.strip_prefix(p));
        let aside = format!("conflict-of:{}", m.id);
        let more = all.iter().filter(|x| x.owner == m.owner && (from == Some(&x.id) || x.source == aside));
        for x in more {
            if !out.iter().any(|o| o.id == x.id) {
                out.push(x.clone());
            }
        }
        at += 1;
    }
    out
}

/// What a deletion cannot reach.
const NOT_REACHED: &str =
    "seogo does not delete what is not its own: the chat in which it was said, other backups of this folder, and copies on other computers";

/// `memory_forget` with `purge`: delete an entry of a private owner, its older texts
/// and every copy seogo made. Without the right code it only says what would go.
pub(crate) fn purge(ws: &Workspace, id: &str, dry_run: bool, confirm: Option<&str>, caller: Option<&crate::perms::Caller>) -> Result<Value, String> {
    let cfg = ws.config()?;
    let waits = crate::swap::go_on(&ws.root, std::time::Duration::ZERO);
    if !dry_run {
        // texts that wait to be changed would come back
        crate::rename::go_on(ws)?;
    }
    let svc = ws.memory()?.ok_or("no [memory] store configured")?;
    if svc.read_only {
        return Err("memory store is read-only (set memory.read_only = false to allow writes)".into());
    }
    let mut first = None;
    if !dry_run && let Some(m) = svc.backend.get(id)? {
        first = settle(ws, &svc, &m.owner)?;
    }
    let _first = first;
    let alone = crate::accept::alone(ws);
    let _writer = if dry_run { None } else { Some(crate::accept::writer(ws, alone)?) };
    let locks = svc.locks();
    let known = gone(&locks)?;
    let items = family(&svc.backend.all()?, id);
    let Some(first) = items.first() else {
        if dry_run || !known.contains(id) {
            // "not found" would be read as "deleted"
            return Err(match waits {
                Some(w) => format!("memory {id} is not in the folder now, and was not deleted: {w}. Then call again"),
                None => format!("memory {id} not found"),
            });
        }
        // a run before this one may not have come to the end
        crate::accept::begin()?;
        let (left, mut notes) = clean(ws, &cfg, &svc, &svc.private, &[id.to_string()], &[]);
        note_here(&[id.to_string()], &mut notes);
        return Ok(answer(json!({"purged": [], "already": id}), left, notes));
    };
    if !is_owner(&svc.private, &first.owner) {
        return Err(format!(
            "memory {id} belongs to {}, whose memory is in git, and git keeps what it had: only entries of a private owner can be deleted for good. Without `purge` it is archived",
            first.owner
        ));
    }
    let ids: Vec<String> = items.iter().map(|m| m.id.clone()).collect();
    let state: Vec<String> = items.iter().map(MemoryItem::digest).collect();
    let code = txn::sha256(json!(["purge", util::display_path(&ws.root), ids, state]).to_string().as_bytes())[..12].to_string();
    if dry_run || confirm != Some(code.as_str()) {
        let what = json!({"owner": first.owner, "id": id, "date": first.date, "entries": ids});
        let mut v = json!({
            "confirmation_required": format!("this deletes the entry and its older texts for good; it cannot be undone. Show the person which entry it is, and after a yes call again with confirm = \"{code}\""),
            "confirm": code, "would_purge": what, "not_reached": NOT_REACHED,
        });
        if dry_run {
            v["dry_run"] = json!(true);
        }
        if confirm.is_some() && !dry_run {
            v["note"] = json!("the code was not the one of this entry as it is now; nothing was deleted");
        }
        return Ok(v);
    }
    // from here on no answer says that nothing was done
    crate::accept::begin()?;
    // first the note: whatever ends this in the middle, nothing brings the entry back
    note_gone(&locks, &ids)?;
    txn::fault::run("purge_noted");
    let mut notes = Vec::new();
    note_here(&ids, &mut notes);
    notes.extend(svc.backend.purge(&first.owner, &ids)?);
    txn::fault::run("purge_deleted");
    let texts: Vec<String> = items.iter().map(|m| m.text.clone()).collect();
    let (left, more) = clean(ws, &cfg, &svc, std::slice::from_ref(&first.owner), &ids, &texts);
    notes.extend(more);
    ws.invalidate();
    if let Some(c) = caller
        && let Err(e) = crate::tools::audit_memory(ws, c, "memory_forget", &first.owner, &[], &Default::default())
    {
        notes.push(format!("the audit log could not be updated: {e}"));
    }
    if in_index(&ws.root, &cfg).is_ok_and(|v| v.iter().any(|p| ids.iter().any(|i| p.ends_with(&format!("/{i}.md"))))) {
        notes.push("git has it: commit its deletion; the commits before still have the text".into());
    }
    Ok(answer(json!({"purged": ids, "owner": first.owner}), left, notes))
}

fn answer(mut v: Value, left: Vec<String>, notes: Vec<String>) -> Value {
    v["not_reached"] = json!(NOT_REACHED);
    if !left.is_empty() {
        v["left"] = json!(left);
        v["next"] = json!("these files may still have the text; call again with the same id and purge = true when no other program has them open");
    }
    if !notes.is_empty() {
        v["notes"] = json!(notes);
    }
    v
}

/// Delete the copies seogo made of these entries: (files that may still have one of
/// `texts`, notes).
fn clean(ws: &Workspace, cfg: &Config, svc: &MemoryService, owners: &[String], ids: &[String], texts: &[String]) -> (Vec<String>, Vec<String>) {
    let root = &ws.root;
    let mut notes = Vec::new();
    let mut left = crate::undo::forget(root, ids);
    left.extend(crate::requests::forget(root, ids));
    // an entry that waits to be added would come back under another id
    let waits = |p: &PathBuf| -> bool {
        let v: Value = std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        is_owner(owners, v["owner"].as_str().unwrap_or_default()) && texts.iter().any(|t| v["text"].as_str().is_some_and(|x| util::norm(x) == util::norm(t)))
    };
    crate::pending::files(root).iter().filter(|p| waits(p)).for_each(|p| drop(std::fs::remove_file(p)));
    // from before the owner was private
    for d in std::fs::read_dir(crate::saver::conflicts_dir(root)).into_iter().flatten().flatten().map(|e| e.path()) {
        if !files_with(&d, ids).is_empty() && d.join(crate::resolve::DONE).exists() {
            let _ = std::fs::remove_dir_all(&d);
        }
    }
    if let Some(s) = ws.saver() {
        s.sweep_log();
    }
    match crate::setup::mirror_dir(root) {
        Ok(Some(dir)) => {
            let copies: Vec<PathBuf> = places(cfg).iter().map(|p| dir.join(p)).flat_map(|p| ids.iter().map(move |i| p.join(format!("{i}.md")))).collect();
            if !dir.is_dir() {
                notes.push(format!("the mirror folder {} is not reachable now; the next `seogo mirror` deletes a copy there", util::display_path(&dir)));
            }
            left.extend(copies.iter().filter(|c| c.exists() && std::fs::remove_file(c).is_err()).map(|c| util::display_path(c)));
        }
        Ok(None) => {}
        Err(e) => notes.push(format!("whether a mirror has a copy cannot be told: {e}")),
    }
    // whether it is gone is looked at and not taken for granted
    let parts: Vec<String> = texts.iter().filter_map(|t| part_of(t)).collect();
    if !parts.is_empty() {
        let state = crate::server::state_dir();
        let key = crate::server::instance_key(root);
        let mut look = vec![txn::local_dir(root), svc.locks(), state.join("undo").join(&key), state.join("requests").join(&key)];
        look.extend(places(cfg).iter().map(|p| root.join(p)));
        look.extend(crate::accept_place::mark(root).ok().flatten().map(|m| m.log));
        let database = svc.backend.location();
        if svc.backend.kind() == "sqlite" {
            let name = database.file_name().unwrap_or_default().to_string_lossy().to_string();
            look.extend(["", "-wal", "-journal"].iter().map(|s| database.with_file_name(format!("{name}{s}"))));
        }
        let found = || look.iter().flat_map(|d| files_with(d, &parts)).collect::<Vec<_>>();
        let mut there = found();
        // the log of answered writes is cut by another thread
        for _ in 0..20 {
            if there.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            there = found();
        }
        left.extend(there.iter().map(|p| util::display_path(p)));
        if let Some(p) = there.iter().find(|p| p.to_string_lossy().ends_with(crate::memory::sqlite_mem::DAMAGED)) {
            notes.push(format!(
                "{} has lines that could not be read after a server ended: seogo changes nothing in it. Look at it with the person and delete it",
                util::display_path(p)
            ));
        }
    }
    left.sort();
    left.dedup();
    (left, notes)
}

/// A piece of a text that is written the same in a file, in JSON and in a database.
fn part_of(text: &str) -> Option<String> {
    let plain = |c: char| !c.is_control() && c != '"' && c != '\\';
    let longest = text.split(|c| !plain(c)).max_by_key(|p| p.chars().count())?;
    (longest.chars().count() >= 4).then(|| longest.chars().take(80).collect())
}

pub(crate) fn has_one(bytes: &[u8], what: &[String]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    what.iter().any(|w| text.contains(w.as_str()))
}

/// The plain files at or below `at` that have one of `what`.
fn files_with(at: &Path, what: &[String]) -> Vec<PathBuf> {
    let Ok(m) = std::fs::symlink_metadata(at) else { return Vec::new() };
    if m.is_dir() {
        return std::fs::read_dir(at).into_iter().flatten().flatten().flat_map(|e| files_with(&e.path(), what)).collect();
    }
    if m.is_file() && std::fs::read(at).is_ok_and(|b| has_one(&b, what)) { vec![at.to_path_buf()] } else { Vec::new() }
}

// ------------------------------------------------------------------- the mirror

/// Whether this PC may copy private memory to its mirror: the folder it was said for.
const MIRROR: &str = "private-mirror.json";

/// The mirror may be a folder of a cloud, so private memory needs a word of its own.
/// It counts for this PC and this folder.
pub fn may_mirror(root: &Path, dir: &Path) -> bool {
    let v: Value = std::fs::read(txn::local_dir(root).join(MIRROR)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    v["folder"].as_str() == Some(&util::display_path(dir))
}

/// `seogo mirror --private yes|no`.
pub fn allow_mirror(ws: &Workspace, yes: bool) -> Result<Value, String> {
    let cfg = ws.config()?;
    let file = txn::local_folder(&ws.root, &[], true)?.join(MIRROR);
    if !yes {
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{}: {e}", util::display_path(&file))),
            _ => return Ok(json!({"private": false, "note": "copies that are in the mirror already stay there until you delete them"})),
        }
    }
    if owners(&cfg).is_empty() {
        return Err("no owner has memory = \"private\" in seogo.toml".into());
    }
    if cfg.memory.as_ref().is_some_and(|m| m.backend == "sqlite") {
        return Err("the entries are in a database, which the mirror does not copy; `seogo export --private-only --to markdown:<folder>` makes a copy".into());
    }
    let dir = crate::setup::mirror_dir(&ws.root)?.ok_or("this computer has no mirror folder: set [mirror] path in the local settings first")?;
    let folder = util::display_path(&dir);
    util::replace_file(&file, json!({"folder": folder, "since": util::now_rfc3339()}).to_string().as_bytes())?;
    Ok(
        json!({"private": true, "folder": folder, "note": "every program that can read that folder can read the entries; they are not encrypted. The next `seogo mirror` or `seogo sync` copies them"}),
    )
}

/// The private part of a mirror run: entry files both ways, the later `updated` wins,
/// and one that was deleted for good is deleted there too, allowed or not. None: there
/// is nothing private.
pub(crate) fn mirror(ws: &Workspace, dir: &Path, dry_run: bool) -> Result<Option<Value>, String> {
    let cfg = ws.config()?;
    let Some(fence) = Fence::of(&ws.root, &cfg).filter(|f| f.database.is_none()) else { return Ok(None) };
    let locks = ws.root.join(&fence.base).join(".locks");
    let allowed = may_mirror(&ws.root, dir);
    let (mut up, mut down, mut deleted, mut elsewhere, mut problems) = (0, 0, 0, Vec::new(), Vec::new());
    let mut there_only = 0;
    let own = gone(&locks)?;
    for owner in &fence.owners {
        let place = format!("{}/{owner}", fence.base);
        let (here, there) = (txn::safe_path(&ws.root, &place)?, dir.join(&place));
        // what another PC deleted for good, in a file without text
        // (unknown: then nothing of this owner goes either way, until the next run)
        let mut dead = match gone(&there) {
            Ok(d) => d,
            Err(e) => {
                problems.push(format!("{place} was left out: {e}"));
                continue;
            }
        };
        elsewhere.extend(dead.iter().filter(|i| here.join(format!("{i}.md")).is_file()).cloned());
        if !dry_run && there.is_dir() && !own.is_subset(&dead) {
            let mut all: Vec<&String> = own.union(&dead).collect();
            all.sort();
            let text = all.iter().map(|i| format!("{i}\n")).collect::<String>();
            if let Err(e) = util::replace_file(&there.join(GONE), text.as_bytes()) {
                problems.push(format!("{place} was left out: {e}"));
                continue;
            }
        }
        dead.extend(own.iter().cloned());
        let read = |d: &Path| -> std::collections::BTreeMap<String, (Vec<u8>, Option<MemoryItem>)> {
            let files = std::fs::read_dir(d).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file()));
            let names = files.filter_map(|e| Some((e.file_name().to_str()?.strip_suffix(".md").filter(|n| !n.starts_with('.'))?.to_string(), e.path())));
            names
                .filter_map(|(n, p)| std::fs::read(p).ok().map(|b| (n, b)))
                .map(|(n, b)| {
                    let item =
                        std::str::from_utf8(&b).ok().and_then(|t| crate::memory::markdown::parse_item(t).ok()).filter(|m| m.id == n && m.owner == *owner);
                    (n, (b, item))
                })
                .collect()
        };
        let (mine, theirs) = (read(&here), read(&there));
        for id in theirs.keys().filter(|i| dead.contains(*i)) {
            deleted += 1;
            if !dry_run && let Err(e) = std::fs::remove_file(there.join(format!("{id}.md"))) {
                problems.push(format!("{id}: {e}"));
            }
        }
        if !allowed {
            there_only += theirs.keys().filter(|i| !dead.contains(*i)).count();
            continue;
        }
        for id in mine.keys().chain(theirs.keys()).collect::<std::collections::BTreeSet<_>>() {
            if dead.contains(id) {
                continue;
            }
            // (a file that is no entry goes nowhere)
            let of = |m: &std::collections::BTreeMap<String, (Vec<u8>, Option<MemoryItem>)>| m.get(id).and_then(|(b, i)| Some((b.clone(), i.clone()?)));
            let (to, bytes) = match (of(&mine), of(&theirs)) {
                (Some((a, _)), Some((b, _))) if a == b => continue,
                (Some((a, m)), Some((_, t))) if m.updated > t.updated => (&there, a),
                (Some((_, m)), Some((b, t))) if m.updated < t.updated => (&here, b),
                (Some(_), Some(_)) => {
                    problems.push(format!("{place}/{id}.md differs on the two sides and says the same time; neither is overwritten"));
                    continue;
                }
                (Some((a, _)), None) if !theirs.contains_key(id) => (&there, a),
                (None, Some((b, _))) if !mine.contains_key(id) => (&here, b),
                _ => {
                    problems.push(format!("{place}/{id}.md is no entry on one side"));
                    continue;
                }
            };
            *(if std::ptr::eq(to, &there) { &mut up } else { &mut down }) += 1;
            if dry_run {
                continue;
            }
            let put = || -> Result<(), String> {
                if std::ptr::eq(to, &here) {
                    fence.before_write(owner, std::iter::once(id.as_str()))?;
                }
                std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
                util::replace_file(&to.join(format!("{id}.md")), &bytes)
            };
            if let Err(e) = put() {
                problems.push(format!("{id}: {e}"));
            }
        }
    }
    if down > 0 {
        ws.invalidate();
    }
    let mut v = json!({"allowed": allowed, "to_mirror": up, "from_mirror": down, "deleted_there": deleted});
    if !allowed {
        v["note"] = json!("private memory is not copied; `seogo mirror --private yes` allows it for this computer and this folder");
    }
    if there_only > 0 {
        v["old_copies"] = json!(format!("{there_only} private file(s) are in the mirror from before; seogo does not bring them up to date"));
    }
    if !elsewhere.is_empty() {
        elsewhere.sort();
        v["deleted_elsewhere"] = json!(elsewhere);
        v["next"] = json!(STILL_HERE);
    }
    if !problems.is_empty() {
        v["problems"] = json!(problems);
    }
    Ok(Some(v))
}

/// One time on this PC, for doctor: nothing has a copy of the private entries.
pub(crate) fn no_copy(ws: &Workspace, cfg: &Config) -> Option<String> {
    const TOLD: &str = "private-told";
    let there =
        places(cfg).iter().any(|p| std::fs::read_dir(ws.root.join(p)).is_ok_and(|d| d.flatten().any(|e| e.file_name().to_string_lossy().ends_with(".md"))))
            || cfg.memory.as_ref().is_some_and(|m| m.backend == "sqlite" && ws.root.join(&m.path).is_file() && !owners(cfg).is_empty());
    let enabled = crate::setup::load(&ws.root).ok().flatten().is_some_and(|s| s.resources.mirror.is_some_and(|m| m.enabled));
    let copied = enabled && crate::setup::mirror_dir(&ws.root).ok().flatten().is_some_and(|d| may_mirror(&ws.root, &d));
    let told = txn::local_folder(&ws.root, &[], there && !copied).ok()?.join(TOLD);
    if !there || copied || told.exists() {
        return None;
    }
    let _ = std::fs::write(&told, b"");
    Some("private memory is on this computer only: git does not have it, and `git clean -fdx` or a broken disk takes it away. A copy: `seogo mirror --private yes` (needs a mirror folder), or `seogo export --private-only --to markdown:<folder>`. This is said once".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_found_as_a_word_of_its_own() {
        let mut n = Names { words: HashSet::new(), others: Vec::new() };
        ["ann", "user-private", "\u{d55c}", ""].iter().for_each(|x| n.add(x));
        for t in ["memories/ann/x.md", "Ann: no id", "ANN", "a\\user-private\\b.md", "User-Private", "\u{d55c}/1.md", "\"m/\\355\\225\\234/1.md\""] {
            assert!(n.in_text(t), "{t}");
        }
        for t in ["annual", "banner", "user-privately", "the user", "\u{d55c}\u{ae00}", ""] {
            assert!(!n.in_text(t), "{t}");
        }
        let long = |end: &str| format!("{}memories/{end}", "x ".repeat(300));
        assert!(n.cut(&long("user-pri...")) && !n.cut(&long("bob...")) && !n.cut(&long("user-pri")));
        let mut v = json!({"a": ["ann", "bob"], "n": 1});
        n.leave_out(&mut v);
        assert_eq!(v, json!({"a": [LEFT_OUT, "bob"], "n": 1}));
        // a file with the name of a code or a year
        ["check", "2026"].iter().for_each(|x| n.add(x));
        let mut v = json!([{"code": "check", "time": "2026-01-05T00:00:00.000Z", "detail": "memories/2026.md: no id", "first": ["check.md"]}]);
        n.leave_out(&mut v);
        assert_eq!(v, json!([{"code": "check", "time": "2026-01-05T00:00:00.000Z", "detail": LEFT_OUT, "first": [LEFT_OUT]}]));
    }
}
