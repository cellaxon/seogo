//! Somebody new, from the looks to a registered person with pictures: `seogo newface`.
//!
//! Nothing of it is in the workspace before the last yes. Until then everything lies in
//! `.seogo/local/newface/<number>/`: what the agent works on, the pictures that `add` took in, and
//! `state.json`, which is written after every step. So whoever goes on, in another chat or tomorrow,
//! finds what comes next ([`step`]), and seogo decides that, not the model.
//!
//! [`register`] makes the same calls that an agent would make, one after the other, each with a number
//! of its own that stays the same. The rights of the room, the confirmations and the audit are those of
//! the tools, and a call whose answer got lost writes nothing twice.
//!
//! Where the pictures come from is one field ([`State::from`]), and the guide has one part for each way
//! (`newface.way.<from>`). What a program for pictures makes has its rules in [`agent`], and pictures of the
//! user's own have theirs in [`own`].
//!
//! Somebody who is in the workspace already goes the same way with steps that are done: the person is in
//! [`State::done`] from the beginning, and so are the pictures that they have ([`there`]).

use crate::config::{Config, ResourceKind, ResourcesConfig, TypeDef};
use crate::parts::Incoming;
use crate::store::Workspace;
use crate::util::{self, value_str};
use crate::{connect, convert, faces, guide, keep, persona, pictures, requests, txn, write};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

mod agent;
mod own;
mod there;
use agent::{Asked, Pause};
pub use agent::{STYLES, WHYS, ask, take};
pub use own::place;

const FOLDER: &str = "newface";
const STATE: &str = "state.json";
/// The folder of what seogo took in. Beside it the agent has its own files.
const TAKEN: &str = "pictures";
/// The number that the next one gets, also when the last one was removed.
const NEXT: &str = "next";
const VERSION: u32 = 1;

/// How long a command waits for another one: to register all pictures takes some seconds.
const WAIT: Duration = Duration::from_secs(60);

/// Most pictures of one, and most that one command takes.
const MOST: usize = 200;
const AT_ONCE: usize = 20;

/// Largest file that is read beside the pictures.
const MOST_TEXT: u64 = 256 << 10;

/// What a picture is for, when it is no expression.
const FACE: &str = "face";
const BODY: &str = "body";
const SCENE: &str = "scene";
/// An extra photo: of these there may be many.
const EXTRA: &str = "photo";
/// It fits nowhere, or another one has its place: it is kept here, and goes nowhere.
const ASIDE: &str = "none";
const SLOTS: [&str; 5] = [FACE, BODY, SCENE, EXTRA, ASIDE];

/// The person in [`State::done`], beside the pictures.
const PERSON: &str = "person";

/// How a picture of a real person was made.
const PHOTO: &str = "photo";

/// Where the pictures come from: the agent draws them, the user puts them in, or a program for
/// pictures makes them ([`agent`]).
pub const WAYS: [&str; 3] = ["svg", "own", agent::WAY];

/// The kind of a face that the user gave, or that was registered before and nobody wrote down who made it: of the
/// same kind as nothing that is made now.
const OTHER: &str = "other";

#[derive(Serialize, Deserialize, Debug, Clone)]
struct State {
    v: u32,
    number: u32,
    started: String,
    lang: String,
    /// One line, as the user said or agreed to it.
    #[serde(default)]
    looks: String,
    /// One of [`WAYS`], or one that a later seogo knows ([`State::way`]).
    from: String,
    /// In front of the numbers of its requests, which no other folder has.
    key: String,
    /// The number of the next picture.
    next: u32,
    #[serde(default)]
    pictures: Vec<Picture>,
    /// The one that somebody chose, where it is not simply the last one.
    #[serde(default)]
    chosen: BTreeMap<String, u32>,
    #[serde(default)]
    skipped: BTreeSet<String>,
    #[serde(default)]
    person: Option<Person>,
    /// What the workspace has of it.
    #[serde(default)]
    done: BTreeMap<String, Done>,
    /// The person was asked for, and nobody looked yet whether they are there ([`taken_up`]).
    #[serde(default)]
    begun: bool,
    /// The person was in the workspace before this began.
    #[serde(default, skip_serializing_if = "is_no")]
    there: bool,
    /// Pictures of the user's own whose places the agent suggested: none of them counts before the user said yes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    list: Vec<u32>,
    /// What was registered at any time, by [`State::was_key`]: how a set from before comes back.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    was: BTreeMap<String, String>,
    /// Who makes the pictures, where `from` is [`agent::WAY`] (or was, until it failed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<String>,
    /// One of [`STYLES`]; none: the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    style: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asked: Option<Asked>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pause: Option<Pause>,
    /// How often in a row nobody knew why nothing came.
    #[serde(default, skip_serializing_if = "is_first")]
    tries: u32,
    /// What a later seogo wrote.
    #[serde(flatten)]
    more: Map<String, Value>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct Picture {
    n: u32,
    /// [`SLOTS`], or the name of an expression.
    what: String,
    /// The webp in [`TAKEN`], and its hash.
    file: String,
    sha256: String,
    /// The SVG beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    svg: Option<String>,
    /// How many were here before it: the agent corrected it before anybody saw it ([`Take::instead`]).
    #[serde(default, skip_serializing_if = "is_first")]
    tries: u32,
    #[serde(default)]
    text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    square: Option<faces::Square>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    made: Option<String>,
    /// Who made it, when it is from a program for pictures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    by: Option<String>,
    /// The face that was chosen when it came: with another face it does not count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    of: Option<u32>,
    /// It was registered before this began: it goes with the portrait from then, whoever made it.
    #[serde(default, skip_serializing_if = "is_no")]
    there: bool,
    /// Somebody archived it in the workspace, so it does not count before it is chosen again ([`there::agree`]).
    #[serde(default, skip_serializing_if = "is_no")]
    gone: bool,
    #[serde(flatten)]
    more: Map<String, Value>,
}

fn is_no(b: &bool) -> bool {
    !b
}

fn is_first(tries: &u32) -> bool {
    *tries == 0
}

impl Picture {
    /// Who it is from: drawn here ([`WAYS`]`[0]`), or the program that made it. A face from anybody else is
    /// [`OTHER`], and nothing is made beside it. None: another picture of the user's own, which goes with every face.
    fn kind(&self) -> Option<&str> {
        let other = || (self.what == FACE && self.made.as_deref() != Some(PHOTO)).then_some(OTHER);
        if self.svg.is_some() { Some(WAYS[0]) } else { self.by.as_deref().or_else(other) }
    }

    /// The user gave it for this.
    fn is_own(&self) -> bool {
        self.svg.is_none() && self.by.is_none() && !self.there
    }

    /// What is registered: an SVG is drawn again there, and stays beside its webp.
    fn source(&self) -> &str {
        self.svg.as_ref().unwrap_or(&self.file)
    }

    /// The same with a name of its own, by what is in it ([`name_is_taken`]).
    fn named_apart(&self) -> String {
        crate::resources::named_by_content(self.source(), &self.sha256)
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct Person {
    fields: Map<String, Value>,
    #[serde(default)]
    docs: Map<String, Value>,
    #[serde(flatten)]
    more: Map<String, Value>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct Done {
    id: String,
    /// The number of the picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    n: Option<u32>,
    /// It may be something else that the user registered: it is never archived.
    #[serde(default, skip_serializing_if = "is_no")]
    unsure: bool,
    #[serde(flatten)]
    more: Map<String, Value>,
}

impl Done {
    fn new(id: String, n: Option<u32>) -> Done {
        Done { id, n, unsure: false, more: Map::new() }
    }
}

/// The kinds of this folder that take the pictures.
struct Places<'a> {
    rc: &'a ResourcesConfig,
    portrait: &'a ResourceKind,
    reference: Option<&'a ResourceKind>,
    expression: Option<&'a ResourceKind>,
    photo: Option<&'a ResourceKind>,
}

const NO_PORTRAIT: &str =
    "this folder has no place for portraits yet; workspace_guide(topic=\"photos\") says what to add to seogo.toml. Somebody without pictures: topic person";

fn places(cfg: &Config) -> Result<(&TypeDef, Places<'_>), String> {
    write::writable(cfg)?;
    let t = guide::person_type(cfg).ok_or("this folder has no people")?;
    let (Some(rc), kinds) = (&cfg.resources, guide::Pictures::new(cfg, &t.name)) else { return Err(NO_PORTRAIT.into()) };
    let takes = |k: &&ResourceKind| k.mode == "copy" || keep::takes(k);
    let portrait = kinds.portrait.filter(takes).ok_or(NO_PORTRAIT)?;
    Ok((t, Places { rc, portrait, reference: kinds.reference.filter(takes), expression: kinds.expression, photo: kinds.photo.filter(takes) }))
}

/// Whether a tool can make somebody new here.
fn can_make(t: &TypeDef) -> Result<(), String> {
    if write::events_of(t).is_none_or(|e| e.write.is_none()) {
        return Err(format!("no tool can make a {} here; workspace_guide(topic=\"person\") says how it is done", t.name));
    }
    Ok(())
}

impl Places<'_> {
    fn has(&self, what: &str) -> bool {
        match what {
            FACE | ASIDE => true,
            BODY => self.reference.is_some(),
            SCENE | EXTRA => self.photo.is_some(),
            _ => self.expression.is_some(),
        }
    }

    /// The kind that a picture is registered as, by the name that [`State::done`] has for it.
    fn kind_of(&self, key: &str, p: &Picture) -> Option<&ResourceKind> {
        match key {
            "portrait" => Some(self.portrait),
            "reference-face" | "reference-body" => self.reference,
            _ if [SCENE, EXTRA].contains(&p.what.as_str()) => self.photo,
            _ => self.expression,
        }
    }

    /// What this folder has no place for.
    fn missing(&self, l: &str) -> Vec<String> {
        [(BODY, BODY), ("", "expressions"), (SCENE, SCENE)].into_iter().filter(|(what, _)| !self.has(what)).map(|(_, name)| label(l, name)).collect()
    }
}

/// What a picture is for, in the language of the user.
fn label(l: &str, what: &str) -> String {
    if SLOTS.contains(&what) || what == "expressions" { guide::say(l, &format!("newface.is.{what}"), &[]) } else { what.into() }
}

/// The expressions that everybody is asked for.
fn three(l: &str) -> Vec<String> {
    guide::say(l, "newface.three", &[]).split(", ").map(String::from).collect()
}

/// What comes next.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// The agent sorted pictures of the user: the places need a yes.
    Places,
    /// Nobody wrote down how the portrait was made, and of a photo nothing is made.
    Origin,
    Candidates,
    Choose,
    /// The pictures come from somebody else now than the chosen face: again from the face.
    Again,
    /// The full body, and the name along with it.
    Body,
    Person,
    /// These are still to be drawn.
    Rest(Vec<String>),
    /// Everything is there, and nothing is registered.
    Confirm,
    /// Registering it was broken off, or there is something new since.
    Left,
    Done,
}

impl Step {
    fn name(&self) -> &'static str {
        match self {
            Step::Places => "places",
            Step::Origin => "origin",
            Step::Candidates => "candidates",
            Step::Choose => "choose",
            Step::Again => "again",
            Step::Body => "body",
            Step::Person => "person",
            Step::Rest(_) => "rest",
            Step::Confirm => "confirm",
            Step::Left => "left",
            Step::Done => "done",
        }
    }
}

impl State {
    fn picture(&self, n: u32) -> Option<&Picture> {
        self.pictures.iter().find(|p| p.n == n)
    }

    /// The picture that another one takes the place of.
    fn corrected(&self, k: u32, what: &str) -> Result<Picture, String> {
        let p = self.picture(k).filter(|p| same(&p.what, what)).ok_or_else(|| format!("--instead {k}: there is no such picture of {what}"))?;
        if self.chosen.values().any(|n| *n == k) || self.done.values().any(|d| d.n == Some(k)) {
            return Err(format!("--instead {k}: somebody chose that one; without --instead the new one gets a number of its own"));
        }
        Ok(p.clone())
    }

    /// The way the pictures come. What only a later seogo knows is drawn here.
    fn way(&self) -> &str {
        WAYS.into_iter().find(|w| *w == self.from).unwrap_or(WAYS[0])
    }

    fn face(&self) -> Option<&Picture> {
        self.now(FACE)
    }

    /// Who the pictures come from now.
    fn way_kind(&self) -> &str {
        if self.by_agent() { self.agent.as_deref().unwrap_or(agent::SELF) } else { WAYS[0] }
    }

    /// The one kind that the pictures of this set have: that of the chosen face.
    fn kind(&self) -> Option<&str> {
        Some(self.face()?.kind().unwrap_or(self.way_kind()))
    }

    fn is_of_the_set(&self, p: &Picture) -> bool {
        p.there || self.kind().is_none_or(|set| p.kind().is_none_or(|k| k == set))
    }

    /// The chosen face is from somebody else than the pictures that come now.
    fn begins_again(&self) -> bool {
        self.way() != WAYS[1] && self.face().and_then(Picture::kind).is_some_and(|k| k != self.way_kind())
    }

    /// Their pictures show somebody real: nothing is drawn or made for them.
    fn is_real(&self) -> bool {
        self.face().is_some_and(|f| f.made.as_deref() == Some(PHOTO))
    }

    /// The portrait was there before, and nobody wrote down how it was made.
    fn is_unsaid(&self) -> bool {
        self.face().is_some_and(|f| f.there && f.made.is_none())
    }

    fn was_key(key: &str, n: u32) -> String {
        format!("{key}#{n}")
    }

    /// The workspace has this now.
    fn has_now(&mut self, key: String, id: String, n: u32) {
        self.was.insert(State::was_key(&key, n), id.clone());
        self.done.insert(key, Done::new(id, Some(n)));
    }

    /// The face of a set from before that the workspace still has in its archive.
    fn before(&self) -> Option<u32> {
        let now = self.face()?.n;
        self.was.keys().filter_map(|k| k.strip_prefix("portrait#")?.parse().ok()).filter(|k| *k != now).max()
    }

    /// The faces that are there since it began again.
    fn new_faces(&self) -> Vec<&Picture> {
        let chosen = self.face().map_or(0, |f| f.n);
        self.pictures.iter().filter(|p| p.what == FACE && p.n > chosen && p.kind() == Some(self.way_kind())).collect()
    }

    /// The picture that counts for this, and nothing else decides that: the chosen one, else the last
    /// one. None: it is left out, or not there. One that was made after another face does not count, and
    /// none of another kind: one set is drawn here, or made by one program.
    fn now(&self, what: &str) -> Option<&Picture> {
        if self.skips(what) || [EXTRA, ASIDE].contains(&what) {
            return None;
        }
        if what == FACE {
            return self.picture(*self.chosen.get(FACE)?);
        }
        let face = self.face()?;
        let is_in = |p: &Picture| !p.gone && !self.list.contains(&p.n) && p.of.is_none_or(|of| of == face.n);
        let fits = |p: &&Picture| same(&p.what, what) && is_in(p) && self.is_of_the_set(p);
        let chosen = self.chosen.iter().find(|(k, _)| same(k, what)).and_then(|(_, n)| self.picture(*n));
        chosen.filter(fits).or_else(|| self.pictures.iter().rev().find(fits))
    }

    /// The extra photos. They go with every face.
    fn extras(&self) -> impl Iterator<Item = &Picture> {
        self.pictures.iter().filter(|p| p.what == EXTRA && !p.gone && !self.skips(EXTRA) && !self.list.contains(&p.n))
    }

    /// Whether it is one of those that are registered with the next yes, or are already.
    fn counts(&self, p: &Picture) -> bool {
        self.now(&p.what).is_some_and(|q| q.n == p.n) || self.extras().any(|q| q.n == p.n)
    }

    fn skips(&self, what: &str) -> bool {
        self.skipped.iter().any(|s| same(s, what))
    }

    /// Whether there is a picture for this that was not made after another face. (Before a face is chosen
    /// none counts yet.)
    fn has(&self, what: &str) -> bool {
        let face = self.chosen.get(FACE);
        self.pictures.iter().any(|p| !p.gone && same(&p.what, what) && (p.of.is_none() || face.is_none() || p.of.as_ref() == face) && self.is_of_the_set(p))
    }

    /// The names of the expressions that are there, in their order.
    fn expressions(&self) -> Vec<&Picture> {
        let mut seen: Vec<&Picture> = Vec::new();
        for p in self.pictures.iter().filter(|p| !SLOTS.contains(&p.what.as_str())) {
            if let Some(now) = self.now(&p.what)
                && !seen.iter().any(|s| s.n == now.n)
            {
                seen.push(now);
            }
        }
        seen
    }

    /// All pictures that count, in the order in which they are shown.
    fn counting(&self) -> Vec<&Picture> {
        self.now(FACE).into_iter().chain(self.now(BODY)).chain(self.expressions()).chain(self.now(SCENE)).chain(self.extras()).collect()
    }

    /// What is asked for and not there yet. Of a photo of somebody nothing is made, and beside pictures of the
    /// user's own neither: they have given what they have.
    fn open(&self, places: &Places) -> Vec<String> {
        if self.face().is_none() || self.is_real() || self.way() == WAYS[1] { Vec::new() } else { self.missing(places) }
    }

    /// What of a whole set is not there. (Who came with expressions of other names needs not these three.)
    fn missing(&self, places: &Places) -> Vec<String> {
        let mut three = three(&self.lang);
        if (self.there || self.way() == WAYS[1]) && self.expressions().len() >= three.len() {
            three.clear();
        }
        let all = [BODY.to_string()].into_iter().chain(three).chain([SCENE.to_string()]);
        all.filter(|w| places.has(w) && !self.skips(w) && self.now(w).is_none()).collect()
    }

    /// What is to be registered: what it is, as `done` has it, and the picture.
    fn wanted<'s>(&'s self, places: &Places) -> Vec<(String, &'s Picture)> {
        let Some(face) = self.face() else { return Vec::new() };
        let mut all = vec![("portrait".to_string(), face)];
        let photo = face.made.as_deref() == Some(PHOTO);
        if places.reference.is_some() && !photo {
            all.push(("reference-face".into(), face));
        }
        let one = |what: &str, name: &str| self.now(what).filter(|_| places.has(what)).map(|p| (name.to_string(), p));
        all.extend(one(BODY, "reference-body"));
        if places.expression.is_some() {
            all.extend(self.expressions().into_iter().map(|p| (format!("expression-{}", p.what.to_lowercase()), p)));
        }
        all.extend(one(SCENE, SCENE));
        if places.photo.is_some() {
            all.extend(self.extras().map(|p| (format!("{EXTRA}-{}", p.n), p)));
        }
        all
    }

    /// What of it is not in the workspace.
    fn left<'s>(&'s self, places: &Places) -> Vec<(String, &'s Picture)> {
        let mut all = self.wanted(places);
        all.retain(|(k, p)| self.done.get(k).is_none_or(|d| d.n != Some(p.n)));
        // (a portrait from before is a reference too once something is made after it, and not for its own sake)
        if all.iter().all(|(k, p)| k == "reference-face" && p.there) {
            all.clear();
        }
        all
    }

    /// The workspace has some of the new set and some of the one before.
    fn is_mixed(&self) -> bool {
        let Some(face) = self.face() else { return false };
        !self.old().is_empty() && self.done.values().filter_map(|d| self.picture(d.n?)).any(|p| p.n == face.n || p.of == Some(face.n))
    }

    /// What the workspace has of a face from before: as `done` has it, and the id.
    fn old(&self) -> Vec<(String, String)> {
        let Some(face) = self.face() else { return Vec::new() };
        let of_before =
            |p: &Picture| p.what != EXTRA && if p.what == FACE { p.n != face.n } else { p.of.is_some_and(|of| of != face.n) || !self.is_of_the_set(p) };
        let all = self.done.iter().filter(|(_, d)| !d.unsure && d.n.and_then(|n| self.picture(n)).is_some_and(of_before));
        all.map(|(k, d)| (k.clone(), d.id.clone())).collect()
    }

    fn step(&self, places: &Places) -> Step {
        if !self.list.is_empty() {
            return Step::Places;
        }
        if self.is_unsaid() && self.way() != WAYS[1] {
            return Step::Origin;
        }
        if self.face().is_none() && !self.skips(FACE) {
            return if self.pictures.iter().any(|p| p.what == FACE && !p.gone) { Step::Choose } else { Step::Candidates };
        }
        if self.begins_again() {
            return Step::Again;
        }
        let open = self.open(places);
        if self.person.is_none() {
            return if open.iter().any(|w| w == BODY) && !self.body_later() { Step::Body } else { Step::Person };
        }
        if !open.is_empty() && self.paused().is_none() {
            return Step::Rest(open);
        }
        match (self.done.contains_key(PERSON), self.left(places).is_empty() && self.old().is_empty()) {
            (true, true) => Step::Done,
            (true, false) => Step::Left,
            (false, _) if self.begun => Step::Left,
            (false, _) => Step::Confirm,
        }
    }

    fn name(&self) -> String {
        self.person.as_ref().and_then(|p| p.fields.get("name")).map(value_str).unwrap_or_default()
    }

    /// What people call it while it has no name.
    fn called(&self) -> String {
        let (name, looks) = (self.name(), self.looks.chars().take(80).collect::<String>());
        if name.is_empty() { format!("\"{looks}\"") } else { name }
    }
}

/// Capitals make no other expression.
fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

// ------------------------------------------------------------------ on the disk

fn rel(n: u32) -> String {
    format!(".seogo/local/{FOLDER}/{n}")
}

fn folder(root: &Path, create: bool) -> Result<PathBuf, String> {
    txn::local_folder(root, &[FOLDER], create)
}

fn lock(root: &Path) -> Result<txn::Locked, String> {
    txn::lock_file(&folder(root, true)?.join("lock"), WAIT).map_err(|e| format!("{}; another `seogo newface` is at work, so call again", e.text))
}

fn load(root: &Path, n: u32) -> Result<State, String> {
    let path = txn::local_folder(root, &[FOLDER, &n.to_string()], false)?.join(STATE);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(format!("there is no {n}; `seogo newface show` lists them")),
        Err(e) => return Err(format!("{}: {e}", util::display_path(&path))),
    };
    let bad = |e: String| format!("{}: {e}. Its pictures are still in that folder", util::display_path(&path));
    let v: Value = serde_json::from_str(&text).map_err(|e| bad(e.to_string()))?;
    if v["v"].as_u64().is_none_or(|v| v > u64::from(VERSION)) {
        return Err(bad("a newer seogo wrote it; upgrade seogo".into()));
    }
    // (it is written back under the number in it)
    if v["number"] != n {
        return Err(bad(format!("it says that it is number {}", v["number"])));
    }
    serde_json::from_value(v).map_err(|e| bad(e.to_string()))
}

fn save(root: &Path, s: &State) -> Result<(), String> {
    let dir = txn::local_folder(root, &[FOLDER, &s.number.to_string()], true)?;
    util::replace_file(&dir.join(STATE), serde_json::to_string_pretty(s).map_err(|e| e.to_string())?.as_bytes())
}

/// The state as the workspace has it now: whoever asks what comes next reads it here.
fn opened(ws: &Workspace, places: &Places, n: u32) -> Result<State, String> {
    let mut s = load(&ws.root, n)?;
    there::agree(ws, places, &mut s);
    Ok(s)
}

/// Change one and write it down, while nobody else does.
fn change<T>(ws: &Workspace, places: &Places, n: u32, f: impl FnOnce(&mut State) -> Result<T, String>) -> Result<(State, T), String> {
    let _lock = lock(&ws.root)?;
    let mut s = opened(ws, places, n)?;
    let out = f(&mut s)?;
    save(&ws.root, &s)?;
    Ok((s, out))
}

/// The numbers that are there.
fn numbers(root: &Path) -> Vec<u32> {
    let dir = folder(root, false).ok().and_then(|d| std::fs::read_dir(d).ok());
    let mut all: Vec<u32> = dir.into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect();
    all.sort_unstable();
    all
}

/// The files of one and their size. Links are not followed.
fn files(dir: &Path) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let mut dirs = vec![(dir.to_path_buf(), String::new())];
    while let Some((d, above)) = dirs.pop() {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let (Ok(t), name) = (e.file_type(), format!("{above}{}", e.file_name().to_string_lossy())) else { continue };
            if t.is_dir() {
                dirs.push((e.path(), format!("{name}/")));
            } else {
                out.push((name, e.metadata().map_or(0, |m| m.len())));
            }
        }
    }
    out.sort();
    out
}

/// How many there are, of them unfinished, and how much they take, for `seogo doctor`.
pub(crate) fn kept(ws: &Workspace) -> Option<(usize, usize, u64)> {
    let all = numbers(&ws.root);
    let dir = folder(&ws.root, false).ok()?;
    let bytes = all.iter().flat_map(|n| files(&dir.join(n.to_string()))).map(|(_, b)| b).sum();
    let cfg = ws.config().ok();
    let places = cfg.as_ref().and_then(|c| places(c).ok());
    let finished = |n: &&u32| places.as_ref().is_some_and(|(_, p)| opened(ws, p, **n).is_ok_and(|s| s.step(p) == Step::Done && !s.waits()));
    let open = all.len() - all.iter().filter(finished).count();
    (!all.is_empty()).then_some((all.len(), open, bytes))
}

/// Whether this is a picture that [`add`] took in: the only files of seogo's own folder that may be
/// registered.
pub(crate) fn is_taken(root: &Path, path: &Path) -> bool {
    let (Ok(root), Ok(path)) = (root.canonicalize(), path.canonicalize()) else { return false };
    let Ok(rel) = path.strip_prefix(root.join(".seogo").join("local").join(FOLDER)) else { return false };
    let parts: Vec<_> = rel.iter().filter_map(|p| p.to_str()).collect();
    let [n, TAKEN, file] = parts[..] else { return false };
    let Ok(s) = n.parse().map_err(|_| String::new()).and_then(|n| load(&root, n)) else { return false };
    s.pictures.iter().any(|p| p.file == file || p.svg.as_deref() == Some(file) || p.named_apart() == file)
}

// ------------------------------------------------------------------ the commands

/// What `start` and `set` are given.
#[derive(Default)]
pub struct About {
    /// Somebody who is in the workspace already ([`there`]).
    pub id: Option<String>,
    pub looks: Option<String>,
    pub from: Option<String>,
    /// The program that makes the pictures: [`agent`].
    pub agent: Option<String>,
    pub style: Option<String>,
    pub lang: Option<String>,
    /// A JSON file with `fields` and `docs`.
    pub person: Option<PathBuf>,
}

fn looks(text: &str) -> Result<String, String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() || line.chars().count() > 500 { Err("--looks: say in one line what they look like (up to 500 characters)".into()) } else { Ok(line) }
}

fn way(from: &str) -> Result<String, String> {
    if WAYS.contains(&from) { Ok(from.into()) } else { Err(format!("--from {from:?}: use one of {}", WAYS.join(", "))) }
}

/// Whether somebody who writes in this room may do all of it. Told at the beginning, and not after
/// all pictures are drawn.
fn allowed(cfg: &Config, t: &TypeDef, new: bool, room: Option<&str>) -> Result<(), String> {
    let p = &cfg.permissions;
    let may = |role: &str| p.roles.iter().any(|r| r.name == role && (!new || r.may_write("persona", Some(&t.name))) && r.may_write("resource", None));
    let of_room = room.map(|r| p.rooms.iter().find(|g| g.room == r).map_or(&p.default_role, |g| &g.role));
    let ok = match of_room {
        Some(role) => may(role),
        None => may(&p.default_role) || p.rooms.iter().any(|g| may(&g.role)),
    };
    if ok {
        return Ok(());
    }
    let rooms: Vec<&str> = p.rooms.iter().filter(|g| may(&g.role)).map(|g| g.room.as_str()).collect();
    let there = if rooms.is_empty() { "no room here may ([permissions] in seogo.toml)".into() } else { format!("these rooms may: {}", rooms.join(", ")) };
    let what = if new { "people and pictures" } else { "pictures" };
    Err(format!("{} may not add {what}; {there}", room.map_or("nobody".into(), |r| format!("the room {r}"))))
}

/// A state with a number that nobody had, drawn here. (Under the lock, and not written down yet.)
fn begun(root: &Path, lang: String, looks: String) -> Result<State, String> {
    let file = folder(root, true)?.join(NEXT);
    let after = numbers(root).last().map_or(1, |n| n + 1);
    let number = std::fs::read_to_string(&file).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(1).max(after);
    // (first this: a number that nobody has is no harm)
    util::replace_file(&file, (number + 1).to_string().as_bytes())?;
    Ok(State {
        v: VERSION,
        number,
        started: util::now_rfc3339(),
        lang,
        looks,
        from: WAYS[0].into(),
        key: format!("newface-{}", util::random_hex()),
        next: 1,
        pictures: Vec::new(),
        chosen: BTreeMap::new(),
        skipped: BTreeSet::new(),
        person: None,
        done: BTreeMap::new(),
        begun: false,
        there: false,
        list: Vec::new(),
        was: BTreeMap::new(),
        agent: None,
        style: None,
        asked: None,
        pause: None,
        tries: 0,
        more: Map::new(),
    })
}

pub fn start(ws: &Workspace, a: &About, room: Option<&str>) -> Result<Value, String> {
    let cfg = ws.config()?;
    let (t, places) = places(&cfg)?;
    allowed(&cfg, t, a.id.is_none(), room)?;
    if let Some(id) = &a.id {
        return there::start(ws, t, &places, a, id);
    }
    can_make(t)?;
    let lang = crate::summary::text::language(a.lang.as_deref()).to_string();
    let looks = looks(a.looks.as_deref().unwrap_or_default())?;
    let style = a.style.as_deref().map(agent::style).transpose()?;
    let (from, agent) = agent::who(ws, a.from.as_deref(), a.agent.as_deref())?.unwrap_or((WAYS[0].into(), None));
    let s = {
        let _lock = lock(&ws.root)?;
        let s = State { from, agent, style, ..begun(&ws.root, lang, looks)? };
        save(&ws.root, &s)?;
        s
    };
    let mut v = answer(ws, &s, &places)?;
    let missing = places.missing(&s.lang);
    if !missing.is_empty() {
        v["note"] = json!(guide::say(&s.lang, "newface.no-place", &[("what", &missing.join(", "))]));
    }
    Ok(v)
}

pub fn set(ws: &Workspace, n: u32, a: &About) -> Result<Value, String> {
    let cfg = ws.config()?;
    let (t, places) = places(&cfg)?;
    let looks = a.looks.as_deref().map(looks).transpose()?;
    let who = agent::who(ws, a.from.as_deref(), a.agent.as_deref())?;
    let style = a.style.as_deref().map(agent::style).transpose()?;
    let not_there = |s: &State| {
        if s.done.contains_key(PERSON) {
            return Err(format!("{} is in the workspace already; change it there (workspace_guide(topic=\"person\"))", s.name()));
        }
        Ok(())
    };
    let person = match a.person.as_deref() {
        // (first: the name is taken by this very person)
        Some(p) => {
            let (s, ()) = change(ws, &places, n, |s| taken_up(ws, s))?;
            not_there(&s)?;
            Some(person(ws, t, n, p)?)
        }
        None => None,
    };
    if looks.is_none() && who.is_none() && style.is_none() && person.is_none() {
        return Err("give --person, --looks, --style, --from or --agent".into());
    }
    let (s, out) = change(ws, &places, n, |s| {
        if person.is_some() {
            taken_up(ws, s)?;
            not_there(s)?;
        }
        if let Some((from, _)) = &who {
            agent::may_make(s, from)?;
        }
        let before = (s.looks.clone(), s.style.clone());
        s.looks = looks.unwrap_or(std::mem::take(&mut s.looks));
        s.style = style.or(s.style.take());
        if before != (s.looks.clone(), s.style.clone()) {
            agent::other_looks(s);
        }
        let out = who.is_some_and(|(from, agent)| agent::turn(s, from, agent));
        s.person = person.or(s.person.take());
        Ok(out)
    })?;
    let mut v = answer(ws, &s, &places)?;
    // (whatever is there already: now pictures of the user come)
    if a.from.as_deref() == Some(WAYS[1]) && s.list.is_empty() {
        v["next"] = json!(own::bring(ws, &s, &places));
    }
    if out {
        agent::told_to_stop(ws, &s, &mut v);
    }
    Ok(v)
}

/// The person as the file says, once it is clear that the workspace takes them.
fn person(ws: &Workspace, t: &TypeDef, n: u32, file: &Path) -> Result<Person, String> {
    let dir = txn::local_folder(&ws.root, &[FOLDER, &n.to_string()], false)?;
    let path = if dir.join(file).is_file() { dir.join(file) } else { file.to_path_buf() };
    let named = util::display_path(&path);
    let len = std::fs::metadata(&path).map_err(|e| format!("{named}: {e}"))?.len();
    if len > MOST_TEXT {
        return Err(format!("{named} is too long for a card and some notes"));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{named}: {e}"))?;
    let read = serde_json::from_str::<Person>(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string());
    let p = read
        .and_then(|p| p.more.keys().next().map_or(Ok(()), |k| Err(format!("unknown field `{k}`"))).map(|()| p))
        .map_err(|e| format!("{named}: {e}. It has the form {{\"fields\": {{\"name\": \"...\"}}, \"docs\": {{\"<document>\": \"<text>\"}}}}"))?;
    name_is_free(ws, t, &p)?;
    write::can_create(ws, &t.name, &p.fields, &p.docs).map_err(|e| format!("{named}: {e}"))?;
    Ok(p)
}

fn name_is_free(ws: &Workspace, t: &TypeDef, p: &Person) -> Result<(), String> {
    let s = ws.snapshot()?;
    let Some(field) = crate::graph::name_field(t) else { return Ok(()) };
    let name = p.fields.get(field).map(value_str).unwrap_or_default();
    let has = |n: &crate::graph::Node| crate::pack::same_name(&n.get_str(field)) == crate::pack::same_name(&name);
    match s.graph.of_type(&t.name).find(|(_, n)| !name.trim().is_empty() && has(n)) {
        Some((i, _)) => Err(format!("somebody is called {name} already: {}. Choose another name", persona::names(&s.graph, &[i]))),
        None => Ok(()),
    }
}

/// The name of what a picture is for, as the state has it. In the language of the user the words for
/// the slots are no expressions.
fn what_of(word: &str) -> Result<String, String> {
    let is = |slot: &&&str| same(word, slot) || guide::languages().any(|l| same(word, &label(l, slot)));
    if let Some(slot) = SLOTS.iter().find(is) {
        return Ok((*slot).into());
    }
    if same(word, "expressions") || word.parse::<u32>().is_ok() {
        return Err(format!("{word}: a picture is for face, body, scene, photo (an extra one), none (kept aside) or the name of one expression"));
    }
    faces::expression(word)
}

/// The file that somebody names: one in the folder of this one, or any that may be registered.
fn given(ws: &Workspace, rc: &ResourcesConfig, n: u32, file: &str) -> Result<PathBuf, String> {
    let dir = txn::local_folder(&ws.root, &[FOLDER, &n.to_string()], false)?;
    // (by its name there, or as seen from the folder that the commands run in)
    let own = [PathBuf::from(file), dir.join(file), ws.root.join(file)].into_iter().skip(usize::from(!Path::new(file).is_absolute()));
    let own = own.into_iter().find(|p| p.is_file()).unwrap_or_else(|| dir.join(file));
    let inside = || Some(own.canonicalize().ok()?.starts_with(dir.canonicalize().ok()?));
    let Ok(m) = std::fs::symlink_metadata(&own) else { return refused(ws, rc, n, file) };
    if !m.is_file() || inside() != Some(true) {
        return refused(ws, rc, n, file);
    }
    if m.len() > rc.max_bytes {
        return Err(format!("{file}: {}", write::too_big(m.len(), rc.max_bytes)));
    }
    Ok(own)
}

fn refused(ws: &Workspace, rc: &ResourcesConfig, n: u32, file: &str) -> Result<PathBuf, String> {
    write::import_path(ws, rc, file).map_err(|e| format!("{e}. Nothing was taken in. A file from elsewhere: copy it into {}/ first", rel(n)))
}

/// A face is none before somebody said this.
const UNSAID: &str =
    "say with --made whether it is drawn, generated or a photo of a real person: of a real person nothing is drawn. Ask the user when that is not clear";

struct New {
    what: String,
    webp: Vec<u8>,
    svg: Option<Vec<u8>>,
    text: String,
    square: Option<faces::Square>,
    made: Option<String>,
    /// The request of a program for pictures that it lies with.
    request: Option<u32>,
}

impl New {
    /// The user's own, as [`Picture::kind`] has it.
    fn is_own(&self) -> bool {
        self.svg.is_none() && self.request.is_none()
    }
}

/// One for all, or one for each.
fn nth<T: Clone>(all: &[T], i: usize, of: usize, what: &str) -> Result<Option<T>, String> {
    match all.len() {
        0 => Ok(None),
        1 => Ok(Some(all[0].clone())),
        n if n == of => Ok(Some(all[i].clone())),
        n => Err(format!("{n} times {what} for {of} files: give it once for all, or once for each")),
    }
}

fn read(ws: &Workspace, rc: &ResourcesConfig, n: u32, (what, file): &(String, String), square: Option<&[u32]>, made: Option<&str>) -> Result<New, String> {
    let what = what_of(what)?;
    let source = given(ws, rc, n, file)?;
    let (from, out) = (Incoming::new(ws)?, Incoming::new(ws)?);
    let io = |e: std::io::Error| format!("{file}: {e}");
    // (that is where it is from, whatever somebody says: the mark of its maker in the file is gone below)
    let request = agent::request_of(ws, n, &source);
    if request.is_some() {
        agent::small_enough(&source).map_err(|e| format!("{file}: {e}"))?;
    }
    let data = std::fs::read(&source).map_err(io)?;
    let svg = convert::is_svg(&data);
    if svg {
        crate::svg::small_enough(data.len() as u64).map_err(|e| format!("{file}: {e}"))?;
    }
    if request.is_some() && svg {
        return Err(format!("{file}: an SVG is no picture of a program for pictures"));
    }
    let made = if request.is_some() { Some("generated".to_string()) } else { pictures::made(made, svg)?.map(String::from) };
    util::write_new_file(&from.abs, &data).map_err(io)?;
    convert::shown(&from.abs, &out.abs, rc.max_bytes).map_err(|e| format!("{file}: {e}"))?;
    let webp = std::fs::read(&out.abs).map_err(io)?;
    let square = square.filter(|s| !s.is_empty()).map(|s| faces::square(s, convert::shape(&webp))).transpose()?;
    if what == FACE && made.is_none() {
        return Err(format!("{file}: {UNSAID}"));
    }
    Ok(New { what, webp, svg: svg.then_some(data), text: String::new(), square, made, request })
}

/// What [`add`] is told about the pictures: each once for all of them, or once for each.
#[derive(Default)]
pub struct Take {
    pub text: Vec<String>,
    /// An empty one: this picture needs none.
    pub face: Vec<Vec<u32>>,
    pub made: Vec<String>,
    /// The agent found the places, and the user did not hear them yet ([`Step::Places`]).
    pub suggested: bool,
    /// The number of a picture that this one corrects, and that nobody saw yet. It keeps the number, for
    /// the user counts what they are shown. The files of the one before stay until [`remove`].
    pub instead: Option<u32>,
}

/// Put pictures that were read into the folder and the state. Returns their numbers. `late`: they were asked
/// for before, after this face; what the user said since then stands.
/// `suggested`: nothing that was decided changes before the user says yes.
fn put(ws: &Workspace, s: &mut State, new: Vec<New>, instead: Option<u32>, late: Option<Option<u32>>, suggested: bool) -> Result<Vec<u32>, String> {
    if s.pictures.len() + new.len() > MOST {
        return Err(format!("{} has {} pictures, and {MOST} is the most", s.number, s.pictures.len()));
    }
    let dir = txn::local_folder(&ws.root, &[FOLDER, &s.number.to_string(), TAKEN], true)?;
    let mut ids = Vec::new();
    for p in new {
        // (an expression keeps the way it was written first)
        let what = s.pictures.iter().find(|q| same(&q.what, &p.what)).map_or(p.what, |q| q.what.clone());
        let before = instead.map(|k| s.corrected(k, &what)).transpose()?;
        let (id, tries) = before.as_ref().map_or((s.next, 0), |b| (b.n, b.tries + 1));
        let plain = SLOTS.into_iter().find(|slot| *slot == what).unwrap_or(ResourceKind::EXPRESSION);
        // (another name for another picture: a chat may keep the old one)
        let again = if tries == 0 { String::new() } else { format!("-{}", tries + 1) };
        let file = |ending: &str| format!("{id}-{plain}{again}.{ending}");
        util::replace_file(&dir.join(file("webp")), &p.webp)?;
        if let Some(svg) = &p.svg {
            util::replace_file(&dir.join(file("svg")), svg)?;
        }
        if late.is_none() && !suggested {
            s.skipped.retain(|k| !same(k, &what));
        }
        let now = s.face().map(|f| f.n);
        let of = late.unwrap_or(now).filter(|_| ![FACE, EXTRA, ASIDE].contains(&what.as_str()));
        if what != FACE && of == now && !suggested {
            s.chosen.retain(|k, _| !same(k, &what));
        }
        let new = Picture {
            n: id,
            tries,
            what,
            file: file("webp"),
            sha256: txn::sha256(&p.webp),
            svg: p.svg.as_ref().map(|_| file("svg")),
            text: p.text,
            square: p.square,
            by: p.request.map(|_| agent::maker(s)),
            made: p.made,
            of,
            there: false,
            gone: false,
            more: Map::new(),
        };
        match s.pictures.iter_mut().find(|q| q.n == id) {
            Some(q) => *q = new,
            None => {
                s.pictures.push(new);
                s.next += 1;
            }
        }
        ids.push(id);
    }
    let many = s.expressions().len();
    if many > faces::MOST_EXPRESSIONS {
        return Err(format!("that would be {many} expressions, and {} is the most", faces::MOST_EXPRESSIONS));
    }
    Ok(ids)
}

/// Take pictures in: `all` are (what it is for, file). Either all of them, or none.
pub fn add(ws: &Workspace, n: u32, all: &[(String, String)], a: &Take) -> Result<Value, String> {
    let cfg = ws.config()?;
    let (_, places) = places(&cfg)?;
    let lang = load(&ws.root, n)?.lang;
    if all.is_empty() || all.len() > AT_ONCE {
        return Err(format!("give 1 to {AT_ONCE} pictures, as face=a.svg"));
    }
    if a.instead.is_some() && all.len() > 1 {
        return Err("--instead is for one picture".into());
    }
    let mut new = Vec::new();
    for (i, one) in all.iter().enumerate() {
        let square = nth(&a.face, i, all.len(), "--face")?;
        let made = nth(&a.made, i, all.len(), "--made")?;
        let mut p = read(ws, places.rc, n, one, square.as_deref(), made.as_deref())?;
        p.text = nth(&a.text, i, all.len(), "--text")?.map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
        if !places.has(&p.what) {
            return Err(guide::say(&lang, "newface.no-place", &[("what", &p.what)]));
        }
        if a.suggested && !p.is_own() {
            return Err(format!("--suggested is for pictures of the user's own, and {} is none", one.1));
        }
        new.push(p);
    }
    let (s, ids) = change(ws, &places, n, |s| {
        if s.is_real() && new.iter().any(|p| !p.is_own() && (p.what != FACE || s.done.contains_key(PERSON))) {
            return Err(format!("the portrait of {n} is a photo of a real person: nothing is drawn or made for them, only pictures of their own are taken"));
        }
        agent::of_the_last_request(s, new.iter().filter_map(|p| p.request))?;
        let maker = agent::maker(s);
        let kind = |p: &New| if p.svg.is_some() { Some(WAYS[0]) } else { p.request.map(|_| maker.as_str()) };
        if let Some(set) = s.kind()
            && new.iter().any(|p| p.what != FACE && kind(p).is_some_and(|k| k != set))
        {
            return Err(agent::one_kind(ws, s));
        }
        let said = s.way() == WAYS[1] && !a.suggested && new.iter().filter(|p| p.what == FACE && p.is_own()).count() == 1;
        let ids = put(ws, s, new, a.instead, None, a.suggested)?;
        if a.suggested {
            s.list.extend(&ids);
        } else if said {
            // (the only one, and a picture of their own: they have chosen it)
            own::settle(s, &ids);
        }
        own::no_twins(s)?;
        txn::fault::run("newface_add");
        Ok(ids)
    })?;
    let mut v = answer(ws, &s, &places)?;
    v["added"] = s.pictures.iter().filter(|p| ids.contains(&p.n)).map(|p| told(ws, &s, p)).collect();
    Ok(v)
}

pub fn choose(ws: &Workspace, n: u32, k: u32, text: Option<&str>, square: Option<&[u32]>) -> Result<Value, String> {
    let cfg = ws.config()?;
    let (_, places) = places(&cfg)?;
    let (s, out) = change(ws, &places, n, |s| {
        let have = || s.pictures.iter().map(|p| p.n.to_string()).collect::<Vec<_>>().join(", ");
        let i = s.pictures.iter().position(|p| p.n == k).ok_or_else(|| format!("there is no picture {k}; there are {}", have()))?;
        if s.list.contains(&k) {
            return Err(format!("the place of picture {k} has no yes yet: seogo newface place {n}"));
        }
        // (what would not count is not taken without a word)
        if let Some(face) = s.face().filter(|_| s.pictures[i].what != FACE)
            && (s.pictures[i].of.is_some_and(|of| of != face.n) || !s.is_of_the_set(&s.pictures[i]))
        {
            return Err(format!("picture {k} goes with another face than {}; choose that face first", face.n));
        }
        let p = &mut s.pictures[i];
        if let Some(t) = text {
            p.text = t.split_whitespace().collect::<Vec<_>>().join(" ");
        }
        if let Some(f) = square {
            let shape = faces::shape(&ws.root.join(rel(n)).join(TAKEN).join(&p.file));
            p.square = Some(faces::square(f, shape)?);
        }
        p.gone = false;
        let what = p.what.clone();
        // (back to a set from before: what was left out of the one after it was not meant for this one)
        let back = |x: &str| {
            what == FACE && s.pictures.iter().any(|p| p.of == Some(k) && same(&p.what, x) && s.was.keys().any(|w| w.ends_with(&State::was_key("", p.n))))
        };
        let back: Vec<String> = s.skipped.iter().filter(|x| s.chosen.get(FACE) != Some(&k) && back(x)).cloned().collect();
        s.skipped.retain(|x| !same(x, &what) && !back.contains(x));
        s.chosen.retain(|x, _| !same(x, &what));
        s.chosen.insert(what, k);
        own::no_twins(s)?;
        Ok(agent::follow(ws, s, k))
    })?;
    let mut v = answer(ws, &s, &places)?;
    if out {
        agent::told_to_stop(ws, &s, &mut v);
    }
    Ok(v)
}

pub fn skip(ws: &Workspace, n: u32, what: &[String]) -> Result<Value, String> {
    let cfg = ws.config()?;
    let (_, places) = places(&cfg)?;
    let all_of_them = |w: &str| same(w, "expressions") || guide::languages().any(|l| same(w, &label(l, "expressions")));
    let (s, stay) = change(ws, &places, n, |s| {
        let mut stay = false;
        for w in what {
            if all_of_them(w) {
                // (one that is there may be the user's own, so it takes its name to leave it out)
                let open: Vec<String> = three(&s.lang).into_iter().filter(|e| !s.has(e)).collect();
                s.skipped.extend(open);
                stay = true;
            } else {
                s.skipped.insert(what_of(w)?);
            }
        }
        Ok(stay)
    })?;
    let mut v = answer(ws, &s, &places)?;
    let there: BTreeSet<&str> = s.pictures.iter().map(|p| p.what.as_str()).filter(|w| !SLOTS.contains(w) && !s.skips(w) && s.has(w)).collect();
    let there: Vec<&str> = there.into_iter().collect();
    if stay && !there.is_empty() {
        v["note"] = json!(guide::say(&s.lang, "newface.stay", &[("names", &there.join(", ")), ("n", &n.to_string()), ("args", &there.join(" "))]));
    }
    Ok(v)
}

/// One, or all that are there.
pub fn show(ws: &Workspace, n: Option<u32>) -> Result<Value, String> {
    let cfg = ws.config()?;
    let (_, places) = places(&cfg)?;
    if let Some(n) = n {
        let s = opened(ws, &places, n)?;
        let mut v = answer(ws, &s, &places)?;
        v["pictures"] = s.pictures.iter().map(|p| told(ws, &s, p)).collect();
        v["person"] = json!(s.person);
        return Ok(v);
    }
    let dir = folder(&ws.root, false)?;
    let one = |n: u32| {
        let size = util::size_text(files(&dir.join(n.to_string())).iter().map(|(_, b)| b).sum());
        match opened(ws, &places, n) {
            Ok(s) => {
                let mut v = json!({"number": n, "who": s.called(), "looks": s.looks, "started": s.started, "step": s.step(&places).name(), "pictures": s.pictures.len(), "size": size});
                if s.waits() {
                    v["being_made"] = json!(true);
                }
                v
            }
            Err(e) => json!({"number": n, "error": e, "size": size}),
        }
    };
    Ok(json!({"ok": true, "all": numbers(&ws.root).into_iter().map(one).collect::<Vec<_>>(), "people": there::people(ws, &places)?}))
}

/// Delete one with all of its pictures. Without the code it only says what would go.
pub fn remove(ws: &Workspace, n: u32, code: Option<&str>) -> Result<Value, String> {
    let _lock = lock(&ws.root)?;
    let dir = txn::local_folder(&ws.root, &[FOLDER, &n.to_string()], false)?;
    if !numbers(&ws.root).contains(&n) {
        return Err(format!("there is no {n}; `seogo newface show` lists them"));
    }
    let all = files(&dir);
    let want = txn::sha256(format!("{n} {all:?}").as_bytes())[..8].to_string();
    let size = util::size_text(all.iter().map(|(_, b)| b).sum());
    if code != Some(&want) {
        let mut s = load(&ws.root, n).ok();
        if let Some(s) = &mut s {
            taken_up(ws, s)?;
        }
        let note = match (&s, code) {
            (_, Some(_)) => "there is something else in it now: show this, and ask again",
            (Some(s), _) if s.done.contains_key(PERSON) && agent::owed(ws, s) => {
                "what is registered has copies of its own and stays; but pictures are still missing, and they can only be made from this record: say so, and delete nothing of it by hand"
            }
            (Some(s), _) if s.done.contains_key(PERSON) => "what is registered has copies of its own and stays",
            _ => "nothing of it is registered: all of it would be gone",
        };
        let next = format!("after a yes of the user: seogo newface remove {n} --confirm {want}");
        return Ok(json!({"ok": false, "would_delete": all.len(), "size": size, "who": s.map(|s| s.called()), "note": note, "confirm": want, "next": next}));
    }
    std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", util::display_path(&dir)))?;
    // (the small faces of its pictures)
    faces::forget(&ws.root, &format!("{}/{TAKEN}/", rel(n)));
    Ok(json!({"ok": true, "deleted": all.len(), "size": size}))
}

// ------------------------------------------------------------------ into the workspace

/// Runs one tool with these arguments. Returns (whether it is an error, its text).
pub type Call<'a> = &'a mut dyn FnMut(&str, Map<String, Value>) -> Result<(bool, String), String>;

/// Who registers, as the tools take it.
#[derive(Default)]
pub struct Who {
    pub actor: String,
    pub room: Option<String>,
    pub room_token: Option<String>,
    /// For the call that waits for a confirmation.
    pub confirm: Option<String>,
}

/// The file is there already, as somebody of this kind: from a run whose number nobody knows any more. `status`:
/// in use, or in the archive.
fn found(ws: &Workspace, kind: &ResourceKind, owner: &str, p: &Picture, status: &str) -> Option<String> {
    let s = ws.snapshot().ok()?;
    let rc = s.cfg.resources.as_ref()?;
    let is = |n: &crate::graph::Node| {
        n.get_str("kind") == kind.name
            && n.get_str("owner") == owner
            && n.get_str("sha256") == p.sha256
            && n.get_str("status") == status
            && (SLOTS.contains(&p.what.as_str()) || same(&n.get_str(ResourceKind::EXPRESSION), &p.what))
    };
    s.graph.of_type(&rc.node_type).find(|(_, n)| is(n)).map(|(_, n)| n.id.clone())
}

/// The id that an answer names, also the one of an answer that only the audit log has.
fn id_of(v: &Value) -> Option<String> {
    let said = [&v["id"], &v["already"]["id"]].into_iter().find_map(Value::as_str).map(String::from);
    said.or_else(|| Some(v["targets"][0].as_str()?.rsplit(':').next()?.to_string()))
}

/// What a call came to. An error: nobody knows yet whether it wrote.
enum Came {
    Id(String),
    /// Nothing was written yet: what the answer says.
    Waits(Value),
    /// Nothing was written, and why.
    No(String),
}

fn number_of_person(s: &State) -> String {
    format!("{}-person", s.key)
}

/// The id of what the call with this number wrote. None: nothing, and the number may be used again, also by
/// somebody else or with another code ([`requests::came_of`]).
fn came_of(ws: &Workspace, number: &str) -> Result<Option<String>, String> {
    let Some(v) = requests::came_of(ws, number)? else { return Ok(None) };
    id_of(&v).map(Some).ok_or_else(|| format!("the answer to {number} names no id: {v}"))
}

/// Look whether a registration that was broken off made the person.
fn taken_up(ws: &Workspace, s: &mut State) -> Result<(), String> {
    if s.begun && !s.done.contains_key(PERSON) {
        match came_of(ws, &number_of_person(s))? {
            Some(id) => drop(s.done.insert(PERSON.into(), Done::new(id, None))),
            None => s.begun = false,
        }
    }
    Ok(())
}

/// Somebody who was registered, as the workspace has them now.
fn now_there(ws: &Workspace, id: &str) -> Option<(std::sync::Arc<crate::store::Snapshot>, usize)> {
    let s = ws.snapshot().ok()?;
    let ty = guide::person_type(&s.cfg)?.name.clone();
    let i = s.graph.of_type(&ty).find(|(_, p)| p.id == id)?.0;
    Some((s, i))
}

/// Whether they have another file of this kind with the name of this picture. (The numbers begin again when a
/// record was deleted, and the files from then are still there.)
fn name_is_taken(ws: &Workspace, kind: &ResourceKind, owner: &str, p: &Picture) -> bool {
    let Ok(s) = ws.snapshot() else { return false };
    let Some(rc) = &s.cfg.resources else { return false };
    let is = |n: &crate::graph::Node| {
        n.get_str("kind") == kind.name && n.get_str("owner") == owner && Path::new(&n.get_str("path")).file_stem() == Path::new(&p.file).file_stem()
    };
    s.graph.of_type(&rc.node_type).any(|(_, n)| is(n))
}

/// Whether the workspace has this file in use, or in its archive. None: it has it no more.
fn in_use(ws: &Workspace, id: &str) -> Option<bool> {
    let s = ws.snapshot().ok()?;
    let ty = &s.cfg.resources.as_ref()?.node_type;
    match s.graph.nodes[s.graph.node(ty, id)?].get_str("status").as_str() {
        "active" => Some(true),
        "purged" => None,
        _ => Some(false),
    }
}

/// Put the person and all pictures that count into the workspace. What is there already is left out, and what
/// is there of a face from before goes into the archive: else somebody would answer with two faces.
/// It stops at the first thing that does not work, and the same command goes on from there.
pub fn register(ws: &Workspace, n: u32, who: &Who, call: Call) -> Result<Value, String> {
    let cfg = ws.config()?;
    let (t, places) = places(&cfg)?;
    let locked = lock(&ws.root)?;
    let mut s = opened(ws, &places, n)?;
    taken_up(ws, &mut s)?;
    allowed(&cfg, t, !s.done.contains_key(PERSON), who.room.as_deref())?;
    save(&ws.root, &s)?;
    if s.waits() {
        return Err(format!(
            "{n}: pictures are being made, and the ones before would be registered. `seogo newface take {n}` first. When the user does not want to wait for them: `seogo newface take {n} --why cancelled`"
        ));
    }
    match s.step(&places) {
        Step::Places => return Err(format!("{n}: the user has not said yes to the places yet; after it `seogo newface place {n}`, with what they changed")),
        Step::Confirm | Step::Left | Step::Done => {}
        Step::Rest(open) => {
            return Err(format!("{n}: not there yet: {}. Add them, or leave them out: seogo newface skip {n} <which>", open.join(", ")));
        }
        _ => return Err(format!("{n}: the picture or the person is not decided yet; `seogo newface show {n}` says what comes next")),
    }
    let mut confirm = who.confirm.clone();
    let mut ask = |tool: &str, id: &str, mut args: Map<String, Value>| -> Result<Came, String> {
        // (from a run that was broken off)
        if let Some(id) = came_of(ws, id)? {
            return Ok(Came::Id(id));
        }
        args.insert("actor".into(), json!(who.actor));
        for (k, v) in [("room", &who.room), ("room_token", &who.room_token)] {
            args.extend(v.as_ref().map(|v| (k.to_string(), json!(v))));
        }
        args.insert("request_id".into(), json!(id));
        args.extend(confirm.take().map(|c| ("confirm".to_string(), json!(c))));
        // (these two say it only in the call)
        let given = args.get("id").filter(|_| ["resource_update", "resource_delete"].contains(&tool)).map(value_str);
        let (is_error, text) = call(tool, args)?;
        let v: Value = serde_json::from_str(&text).unwrap_or_default();
        if is_error {
            let why = v["error"]["message"].as_str().map_or(text, String::from);
            return Ok(came_of(ws, id).map_err(|e| format!("{why} ({e})"))?.map_or(Came::No(why), Came::Id));
        }
        if v.get("confirmation_required").is_some() {
            return Ok(Came::Waits(v));
        }
        given.or_else(|| id_of(&v)).map(Came::Id).ok_or_else(|| format!("{tool} answered without an id: {text}"))
    };
    let mut new = Vec::new();
    let stopped = |ws: &Workspace, s: &State, new: &[Value], what: &str, why: Result<Came, String>| -> Result<Value, String> {
        let mut v = answer(ws, s, &places)?;
        (v["ok"], v["registered"], v["stopped_at"]) = (json!(false), json!(new), json!(what));
        match why {
            Ok(Came::Waits(waits)) => v["waits"] = waits,
            Ok(Came::Id(_)) => {}
            Ok(Came::No(e)) | Err(e) => v["error"] = json!(e),
        }
        Ok(v)
    };
    if !s.done.contains_key(PERSON) {
        let p = s.person.clone().ok_or("no person")?;
        name_is_free(ws, t, &p)?;
        s.begun = true;
        save(&ws.root, &s)?;
        let args = json!({"type": t.name, "fields": p.fields, "docs": p.docs}).as_object().cloned().unwrap_or_default();
        let id = match ask("node_create", &number_of_person(&s), args) {
            Ok(Came::Id(id)) => id,
            other => {
                // (where it is clear that nothing was written, the name and the card can still be changed)
                s.begun = other.is_err();
                save(&ws.root, &s)?;
                return stopped(ws, &s, &new, PERSON, other);
            }
        };
        txn::fault::run("newface_person");
        new.push(json!({"what": PERSON, "id": id}));
        s.done.insert(PERSON.into(), Done::new(id, None));
        save(&ws.root, &s)?;
    }
    let owner = s.done[PERSON].id.clone();
    let left: Vec<(String, Picture)> = s.left(&places).into_iter().map(|(k, p)| (k, p.clone())).collect();
    if !left.is_empty() && now_there(ws, &owner).is_none_or(|(now, i)| persona::ended(&now.cfg, &now.graph.nodes[i])) {
        return Err(format!(
            "{} ({owner}) was registered and is not here any more, so they get no pictures. Somebody who left can come back: workspace_guide(topic=\"person\")",
            s.name()
        ));
    }
    for (key, p) in left {
        let kind = places.kind_of(&key, &p).ok_or("its kind is gone from seogo.toml")?;
        let name = (!SLOTS.contains(&p.what.as_str())).then_some(p.what.as_str());
        let mut source = format!("{}/{TAKEN}/{}", rel(n), p.source());
        let known = s.was.get(&State::was_key(&key, p.n)).filter(|id| in_use(ws, id).is_some()).cloned();
        let archived = || found(ws, kind, &owner, &p, "archived").filter(|_| kind.one_each());
        let came = match known.or_else(|| found(ws, kind, &owner, &p, "active")).or_else(archived) {
            Some(id) => Ok(Came::Id(id)),
            None if !is_as_taken(&ws.root.join(rel(n)).join(TAKEN), &p) => {
                Ok(Came::No(format!("the file of picture {} is not there, or is another one now. Add it again, or leave it out", p.n)))
            }
            None => {
                if !kind.one_each() && name_is_taken(ws, kind, &owner, &p) {
                    let other = format!("{}/{TAKEN}/{}", rel(n), p.named_apart());
                    std::fs::copy(ws.root.join(&source), ws.root.join(&other)).map_err(|e| format!("{other}: {e}"))?;
                    source = other;
                }
                let mut args = json!({"id": owner, "kind": kind.name, "source": source, "text": text_of(&s, &key, &p), "checked": true});
                if let Some(made) = &p.made {
                    args["made"] = json!(made);
                }
                if let Some(f) = p.square.filter(|_| key == "portrait" || name.is_some()) {
                    args["face"] = json!(f);
                }
                if let Some(e) = name {
                    args["fields"] = json!({ResourceKind::EXPRESSION: e});
                }
                let args = args.as_object().cloned().unwrap_or_default();
                let mut number = format!("{}-{}", s.key, number_of(&key, p.n));
                // (what that one wrote was deleted for good since)
                if came_of(ws, &number)?.is_some_and(|id| in_use(ws, &id).is_none()) {
                    number = format!("{number}-{}", util::random_hex());
                }
                ask("resource_register", &number, args)
            }
        };
        // (back to a face from before: its pictures are in the archive)
        let came = match came {
            Ok(Came::Id(id)) if in_use(ws, &id) == Some(false) => {
                let args = json!({"id": id, "status": "active"}).as_object().cloned().unwrap_or_default();
                ask("resource_update", &format!("{}-back-{}", s.key, util::random_hex()), args)
            }
            other => other,
        };
        match came {
            Ok(Came::Id(id)) => {
                txn::fault::run("newface_picture");
                // (one place has one picture, whether the face is another one or not)
                let before = s.done.get(&key).filter(|d| d.id != id && !d.unsure).map(|d| d.id.clone());
                if let Some(before) = before
                    && let Some(why) = archive(ws, &s, &before, &mut ask)
                {
                    return stopped(ws, &s, &new, &key, why);
                }
                new.push(json!({"what": key, "picture": p.n, "id": id}));
                s.has_now(key, id, p.n);
                save(&ws.root, &s)?;
            }
            other => return stopped(ws, &s, &new, &key, other),
        }
    }
    for (key, id) in s.old() {
        if let Some(why) = archive(ws, &s, &id, &mut ask) {
            return stopped(ws, &s, &new, &key, why);
        }
        s.done.remove(&key);
        save(&ws.root, &s)?;
    }
    // (that takes its time on a busy PC, and nobody has to wait for it)
    drop(locked);
    if let Some((now, i)) = now_there(ws, &owner) {
        faces::prepare(&ws.root, &now.cfg, &now.graph, &now.graph.nodes[i]);
    }
    let mut v = answer(ws, &s, &places)?;
    (v["id"], v["registered"]) = (json!(owner), json!(new));
    Ok(v)
}

/// Calls one tool with a request number of its own.
type Ask<'a> = &'a mut dyn FnMut(&str, &str, Map<String, Value>) -> Result<Came, String>;

/// Take a picture of a face from before out of use. Its file stays. None: done; else why not.
fn archive(ws: &Workspace, s: &State, id: &str, ask: Ask) -> Option<Result<Came, String>> {
    if in_use(ws, id) != Some(true) {
        return None;
    }
    let args = json!({"id": id, "reason": "another picture has its place"}).as_object().cloned().unwrap_or_default();
    match ask("resource_delete", &format!("{}-old-{}", s.key, util::random_hex()), args) {
        Ok(Came::Id(_)) => None,
        why => Some(why),
    }
}

/// The end of a request number. (It takes no letters of other languages.)
fn number_of(key: &str, n: u32) -> String {
    let kind = if SLOTS.contains(&key) || !key.starts_with("expression-") { key } else { ResourceKind::EXPRESSION };
    format!("{kind}-{n}")
}

fn is_as_taken(dir: &Path, p: &Picture) -> bool {
    std::fs::read(dir.join(&p.file)).is_ok_and(|b| txn::sha256(&b) == p.sha256) && p.svg.as_ref().is_none_or(|svg| dir.join(svg).is_file())
}

/// What a picture shows, for those who speak of it without opening it.
fn text_of(s: &State, key: &str, p: &Picture) -> String {
    let face = s.face().map(|f| f.text.as_str()).filter(|t| !t.is_empty()).unwrap_or(&s.looks);
    let own = if p.text.is_empty() { face } else { &p.text };
    match key {
        "portrait" => own.to_string(),
        "reference-face" => format!("{}: {own}", label(&s.lang, FACE)),
        "reference-body" => format!("{}: {own}", label(&s.lang, BODY)),
        _ if [SCENE, EXTRA].contains(&key) || p.what == EXTRA => own.to_string(),
        _ => format!("{}: {own}", p.what),
    }
}

// ------------------------------------------------------------------ what comes next, in words

/// A picture, for the agent that looks at it and shows it.
fn told(ws: &Workspace, s: &State, p: &Picture) -> Value {
    let rel = format!("{}/{TAKEN}/{}", rel(s.number), p.file);
    let abs = ws.root.join(&rel);
    let mut v = json!({"number": p.n, "what": p.what, "picture": util::slash_path(&abs), "show": faces::line(&p.n.to_string(), &abs)});
    if ![BODY, SCENE, EXTRA, ASIDE].contains(&p.what.as_str()) {
        // (that of the plain face, for one that is as large: as it will be when it is registered)
        let as_large = |f: &&Picture| p.what != FACE && faces::shape(&abs) == faces::shape(&abs.with_file_name(&f.file));
        let square = p.square.or_else(|| s.face().filter(as_large).and_then(|f| f.square));
        v["small_face"] = json!(faces::small_in(&ws.root, &rel, square, convert::SMALL_PATIENT).map(|p| util::slash_path(&p)));
    }
    if p.is_own() {
        own::measured(s, p, &abs, &mut v);
    }
    if s.counts(p) {
        v["counts"] = json!(true);
    }
    v
}

fn answer(ws: &Workspace, s: &State, places: &Places) -> Result<Value, String> {
    let step = s.step(places);
    Ok(json!({"ok": true, "number": s.number, "step": step.name(), "next": next(ws, s, places, &step)?}))
}

/// The pictures of a list, each with its number and its line.
fn lines<'p>(ws: &Workspace, s: &State, all: impl Iterator<Item = &'p Picture>) -> String {
    let line = |p: &Picture| {
        let abs = ws.root.join(rel(s.number)).join(TAKEN).join(&p.file);
        format!("- {}, {}: `{}`", p.n, label(&s.lang, &p.what), faces::line(&p.n.to_string(), &abs))
    };
    all.map(line).collect::<Vec<_>>().join("\n")
}

/// The text of a step, with the values of this one.
fn next(ws: &Workspace, s: &State, places: &Places, step: &Step) -> Result<String, String> {
    /// How many candidates are named again: the last ones.
    const NAMED: usize = 9;
    let (l, n) = (s.lang.as_str(), s.number.to_string());
    let dir = format!("{}/", util::slash_path(&ws.root.join(rel(s.number))));
    let of_step = match step {
        Step::Choose => {
            let all: Vec<&Picture> = s.pictures.iter().filter(|p| p.what == FACE && !p.gone).collect();
            lines(ws, s, all[all.len().saturating_sub(NAMED)..].iter().copied())
        }
        Step::Again => lines(ws, s, s.new_faces().into_iter()),
        Step::Places => own::list(ws, s),
        Step::Origin => lines(ws, s, s.face().into_iter()),
        // (the chosen face is the portrait and a reference)
        Step::Left => {
            let left: BTreeSet<u32> = s.left(places).iter().map(|(_, p)| p.n).collect();
            lines(ws, s, s.counting().into_iter().filter(|p| left.contains(&p.n) && !p.there))
        }
        _ => lines(ws, s, s.counting().into_iter()),
    };
    let svg = s.face().and_then(|f| f.svg.as_ref()).map(|f| format!("{TAKEN}/{f}")).unwrap_or_default();
    let open = if let Step::Rest(open) = step { open.clone() } else { s.open(places) };
    let (names, slots): (Vec<&String>, Vec<&String>) = open.iter().partition(|w| !SLOTS.contains(&w.as_str()));
    let args: Vec<String> = names.iter().enumerate().map(|(i, e)| format!("{e}=e{}.svg", i + 1)).collect();
    // (drawn after an SVG: a picture of another kind has none to change)
    let from = s.way();
    let way = if from == WAYS[0] && svg.is_empty() { format!("{from}-after") } else { from.to_string() };
    let way = |part: &str, values: &[(&str, &str)]| {
        let name = format!("newface.{part}.{way}");
        let name = if guide::parts("en").contains(&name.as_str()) { name } else { format!("newface.{part}.{from}") };
        guide::say(l, &name, values)
    };
    let cfg = ws.config()?;
    let room = if guide::with_room(&cfg, "person") { format!(" {}", guide::say(l, "newface.room-option", &[])) } else { String::new() };
    let base = [("n", n.as_str()), ("room", &room), ("dir", &dir), ("pictures", &of_step), ("looks", &s.looks), ("svg", &svg)];
    let with = |more: &[(&str, &str)]| -> Vec<(String, String)> { base.iter().chain(more).map(|(k, v)| (k.to_string(), v.to_string())).collect() };
    let say = |part: &str, more: &[(&str, &str)]| {
        let values = with(more);
        guide::say(l, part, &values.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>())
    };
    let draw = |part: &str, more: &[(&str, &str)]| {
        let values = with(more);
        way(part, &values.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>())
    };
    let person = || -> Result<String, String> {
        // (a brace in a text of the guide is a place to fill in)
        let form = "`{\"fields\": {\"name\": \"...\"}, \"docs\": {\"<document>\": \"<text>\"}}`";
        let t = guide::person_type(&cfg).ok_or("no people")?;
        let (fields, docs) = guide::asked_for(&cfg, t).ok_or("no tool makes a person here")?;
        // (one room: nothing to ask)
        let place = match guide::rooms_of_a_person(ws) {
            Some(guide::RoomsOf { field, list, rooms }) if !rooms.is_empty() => {
                let all: Vec<String> = rooms.iter().map(|(id, name)| format!("`{id}` ({name})")).collect();
                let value = if list { format!("[\"{}\"]", rooms[0].0) } else { format!("\"{}\"", rooms[0].0) };
                let part = if rooms.len() == 1 { "newface.person.one-room" } else { "newface.person.rooms" };
                format!("\n{}", say(part, &[("field", &format!("\"{field}\": {value}")), ("rooms", &all.join(", "))]))
            }
            _ => String::new(),
        };
        Ok(say("newface.person", &[("fields", &fields), ("docs", &docs), ("form", form), ("place", &place)]))
    };
    // (somebody may have given them another name since)
    let there = s.done.get(PERSON).and_then(|d| now_there(ws, &d.id)).map(|(now, i)| now.graph.nodes[i].get_str("name"));
    let name = there.filter(|n| !n.is_empty()).unwrap_or_else(|| s.name());
    if s.by_agent()
        && let Some(text) = agent::step_text(ws, s, step)?
    {
        return Ok(text);
    }
    let choose = || {
        let faces: Vec<&Picture> = s.pictures.iter().filter(|p| p.what == FACE && !p.gone).collect();
        // (the user's own, and the only one: they have chosen it)
        let only = if faces.len() == 1 && faces[0].is_own() { format!(" {}", say("newface.choose.only", &[])) } else { String::new() };
        // (after pictures of a program there is no drawing yet to go on from)
        let part = if from == WAYS[0] && !faces.iter().any(|p| p.svg.is_some()) { "candidates" } else { "again" };
        say("newface.choose", &[("only", &only), ("draw", &draw(part, &[("made", &agent::so_far(s))]))])
    };
    // (it was asked for and did not come: the user chooses first)
    if *step == Step::Again
        && s.new_faces().is_empty()
        && let Some(text) = agent::some_came(ws, s)
    {
        return Ok(text);
    }
    let text = match step {
        Step::Places => own::places_text(s, places, &of_step),
        Step::Origin => {
            let id = s.done.get("portrait").map(|d| d.id.as_str()).unwrap_or_default();
            say("newface.origin", &[("name", &name), ("id", id), ("person", &s.done.get(PERSON).map(|d| d.id.clone()).unwrap_or_default())])
        }
        Step::Again if !s.new_faces().is_empty() => choose(),
        Step::Again => {
            let face = s.face().ok_or("no face is chosen")?;
            let file = util::slash_path(&ws.root.join(rel(s.number)).join(TAKEN).join(&face.file));
            // (a set that somebody has, or a face of the user's own: not without a question)
            let asks = s.done.contains_key("portrait") || face.kind() == Some(OTHER);
            let first = if asks { format!("{}\n\n", say("newface.again-ask", &[("k", &face.n.to_string())])) } else { String::new() };
            first + &say(&format!("newface.again-from.{from}"), &[("face", &file), ("k", &face.n.to_string()), ("title", &agent::title(ws, l, s.way_kind()))])
        }
        Step::Candidates if from == WAYS[1] => own::bring(ws, s, places),
        Step::Candidates => say("newface.candidates", &[("draw", &draw("candidates", &[]))]),
        Step::Choose => choose(),
        Step::Body => say("newface.body", &[("draw", &draw("body", &[])), ("person", &person()?)]),
        Step::Person => person()?,
        Step::Rest(_) => {
            let mut parts = Vec::new();
            if !names.is_empty() {
                let names = names.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ");
                parts.push(draw("expressions", &[("names", &names), ("args", &args.join(" "))]));
            }
            for w in slots {
                parts.push(draw(w, &[]));
            }
            say("newface.rest", &[("draw", &parts.join("\n"))])
        }
        Step::Confirm => say("newface.confirm", &[("name", &name), ("missing", &own::missing(s, places))]),
        Step::Left => {
            let left: Vec<String> = s.left(places).iter().map(|(k, _)| k.clone()).collect();
            let left = if s.done.contains_key(PERSON) { left.join(", ") } else { name.clone() };
            let old = if s.old().is_empty() { String::new() } else { format!(" {}", say("newface.left.old", &[])) };
            // (broken off in the middle of it)
            let mix = if s.is_mixed() { format!("{}\n\n", say("newface.left.mix", &[("name", &name)])) } else { String::new() };
            mix + &say("newface.left", &[("left", &left), ("old", &old), ("missing", &own::missing(s, places))])
        }
        Step::Done => {
            let used: BTreeSet<u32> = s.done.values().filter_map(|d| d.n).collect();
            let spare = s.pictures.iter().filter(|p| !used.contains(&p.n)).count();
            let size = util::size_text(files(&ws.root.join(rel(s.number))).iter().map(|(_, b)| b).sum());
            // (somebody with photos of their own needs no scene)
            let out: Vec<String> = s.skipped.iter().filter(|w| !s.there || *w != SCENE).map(|w| label(l, w)).collect();
            let in_one = |p: &Person, field: &str| p.fields.get(field).is_some_and(|v| !["null", "[]", "\"\""].contains(&v.to_string().as_str()));
            let placed = guide::rooms_of_a_person(ws).is_some_and(|r| s.person.as_ref().is_some_and(|p| in_one(p, &r.field)));
            let rooms = if placed || s.there { String::new() } else { format!(" {}", say("newface.done.rooms", &[])) };
            let later = if out.is_empty() { String::new() } else { format!(" {}", say("newface.later", &[("what", &out.join(", "))])) };
            let missing = agent::missing(ws, s, places);
            // what is still to come needs the record and the chosen pictures of this number
            let before = s.before();
            let keep = missing.is_some() && !agent::refused(s) || before.is_some();
            let later = missing.map_or(later.clone(), |m| format!("{later}\n\n{m}\n\n"));
            let later = before.map_or(later.clone(), |k| format!("{later} {}", say("newface.done.before", &[("k", &k.to_string())])));
            let spare = if before.is_some() {
                String::new()
            } else if keep && spare > 0 {
                format!(" {}", say("newface.spare-later", &[("count", &spare.to_string())]))
            } else if spare == 0 {
                String::new()
            } else {
                format!(" {}", say("newface.spare", &[("count", &spare.to_string()), ("size", &size)]))
            };
            let part = if s.there { "newface.done.there" } else { "newface.done" };
            say(part, &[("name", &name), ("id", &s.done[PERSON].id), ("rooms", &rooms), ("later", &later), ("spare", &spare)])
        }
    };
    let draws = matches!(step, Step::Candidates | Step::Choose | Step::Again | Step::Body | Step::Rest(_));
    let before = match step {
        Step::Candidates => agent::fell(ws, s),
        Step::Choose | Step::Again => agent::some_came(ws, s),
        Step::Person | Step::Confirm => agent::meanwhile(s).or_else(|| agent::stopped(ws, s, places)).or_else(|| agent::kept(ws, s)),
        Step::Left => agent::missing(ws, s, places),
        _ => None,
    };
    let text = before.map_or(text.clone(), |b| format!("{b}\n\n{text}"));
    Ok(if draws && s.from != from { format!("{}\n\n{text}", say("newface.way.unknown", &[("from", &s.from)])) } else { text })
}

/// The topic `newface`: where it stands, and what comes next.
pub(crate) fn topic(ws: &Workspace, l: &str, program: &str) -> Result<String, String> {
    let cfg = ws.config()?;
    let (t, places) = match places(&cfg) {
        Ok(both) => both,
        Err(e) => return Ok(guide::say(l, "newface.closed", &[("why", &e)])),
    };
    let mut open = Vec::new();
    let mut broken = Vec::new();
    for n in numbers(&ws.root) {
        match opened(ws, &places, n) {
            Ok(s) if s.step(&places) != Step::Done || s.waits() => open.push(s),
            Ok(s) => broken.extend(agent::missing(ws, &s, &places).map(|m| format!("- {n}: {}: {m}", s.called()))),
            Err(e) => broken.push(format!("- {n}: {e}")),
        }
    }
    let missing = places.missing(l);
    let missing = if missing.is_empty() { String::new() } else { format!("\n{}", guide::say(l, "newface.no-place", &[("what", &missing.join(", "))])) };
    let room = if guide::with_room(&cfg, "person") { format!(" {}", guide::say(l, "newface.room-name", &[])) } else { String::new() };
    let there = guide::say(l, "newface.there", &[("lang", l), ("room", &room)]);
    let way = agent::way_text(ws, l);
    let looks = match can_make(t) {
        Ok(()) => guide::say(l, "newface.looks", &[("lang", l), ("room", &room), ("missing", &missing), ("way", &way), ("there", &there)]),
        // (who is here can have pictures all the same)
        Err(e) => format!("{}\n\n{way}\n\n{there}", guide::say(l, "newface.nobody-new", &[("why", &e)])),
    };
    let at = |s: &State| guide::say(l, &format!("newface.at.{}", if s.waits() { "asked" } else { s.step(&places).name() }), &[]);
    let line = |s: &State| format!("- {}: {}: {}", s.number, s.called(), at(s));
    const NAMED: usize = 8;
    let mut list: Vec<String> = open.iter().rev().take(NAMED).map(line).chain(broken).collect();
    if open.len() > NAMED {
        list.push("- ...".into());
    }
    let list = list.join("\n");
    let step = match &mut open[..] {
        [] if list.is_empty() => looks,
        [] => format!("{list}\n\n{looks}"),
        [one] => {
            // (whoever asks now may speak another language than the one who began)
            one.lang = if guide::languages().any(|x| x == one.lang) { one.lang.clone() } else { l.into() };
            let step = one.step(&places);
            guide::say(l, "newface.one", &[("list", &list), ("step", &next(ws, one, &places, &step)?), ("lang", l), ("room", &room)])
        }
        _ => guide::say(l, "newface.several", &[("list", &list), ("looks", &looks)]),
    };
    Ok(guide::say(l, "newface", &[("root", &util::display_path(&ws.root)), ("program", program), ("step", &step)]))
}
