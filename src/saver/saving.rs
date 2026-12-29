//! The thread that saves: when it is time, which writes go together, and what to do when a
//! file is open or somebody else changed it.

use super::draft::{Draft, Group, Text, groups, is_record, lists_of, whole};
use super::lost::audited;
use super::{BATCH, FAILURES, INDEX_LOCKED, LOCK_WAIT, LOOK, MOST_PAUSE, Msg, Outside, Saver, State, Trouble, UNLOCK, caught, lock};
use crate::accept_log::{Accept, Entry, FileOp};
use crate::store::Workspace;
use crate::txn::{self, fault};
use crate::waiting::Waiting;
use crate::{git, requests, util, writer};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

impl Saver {
    pub(super) fn save_loop(&self, ws: &Workspace) {
        let synced = self.synced.clone();
        crate::calllog::after_sync(move || *lock(&synced) = Instant::now());
        let mut s = self.state();
        while !s.stopping {
            match self.due(&s) {
                None => s = self.changed.wait(s).unwrap_or_else(|e| e.into_inner()),
                Some(wait) if !wait.is_zero() => s = self.changed.wait_timeout(s, wait).unwrap_or_else(|e| e.into_inner()).0,
                Some(_) => {
                    drop(s);
                    if let Err(e) = caught(|| self.round(ws)) {
                        self.trouble(&[], e, false);
                    }
                    // a server that accepts nothing leaves no mark behind
                    if !self.accepting()
                        && let Err(e) = self.unmark(ws)
                    {
                        eprintln!("seogo: {e}");
                    }
                    self.changed.notify_all();
                    s = self.state();
                }
            }
        }
    }

    /// How long until something has to be saved (None: until something changes).
    fn due(&self, s: &State) -> Option<Duration> {
        s.queue.first_key_value()?;
        let now = Instant::now();
        let ready = |t: &Trouble| t.next.saturating_duration_since(now);
        // what concerns all writes holds up all
        let pause = s.trouble.get("").map(ready).unwrap_or_default();
        let retry = s.trouble.iter().filter(|(k, _)| !k.is_empty()).map(|(_, t)| ready(t)).min();
        let outside = s.outside.values().map(|o| self.settling(o)).min();
        let asked = (!s.asked.is_empty()).then_some(Duration::ZERO);
        let wait = retry.into_iter().chain(self.fresh(s)).chain(outside).chain(asked).min().unwrap_or_default().max(pause);
        // calls come and go without a word to this thread
        Some(if wait.is_zero() { wait } else { wait.clamp(Duration::from_millis(5), Duration::from_secs(1)) })
    }

    /// How long until the writes that no round has tried yet have to be saved.
    fn fresh(&self, s: &State) -> Option<Duration> {
        let (n, item) = s.queue.range(s.tried + 1..).next()?;
        if *n <= s.now || s.full() {
            return Some(Duration::ZERO);
        }
        let calm = self.calls.quiet_for().map_or(self.settings.quiet, |q| self.settings.quiet.saturating_sub(q));
        Some(calm.min(self.settings.max_delay.saturating_sub(item.since.elapsed())))
    }

    /// How long until someone who changes a file is likely done with it: the
    /// quiet time and the longest delay of outside changes.
    fn settling(&self, o: &Outside) -> Duration {
        let t = &self.calls.settings;
        t.quiet.saturating_sub(o.last.elapsed()).min(t.max_delay.saturating_sub(o.first.elapsed()))
    }

    /// The files were looked at because something changed outside: what waits
    /// for one that somebody else changed is saved as soon as they leave it alone
    /// for a moment. Putting the two together, or keeping one aside, is left to
    /// that. `broken`: the workspace has an error it did not have. Then an event of
    /// a write that waits may not go with what somebody added to its list.
    pub(crate) fn look_outside(&self, ws: &Workspace, broken: bool) {
        let waiting = ws.waiting();
        let mut theirs = Vec::new();
        for path in waiting.paths().filter(|p| waiting.base(p).is_some()) {
            // one that cannot be read now: saving says so
            let Ok(now) = txn::Plan::read(&ws.root, path) else { continue };
            if waiting.is_theirs(path, now.as_deref()) {
                theirs.push((path.to_string(), now));
            }
        }
        let lists: BTreeSet<&str> =
            waiting.writes().iter().filter(|w| is_record(w)).flat_map(|w| &w.files).filter(|f| whole(f).is_none()).map(FileOp::path).collect();
        let mut s = self.state();
        for path in lists.into_iter().filter(|p| broken || s.outside.contains_key(*p)) {
            theirs.extend(txn::Plan::read(&ws.root, path).ok().map(|now| (path.to_string(), now)));
        }
        if theirs.is_empty() && s.outside.is_empty() {
            return;
        }
        let at = Instant::now();
        let mut before = std::mem::take(&mut s.outside);
        for (path, now) in theirs {
            let o = match before.remove(&path) {
                Some(o) if o.now == now => o,
                o => Outside { first: o.map_or(at, |o| o.first), last: at, now },
            };
            s.outside.insert(path, o);
        }
        self.changed.notify_all();
    }

    /// Save what has to be saved now: everything that may be tried, or only
    /// what someone else's changes cannot wait for.
    fn round(&self, ws: &Workspace) {
        if !self.state().outside.is_empty() {
            // they may have gone on, or it was seogo's own save half way
            self.look_outside(ws, false);
        }
        self.look_at_open(&ws.root);
        let (outside, asked, all) = {
            let mut s = self.state();
            let asked = std::mem::take(&mut s.asked);
            let now = Instant::now();
            let all = self.fresh(&s).is_some_and(|w| w.is_zero()) || s.trouble.iter().any(|(k, t)| !k.is_empty() && t.next <= now);
            let (due, later) = std::mem::take(&mut s.outside).into_iter().partition(|(_, o)| all || self.settling(o).is_zero());
            s.outside = later;
            (due, asked, all)
        };
        if !asked.is_empty() && !self.save_all(ws, Some(&asked)) || !all && outside.is_empty() {
            // tried again after the pause
            self.state().outside.extend(outside);
            return;
        }
        if !self.save_all(ws, (!all).then(|| outside.keys().cloned().collect()).as_ref()) {
            // tried again after the pause
            let mut s = self.state();
            for (path, o) in outside {
                s.outside.entry(path).or_insert(o);
            }
        }
    }

    /// Save what waits and may be tried now, or only what belongs to files that
    /// someone else changed (`only`). False: nothing can be saved now.
    fn save_all(&self, ws: &Workspace, only: Option<&BTreeSet<String>>) -> bool {
        let upto = self.state().shown;
        let waiting = ws.waiting();
        let groups = {
            let mut s = self.state();
            let now = Instant::now();
            let groups = groups(&waiting);
            // a later write can make one group of two: what was noted about the second is
            // about nobody any more, and would be due for ever
            s.trouble.retain(|k, _| k.is_empty() || groups.iter().any(|g| g[0].op == *k));
            let (records, mut others): (Vec<Group>, Vec<Group>) = groups.into_iter().partition(|g| g.iter().any(|w| is_record(w)));
            let due = |g: &Group| {
                s.trouble.get(&g[0].op).is_none_or(|t| t.next <= now)
                    && only.is_none_or(|only| g.iter().flat_map(|w| &w.files).any(|f| only.contains(f.path())))
            };
            // a rule may be about several nodes (a team has one lead): what
            // was right with all of them need not be with some
            let first = if records.iter().any(due) { records } else { Vec::new() };
            others.retain(due);
            (first, others)
        };
        let (mut records, mut groups) = groups;
        self.without_open(ws, &mut records);
        self.without_open(ws, &mut groups);
        if only.is_some() && groups.is_empty() && records.is_empty() {
            return true;
        }
        // after a kill, or when the log could not take the note: these are in the files
        let saved = match self.in_place(ws, &waiting, true) {
            Ok(s) => s,
            Err(Failed::Git(e)) => return self.trouble(&[], e, true),
            Err(Failed::All(e) | Failed::These(e)) => return self.trouble(&[], e, false),
        };
        let mut batches = vec![records];
        let mut files = BATCH;
        for g in groups {
            if files >= BATCH {
                batches.push(Vec::new());
                files = 0;
            }
            files += g.iter().map(|w| w.files.len()).sum::<usize>();
            batches.last_mut().expect("there is one").push(g);
        }
        let mut left = false;
        for batch in batches.into_iter().filter(|b| !b.is_empty()) {
            writer::let_others(&ws.root);
            if only.is_none() && !self.state().asked.is_empty() {
                // somebody waits for one of the others: that is a round of its own
                left = true;
                break;
            }
            let r = match self.save(ws, &batch, &saved) {
                // find out which one it is, and save the others. Some may be in
                // the files by now: they are not looked at again
                Err(Failed::These(_)) if batch.len() > 1 => self.in_place(ws, &waiting, true).and_then(|saved| {
                    let left: HashSet<String> = self.state().queue.values().map(|i| i.write.op.clone()).collect();
                    let groups = batch.iter().map(|g| g.iter().filter(|w| left.contains(&w.op)).cloned().collect::<Group>());
                    groups.filter(|g| !g.is_empty()).try_for_each(|g| match self.save(ws, std::slice::from_ref(&g), &saved) {
                        Err(Failed::These(e)) => {
                            self.trouble(&g, e, false);
                            Ok(())
                        }
                        r => r,
                    })
                }),
                Err(Failed::These(e)) => {
                    self.trouble(&batch[0], e, false);
                    Ok(())
                }
                r => r,
            };
            match r {
                Err(Failed::All(e)) => return self.trouble(&[], e, false),
                Err(Failed::Git(e)) => return self.trouble(&[], e, true),
                _ => {}
            }
            if self.state().stopping {
                break;
            }
        }
        {
            let mut s = self.state();
            s.trouble.remove("");
            if only.is_none() && !left {
                s.tried = upto;
            }
        }
        fault::run("save_noted");
        let _ = self.to.send(Msg::Sweep);
        true
    }

    /// Note a failure of these writes (none: of all). Returns false.
    pub(super) fn trouble(&self, group: &[Arc<Accept>], error: String, git: bool) -> bool {
        let path = group.first().and_then(|w| w.files.first()).map(|f| f.path().to_string()).unwrap_or_default();
        self.troubled(group, path, error, git, false)
    }

    fn troubled(&self, group: &[Arc<Accept>], path: String, error: String, git: bool, open: bool) -> bool {
        let now = Instant::now();
        let mut s = self.state();
        if s.queue.is_empty() {
            // it came after the last one was saved: nothing is held up
            return false;
        }
        let key = group.first().map(|w| w.op.clone()).unwrap_or_default();
        let t = s.trouble.entry(key).or_insert(Trouble {
            tries: 0,
            failed: VecDeque::new(),
            since: now,
            next: now,
            at: now,
            error: String::new(),
            path: String::new(),
            open: false,
            git,
        });
        if t.git != git {
            (t.tries, t.since) = (0, now);
            t.failed.clear();
        }
        t.tries += 1;
        t.failed.push_back(now);
        if t.failed.len() > FAILURES {
            t.failed.pop_front();
        }
        (t.at, t.error, t.git, t.path, t.open) = (now, error, git, path, open);
        t.next = now + if open { LOOK } else { Duration::from_secs(1 << (t.tries - 1).min(6)).min(MOST_PAUSE) };
        false
    }

    /// Leave out the writes whose files another program has open, before anything
    /// is locked: nobody else waits for them.
    fn without_open(&self, ws: &Workspace, groups: &mut Vec<Group>) {
        groups.retain(|g| {
            let Some(path) = open_file(&ws.root, g.iter().flat_map(|w| &w.files)) else { return true };
            let error = format!("{path} {}; it is saved within seconds after it is closed", txn::HELD);
            self.troubled(g, path, error, false, true)
        });
    }

    /// Look at the files that were open: that takes no lock and no try. The ones
    /// that are closed can be saved now.
    fn look_at_open(&self, root: &Path) {
        let now = Instant::now();
        let open: Vec<(String, String)> =
            self.state().trouble.iter().filter(|(_, t)| t.open && t.next <= now).map(|(k, t)| (k.clone(), t.path.clone())).collect();
        for (key, path) in open.into_iter().filter(|(_, p)| is_open(root, p)) {
            if let Some(t) = self.state().trouble.get_mut(&key).filter(|t| t.path == path) {
                t.next = now + LOOK;
            }
        }
    }

    /// The writer lock, when the files are nobody's now and no transaction is
    /// left half done. `save`: to put writes into the files, not only to look.
    pub(super) fn enter(&self, ws: &Workspace, save: bool) -> Result<(writer::Held, Arc<crate::config::Config>), Failed> {
        let cfg = ws.config().map_err(Failed::All)?;
        let held = writer::hold(&ws.root, LOCK_WAIT).map_err(|e| Failed::All(e.text))?;
        if save {
            held.saves();
        }
        // a git that was ended while it changed the files leaves only this: what is
        // saved now would be gone when a person takes that back. Most are there
        // for a moment
        let lock = if save { crate::sync::index_lock_path(&ws.root) } else { None };
        let there = || lock.as_ref().filter(|p| p.exists());
        let until = Instant::now() + LOOK;
        while there().is_some() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(100));
        }
        // files belong to git until this is over (no repository: no matter). Looked
        // at after the lock, which a rebase takes before it says that it is one
        if let Ok(Some(what)) = git::git_busy(&ws.root) {
            return Err(Failed::Git(format!("a {what} is in progress in git; seogo saves when it is over")));
        }
        if let Some(lock) = there() {
            return Err(Failed::Git(format!("{INDEX_LOCKED} ({} is there){UNLOCK}", util::display_path(lock))));
        }
        txn::recover_locked(&ws.root, &cfg.write.audit_log, &crate::write::protected_paths(ws, &cfg)).map_err(Failed::All)?;
        Ok((held, cfg))
    }

    /// Which waiting writes the audit log has: they are in the files. What a kill
    /// left half done is taken back first: its entries are in the audit log too.
    pub(super) fn in_place(&self, ws: &Workspace, waiting: &Waiting, save: bool) -> Result<HashSet<String>, Failed> {
        fault::run("save_look");
        let (_held, cfg) = self.enter(ws, save)?;
        let again = self.state().again.clone();
        let ops: HashSet<&str> = waiting.writes().iter().map(|w| w.op.as_str()).filter(|o| !again.contains(*o)).collect();
        let text = txn::safe_path(&ws.root, &cfg.write.audit_log).and_then(|p| crate::audit::text(&p)).map_err(Failed::All)?;
        Ok(audited(&text, &ops))
    }

    /// [`Saver::save_these`]. A panic is a failure of these writes alone, and the others are saved.
    fn save(&self, ws: &Workspace, batch: &[Group], saved: &HashSet<String>) -> Result<(), Failed> {
        caught(|| self.save_these(ws, batch, saved)).unwrap_or_else(|e| Err(Failed::These(e)))
    }

    /// Save these writes in one transaction; `saved` are in the files already.
    fn save_these(&self, ws: &Workspace, batch: &[Group], saved: &HashSet<String>) -> Result<(), Failed> {
        let root = &ws.root;
        fault::run("save_begin");
        let (_held, cfg) = self.enter(ws, true)?;
        // its text is that of a write that was not finished
        let back = txn::not_undone(root);
        if let Some(p) = batch.iter().flatten().flat_map(|w| &w.files).map(FileOp::path).find(|p| back.iter().any(|b| b == p)) {
            return Err(Failed::These(format!("{p} {}, so an earlier write to it is not undone yet", txn::HELD)));
        }
        let protected = crate::write::protected_paths(ws, &cfg);
        let mut done: Vec<Arc<Accept>> = Vec::new();
        let mut plan = Draft::new(root, &cfg);
        let (mut fits, mut apart) = (Vec::new(), Vec::new());
        let again = self.state().again.clone();
        for g in batch {
            let (old, new): (Vec<_>, Vec<_>) = g.iter().cloned().partition(|w| saved.contains(&w.op));
            if !old.is_empty() {
                // it is not known whether the process that did this got to the end
                let audit = txn::safe_path(root, &cfg.write.audit_log).map_err(Failed::All)?;
                txn::sync_file(&audit).map_err(Failed::All)?;
                for f in old.iter().flat_map(|w| &w.files) {
                    let p = txn::safe_path(root, f.path()).map_err(Failed::These)?;
                    if p.exists() {
                        txn::sync_file(&p).map_err(Failed::These)?;
                    }
                }
                done.extend(old);
            }
            // whether the power took it or a person put the old file back cannot
            // be told: the file stays
            match !new.iter().any(|w| again.contains(&w.op)) && plan.fits(&new).map_err(Failed::These)? {
                true => fits.push(new),
                false => apart.push(new),
            }
        }
        if fits.iter().flatten().any(|w| is_record(w)) {
            let known = batch.iter().flatten().map(|w| &w.op).chain(saved).cloned().collect();
            apart.extend(self.unsound(ws, &cfg, &mut fits, &known)?);
        }
        let fit = in_order(ws, &fits);
        plan.add(&fit).map_err(Failed::These)?;
        done.extend(fit);
        if plan.index_of.is_some() {
            self.make_index(ws, &cfg, &mut plan).map_err(Failed::These)?;
        }
        let merged: Vec<String> = plan.merged.iter().cloned().collect();
        plan.entries.retain(|e| e["files"].as_array().is_some_and(|f| !f.is_empty()));
        if !plan.entries.is_empty() {
            let ctx = txn::Context { root, audit_log: &cfg.write.audit_log, actor: "", room: "", tool: "", targets: Vec::new(), protected: &protected };
            let mut all = std::mem::take(&mut plan.entries);
            let entries = |stamp: &str, _: &[Value]| {
                all.iter_mut().for_each(|e| e["txn"] = json!(stamp));
                all
            };
            for (path, of) in lists_of(&ws.waiting(), &done.iter().map(|w| w.op.clone()).collect()) {
                if let Some((_, Some(t))) = plan.files.get(&path) {
                    ws.saving_list(&path, txn::sha256(t), of);
                }
            }
            plan.plan().apply_noted(&ctx, true, entries, || Ok(())).map_err(Failed::These)?;
        }
        self.finish(ws, &done, None)?;
        if !merged.is_empty() {
            ws.look_again(merged);
        }
        for g in apart {
            let archive = Draft::keep(root, &g).map_err(Failed::These)?;
            self.finish(ws, &g, Some(archive))?;
        }
        Ok(())
    }

    /// Take out the writes with which the workspace, as its files are now, would
    /// have a new error: somebody added the same id, or changed what a rule is about.
    /// `known`: the writes this round tries, and those that are in the files.
    fn unsound(&self, ws: &Workspace, cfg: &Arc<crate::config::Config>, fits: &mut Vec<Group>, known: &HashSet<String>) -> Result<Vec<Group>, Failed> {
        // files that do not load do not say whether this goes with them
        let now = ws.as_saved(cfg).map_err(|e| Failed::These(format!("nodes and resources wait until the workspace can be loaded: {e}")))?;
        let sound = |groups: &[Group]| -> Result<bool, Failed> {
            let mut d = Draft::new(&ws.root, cfg);
            groups.iter().try_for_each(|g| d.fits(g).map(drop)).map_err(Failed::These)?;
            d.add(&in_order(ws, groups)).map_err(Failed::These)?;
            let files = d.files.into_iter().map(|(p, (_, after))| (p, after)).collect();
            Ok(ws.with_files(&now, files).is_ok_and(|s| s.graph.load_errors.iter().all(|e| now.graph.load_errors.contains(e))))
        };
        if sound(fits)? {
            return Ok(Vec::new());
        }
        let waiting = ws.waiting();
        let mut others = waiting.writes().iter().filter(|w| is_record(w) && !known.contains(&w.op)).peekable();
        if others.peek().is_some() {
            // the flush that asks may be about this write and not about those
            let open = open_file(&ws.root, others.flat_map(|w| &w.files)).map(|p| format!(": {p} {}", txn::HELD));
            return Err(Failed::These(format!("it depends on other answered writes that are not in the files yet{}", open.unwrap_or_default())));
        }
        // one may need another that comes later: try again as long as it helps
        let (mut good, mut left) = (Vec::new(), std::mem::take(fits));
        loop {
            let before = left.len();
            let mut parts = vec![std::mem::take(&mut left)];
            while let Some(mut part) = parts.pop() {
                let n = good.len();
                good.extend(part.iter().cloned());
                if sound(&good)? {
                    continue;
                }
                good.truncate(n);
                if part.len() == 1 {
                    left.append(&mut part);
                } else {
                    let second = part.split_off(part.len() / 2);
                    parts.extend([second, part]);
                }
            }
            if left.is_empty() || left.len() == before {
                break;
            }
        }
        *fits = good;
        Ok(left)
    }

    /// The wiki index as the pages are when this transaction is over: those of
    /// the graph, except that writes which stay waiting or are kept aside are
    /// not in it, and that pages another process wrote are.
    fn make_index(&self, ws: &Workspace, cfg: &crate::config::Config, plan: &mut Draft) -> Result<(), String> {
        let (Some(w), Some(of)) = (&cfg.wiki, plan.index_of) else { return Ok(()) };
        ws.show_accepted();
        let s = ws.snapshot()?;
        let others = ws.others_wrote(&s)?;
        let mut pages: BTreeMap<String, Text> = others.iter().cloned().collect();
        for p in ws.waiting().paths().filter(|p| crate::wiki::is_page(cfg, p)).map(String::from).collect::<Vec<_>>() {
            pages.insert(p.clone(), txn::Plan::read(&ws.root, &p)?);
        }
        pages.extend(plan.files.iter().map(|(p, (_, after))| (p.clone(), after.clone())));
        let Some((index, text)) = crate::wiki::index_with(&s, w, &pages)? else { return Ok(()) };
        let now = plan.file(&index)?.clone();
        // a person may have put a page there since the write was answered
        if !crate::wiki::not_made(&index, now.clone()) {
            plan.change(of, &index, Some(txn::as_text(now, &text)))?;
        }
        if !others.is_empty() {
            // the graph has them from now on, and need not be told again
            ws.note_write(crate::store::Written { files: others, ..Default::default() });
            ws.show_accepted();
            ws.seen_all(cfg);
        }
        Ok(())
    }

    /// Everything after the files: the answers, the note in the log, the layer.
    fn finish(&self, ws: &Workspace, done: &[Arc<Accept>], archive: Option<String>) -> Result<(), Failed> {
        if done.is_empty() {
            return Ok(());
        }
        fault::run("save_files");
        requests::remember(ws, done).map_err(Failed::All)?;
        fault::run("save_answers");
        let ops: Vec<String> = done.iter().map(|w| w.op.clone()).collect();
        let at = util::now_rfc3339();
        let aside = archive.is_some();
        let entry = match archive {
            None => Entry::Saved { at, ops: ops.clone() },
            Some(archive) => Entry::Conflict { at, ops: ops.clone(), archive },
        };
        let (reply, answer) = mpsc::channel();
        let gone = || Failed::All("the accepting thread ended".into());
        self.to.send(Msg::Note { entry, reply }).map_err(|_| gone())?;
        answer.recv().map_err(|_| gone())?.map_err(Failed::All)?;
        ws.saved(&ops);
        // the writes are done, whatever comes of this and of what waits for them below: an error in it
        // is on stderr
        if aside {
            let _ = caught(|| {
                fault::run("save_aside");
                ws.look_again(done.iter().flat_map(|w| &w.files).map(|f| f.path().to_string()).collect());
                tell(ws, done);
            });
        }
        let mut s = self.state();
        s.aside += if aside { ops.len() } else { 0 };
        let ops: HashSet<&String> = ops.iter().collect();
        s.trouble.retain(|k, _| !ops.contains(k));
        s.again.retain(|o| !ops.contains(o));
        let mut gone = 0;
        s.queue.retain(|_, i| {
            let keep = !ops.contains(&i.write.op);
            gone += if keep { 0 } else { i.bytes };
            keep
        });
        s.bytes -= gone;
        if s.queue.is_empty() {
            // also what was in the way of all: the last one got past it
            s.trouble.clear();
        }
        let then: Vec<_> = ops.iter().filter_map(|o| s.then.remove(*o)).filter(|_| !aside).collect();
        drop(s);
        then.into_iter().for_each(|f| _ = caught(f));
        self.changed.notify_all();
        Ok(())
    }
}

/// Why a batch was not saved.
pub(super) enum Failed {
    /// Something about these writes.
    These(String),
    /// Nothing can be saved now.
    All(String),
    Git(String),
}

fn is_open(root: &Path, rel: &str) -> bool {
    txn::safe_path(root, rel).is_ok_and(|p| txn::held(&p))
}

/// The first of these files that another program has open so that it cannot be
/// replaced.
pub(super) fn open_file<'a>(root: &Path, files: impl Iterator<Item = &'a FileOp>) -> Option<String> {
    files.map(FileOp::path).find(|p| is_open(root, p)).map(String::from)
}

/// These writes in the order they were answered: so are the lines they add to a
/// list.
fn in_order(ws: &Workspace, groups: &[Group]) -> Vec<Arc<Accept>> {
    let ops: HashSet<&str> = groups.iter().flatten().map(|w| w.op.as_str()).collect();
    ws.waiting().writes().iter().filter(|w| ops.contains(w.op.as_str())).cloned().collect()
}

/// Run this PC's `on_conflict` hook.
fn tell(ws: &Workspace, writes: &[Arc<Accept>]) {
    let hook = crate::local::load(&ws.root).map(|l| l.hooks.on_conflict).unwrap_or_default();
    if let Some(w) = writes.last() {
        let files: BTreeSet<&str> = writes.iter().flat_map(|w| &w.files).map(|f| f.path()).collect();
        let v = json!({"op": w.op, "tool": w.tool, "room": w.room, "actor": w.actor, "at": w.at, "writes": writes.len(), "files": files});
        crate::schedule::spawn_hook(&ws.root, hook, "SEOGO_CONFLICT", v.to_string());
    }
}
