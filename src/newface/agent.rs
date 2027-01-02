//! Pictures from a program that makes them: what it is asked for, what came of it, and what this PC
//! knows about such programs.
//!
//! seogo starts nothing and hands nothing over. [`ask`] writes the request, out of the looks in the
//! state and nothing else; the agent hands that file over as the adapter of its program says; [`take`]
//! looks for the files it names. What came and what did not is in the state ([`Asked`], [`Pause`]), and
//! the next step is computed from it, so whoever goes on finds the same rules for a limit as the one
//! who met it.
//!
//! Three rules hold everywhere. A request that is out comes before every other step but the name
//! ([`State::waits`]). One set is of one kind, so after a failure the user chooses between what is there and
//! beginning again from the face ([`stopped`]). And what comes late is taken, as from the one who was asked,
//! unless the user has chosen another way since ([`other_way`]).

use super::*;

/// The value of [`State::from`].
pub(super) const WAY: &str = "agent";
/// The agent makes them itself, with a tool that it has.
pub(super) const SELF: &str = "self";
/// The folder of the requests, and of the files that come: a folder for each request.
const ASKED: &str = "asked";
const REQUEST: &str = "request.md";
/// What this PC knows of the programs.
const MEMORY: &str = "picture-agent.json";

/// Why a picture did not come.
pub const WHYS: [&str; 6] = [LIMIT, GONE, REFUSED, SLOW, FAILED, CANCELLED];
const LIMIT: &str = "limit";
/// It is not there, nobody is signed in, or it is not paid for.
const GONE: &str = "unavailable";
const REFUSED: &str = "refused";
const SLOW: &str = "slow";
/// The one that may be gone at the next try.
const FAILED: &str = "failed";
/// The user does not want to wait for it. That says nothing about the program.
const CANCELLED: &str = "cancelled";

/// These end the next request too.
fn ends(why: &str) -> bool {
    [LIMIT, GONE].contains(&why)
}

pub const STYLES: [&str; 2] = ["illustration", "realistic"];

/// How long a program that failed without saying until when is not the first choice.
const REST: i64 = 3 * 3600;

/// The largest file that is taken from a program, and the most files that may lie beside each other there.
const MOST_BYTES: u64 = 20 << 20;
const MOST_FILES: usize = 500;

const TEXT: &str = include_str!("../../locales/picture-request.md");
/// The three that everybody is asked for, as the request and its files call them.
const THREE: [&str; 3] = ["smile", "thinking", "surprise"];

/// The last request.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub(super) struct Asked {
    pub number: u32,
    at: String,
    /// Who was asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<String>,
    files: Vec<Wanted>,
    /// The face that they are made after.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    face: Option<u32>,
    /// Nobody has looked yet what came of it.
    #[serde(default)]
    pub open: bool,
    /// Why not all of it came: one of [`WHYS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    why: Option<String>,
    #[serde(flatten)]
    more: Map<String, Value>,
}

impl Asked {
    fn for_faces(&self) -> bool {
        self.files.iter().any(|w| w.what == FACE)
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct Wanted {
    what: String,
    /// The name of the file without its ending.
    file: String,
    /// The number of the picture that it became.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    n: Option<u32>,
    #[serde(flatten)]
    more: Map<String, Value>,
}

/// What is missing waits, and holds nothing up.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub(super) struct Pause {
    /// One of [`WHYS`].
    pub why: String,
    at: String,
    /// When a limit ends, if the program said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<String>,
    #[serde(flatten)]
    more: Map<String, Value>,
}

impl State {
    pub(super) fn by_agent(&self) -> bool {
        self.way() == WAY
    }

    /// It was asked for, and the answer is still to come.
    fn is_asked(&self, what: &str) -> bool {
        self.by_agent() && self.waits() && self.asked.iter().flat_map(|a| &a.files).any(|f| same(&f.what, what))
    }

    /// A request is out, for the face that counts now.
    pub(super) fn waits(&self) -> bool {
        self.by_agent() && !self.skips(FACE) && self.last().is_some_and(|a| a.open)
    }

    /// The last request, if it was for the face that counts now (or for faces).
    fn last(&self) -> Option<&Asked> {
        self.asked.as_ref().filter(|a| a.face.is_none() || a.face == self.face().map(|f| f.n))
    }

    /// Of the last request these did not come. `there`: there is another picture for it.
    fn did_not_come(&self, there: bool) -> Vec<String> {
        let mut all: Vec<String> = Vec::new();
        for w in self.last().into_iter().flat_map(|a| &a.files).filter(|w| w.n.is_none() && !self.skips(&w.what)) {
            let is = if w.what == FACE { self.pictures.iter().any(|p| p.what == FACE) } else { self.now(&w.what).is_some() };
            if is == there && !all.contains(&w.what) {
                all.push(w.what.clone());
            }
        }
        all
    }

    pub(super) fn paused(&self) -> Option<&Pause> {
        self.pause.as_ref().filter(|_| self.by_agent())
    }

    /// The body has not to be asked for now: it is on its way, or cannot come.
    pub(super) fn body_later(&self) -> bool {
        self.paused().is_some() || self.is_asked(BODY)
    }
}

/// The program that reaches such agents from here, as `seogo setup` wrote it down.
fn adapter(ws: &Workspace) -> Option<connect::Adapter> {
    let connections = connect::record(&ws.root).ok()??.connections;
    connect::adapters().into_iter().find(|a| a.pictures().is_some() && connections.iter().any(|c| c.client == a.client))
}

/// How the user knows it.
pub(super) fn title(ws: &Workspace, l: &str, id: &str) -> String {
    if [SELF, WAYS[0], WAYS[1], OTHER].contains(&id) {
        return guide::say(l, &format!("newface.by.{id}"), &[]);
    }
    let known = adapter(ws).and_then(|a| Some(a.pictures()?.iter().find(|p| p.id == id)?.title.clone()));
    known.unwrap_or_else(|| id.into())
}

/// Who makes the pictures, for `start` and `set`.
pub(super) fn who(ws: &Workspace, from: Option<&str>, agent: Option<&str>) -> Result<Option<(String, Option<String>)>, String> {
    let Some(id) = agent else {
        return match from {
            Some(WAY) => Err("--from agent: say with --agent which one".into()),
            f => f.map(|f| Ok((way(f)?, None))).transpose(),
        };
    };
    if from.is_some_and(|f| f != WAY) {
        return Err("--agent goes with --from agent".into());
    }
    if id.is_empty() || id.len() > 40 || !id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') || id.starts_with('-') {
        return Err(format!("--agent {id:?}: that is no id of an agent; `seogo guide newface` says which there are"));
    }
    if id != SELF && adapter(ws).is_none() {
        return Err(format!(
            "--agent {id}: no program is connected here that can start another agent. Draw the pictures yourself, or take those of the user (--from own)"
        ));
    }
    Ok(Some((WAY.into(), Some(id.into()))))
}

pub(super) fn style(name: &str) -> Result<String, String> {
    if STYLES.contains(&name) { Ok(name.into()) } else { Err(format!("--style {name:?}: use one of {}", STYLES.join(", "))) }
}

/// Of a real person nothing is drawn or made, so nobody is asked for it either.
pub(super) fn may_make(s: &State, from: &str) -> Result<(), String> {
    if s.is_real() && from != WAYS[1] {
        return Err(format!(
            "the portrait of {} is a photo of a real person: nothing is drawn or made for them. Tell the user so; more pictures of their own are taken (--from own)",
            s.number
        ));
    }
    Ok(())
}

/// The pictures come from there now. True: a request was out, and nobody waits for it any more.
pub(super) fn turn(s: &mut State, from: String, agent: Option<String>) -> bool {
    (s.from, s.agent, s.pause, s.tries) = (from, agent, None, 0);
    s.asked.as_mut().is_some_and(|a| std::mem::take(&mut a.open))
}

/// The face decides: after picture `k` was chosen, what is still to come is of its kind. True as in [`turn`].
pub(super) fn follow(ws: &Workspace, s: &mut State, k: u32) -> bool {
    let Some(kind) = s.picture(k).filter(|p| p.what == FACE).and_then(Picture::kind).map(String::from) else { return false };
    // (back to a portrait that nobody can make more of)
    if kind == OTHER {
        return s.way() != WAYS[1] && turn(s, WAYS[1].into(), None);
    }
    if s.way() == WAYS[1] || kind == s.way_kind() {
        return false;
    }
    if kind == WAYS[0] {
        // (who was asked stays: what comes late is still a candidate)
        let agent = s.agent.take();
        return turn(s, kind, agent);
    }
    let out = turn(s, WAY.into(), Some(kind.clone()));
    // (back to one whose limit is not over)
    if let Some(seen) = memory(&ws.root).agents.remove(&kind).filter(Seen::rests) {
        s.pause = seen.why.map(|why| Pause { why, at: seen.failed.unwrap_or_default(), until: seen.until, more: Map::new() });
    }
    out
}

/// A refusal was about the looks: with others it is over.
pub(super) fn other_looks(s: &mut State) {
    s.pause = s.pause.take().filter(|p| p.why != REFUSED);
    if let Some(a) = &mut s.asked {
        a.why = a.why.take().filter(|w| w != REFUSED);
    }
}

pub(super) fn one_kind(ws: &Workspace, s: &State) -> String {
    let n = s.number.to_string();
    let own = s.face().is_some_and(Picture::is_own);
    let set = if own { WAYS[1] } else { s.kind().unwrap_or(WAYS[0]) };
    let part = if s.kind() == Some(OTHER) { "newface.one-kind.other" } else { "newface.one-kind" };
    guide::say(&s.lang, part, &[("n", &n), ("title", &title(ws, &s.lang, set))])
}

// ------------------------------------------------------------------ the request

fn part(name: &str, values: &[(&str, &str)]) -> String {
    guide::fill(TEXT, name, values)
}

/// One line of the agent's about the looks.
fn line(text: &str) -> Result<String, String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() || line.chars().count() > 300 { Err("--change: say in one line what is different (up to 300 characters)".into()) } else { Ok(line) }
}

/// Write down what a program should make: `what`, or all that is missing. `like`: one face after that
/// picture. The answer says how the request is handed over.
pub fn ask(ws: &Workspace, n: u32, what: &[String], like: Option<u32>, different: Option<&str>) -> Result<Value, String> {
    let cfg = ws.config()?;
    let (_, places) = places(&cfg)?;
    let different = different.map(line).transpose()?;
    let named = what.iter().map(|w| what_of(w)).collect::<Result<Vec<String>, String>>()?;
    let (s, ()) = change(ws, &places, n, |s| {
        if !s.by_agent() {
            return Err(format!("the pictures of {n} come from {}; `seogo newface set {n} --agent <id>` changes that", s.from));
        }
        if let Some(a) = s.asked.as_ref().filter(|a| a.open) {
            let (files, at) = (a.files.iter().map(|w| w.file.as_str()).collect::<Vec<_>>().join(", "), when(&a.at));
            return Err(guide::say(&s.lang, "newface.still-out", &[("n", &n.to_string()), ("files", &files), ("at", &at)]));
        }
        // (what is asked for by its name is wanted again)
        s.skipped.retain(|k| !named.iter().any(|w| same(w, k)));
        let mut wants = if named.is_empty() { s.open(&places) } else { Vec::new() };
        for w in named {
            if !wants.iter().any(|x| same(x, &w)) {
                wants.push(w);
            }
        }
        let expressions: BTreeSet<String> =
            wants.iter().filter(|w| !SLOTS.contains(&w.as_str())).chain(s.expressions().into_iter().map(|p| &p.what)).map(|w| w.to_lowercase()).collect();
        if expressions.len() > faces::MOST_EXPRESSIONS {
            return Err(format!("that would be {} expressions, and {} is the most", expressions.len(), faces::MOST_EXPRESSIONS));
        }
        if wants.is_empty() && s.face().is_none() {
            wants.push(FACE.into());
        }
        if wants.is_empty() {
            return Err(format!("nothing is missing; name what should be made again: seogo newface ask {n} <which>"));
        }
        if let Some(w) = wants.iter().find(|w| !places.has(w)) {
            return Err(guide::say(&s.lang, "newface.no-place", &[("what", &label(&s.lang, w))]));
        }
        let faces = wants.iter().any(|w| w == FACE);
        if s.is_real() && (!faces || s.done.contains_key(PERSON)) {
            return Err(format!("the portrait of {n} is a photo of a real person: nothing is made for them"));
        }
        if (faces && wants.len() > 1) || (like.is_some() && !faces) {
            return Err("a face is asked for alone, and --like is for a face".into());
        }
        let number = s.asked.as_ref().map_or(0, |a| a.number) + 1;
        let dir = txn::local_folder(&ws.root, &[FOLDER, &n.to_string(), ASKED, &number.to_string()], true)?;
        let (files, body) = if faces { face(ws, s, like, different.as_deref())? } else { others(ws, s, &wants, different.as_deref())? };
        let face = s.face().filter(|_| !faces).map(|f| f.n);
        let style = part(&format!("style.{}", s.style.as_deref().unwrap_or(STYLES[0])), &[]);
        let text = part(
            "request",
            &[("count", &files.len().to_string()), ("looks", &s.looks), ("style", &style), ("pictures", &body), ("dir", &util::slash_path(&dir))],
        );
        util::replace_file(&dir.join(REQUEST), format!("{text}\n").as_bytes())?;
        s.asked = Some(Asked { number, at: util::now_rfc3339(), agent: s.agent.clone(), files, face, open: true, why: None, more: Map::new() });
        s.pause = None;
        Ok(())
    })?;
    let step = s.step(&places);
    let hand = handed(ws, &s, "hand-over")?;
    let then = if names_meanwhile(&s, &step) { next(ws, &s, &places, &step)? } else { handed(ws, &s, "wait")? };
    Ok(json!({"ok": true, "number": s.number, "step": step.name(), "request": util::slash_path(&request(ws, &s)), "next": format!("{hand}\n\n{then}")}))
}

fn wanted(what: &str, file: &str) -> Wanted {
    Wanted { what: what.into(), file: file.into(), n: None, more: Map::new() }
}

/// The path of a picture that may be a reference. Of a real person nothing is made, and what nobody said goes to
/// no other service.
fn reference(ws: &Workspace, s: &State, p: &Picture) -> Result<String, String> {
    if p.made.as_deref() == Some(PHOTO) {
        return Err(format!("picture {} is a photo of a real person: nothing is made after it", p.n));
    }
    if p.made.is_none() {
        return Err(format!(
            "nobody wrote down how picture {} was made, and nothing is made after a photo of a real person: `seogo newface show {}` says what to ask",
            p.n, s.number
        ));
    }
    Ok(util::slash_path(&ws.root.join(rel(s.number)).join(TAKEN).join(&p.file)))
}

/// Three candidates, or one after a picture that is there.
fn face(ws: &Workspace, s: &State, like: Option<u32>, change: Option<&str>) -> Result<(Vec<Wanted>, String), String> {
    let besides = change.map(|c| part("change", &[("change", c)])).unwrap_or_default();
    let Some(k) = like else {
        let files = (1..=3).map(|i| wanted(FACE, &format!("face-{i}"))).collect();
        return Ok((files, part("candidates", &[("change", &besides)])));
    };
    let p = s.picture(k).filter(|p| p.what == FACE).ok_or_else(|| format!("--like {k}: there is no such face"))?;
    let change = change.map_or_else(|| part("like.same", &[]), |c| part("like.change", &[("change", c)]));
    Ok((vec![wanted(FACE, "face-1")], part("like", &[("reference", &reference(ws, s, p)?), ("change", &change)])))
}

/// The same figure as the chosen face, in all that is asked for.
fn others(ws: &Workspace, s: &State, wants: &[String], change: Option<&str>) -> Result<(Vec<Wanted>, String), String> {
    let n = s.number;
    let face = s.face().ok_or_else(|| format!("no face is chosen yet: seogo newface choose {n} <number>"))?;
    let chosen = reference(ws, s, face)?;
    if s.begins_again() {
        return Err(format!(
            "{}. After picture {k}: seogo newface ask {n} face --like {k}. Back to it: seogo newface choose {n} {k}",
            one_kind(ws, s),
            k = face.n
        ));
    }
    let three = three(&s.lang);
    let (mut files, mut lines) = (Vec::new(), Vec::new());
    let new_body = wants.iter().any(|w| w == BODY);
    for w in wants {
        let known = three.iter().position(|t| same(t, w)).map(|i| THREE[i]);
        let (file, text) = match w.as_str() {
            BODY => (BODY.to_string(), part(BODY, &[])),
            SCENE => {
                // (one of which nobody said how it was made is left out: the face is enough)
                let body = match s.now(BODY).filter(|b| !new_body && b.made.is_some()) {
                    Some(b) => part("scene.body", &[("body", &reference(ws, s, b)?)]),
                    None if new_body => part("scene.new-body", &[]),
                    None => String::new(),
                };
                (SCENE.to_string(), part(SCENE, &[("body", &body)]))
            }
            _ => match known {
                Some(e) => (e.to_string(), part("expression", &[("how", &part(e, &[]))])),
                None => (format!("expression-{}", lines.len() + 1), part("expression", &[("how", &part("expression.own", &[("name", w)]))])),
            },
        };
        lines.push(format!("- `{file}`: {text}"));
        files.push(wanted(w, &file));
    }
    let order = if new_body && wants.len() > 1 { part("order.body", &[]) } else { part("order.all", &[]) };
    let besides = change.map(|c| part("change", &[("change", c)])).unwrap_or_default();
    Ok((files, part("same", &[("reference", &chosen), ("list", &lines.join("\n")), ("order", &order), ("change", &besides)])))
}

fn request(ws: &Workspace, s: &State) -> PathBuf {
    let number = s.asked.as_ref().map_or(0, |a| a.number);
    ws.root.join(rel(s.number)).join(ASKED).join(number.to_string()).join(REQUEST)
}

/// How a request is handed over, or how to wait for its answer: in the words of the adapter.
fn handed(ws: &Workspace, s: &State, name: &str) -> Result<String, String> {
    let (l, id, n) = (s.lang.as_str(), s.agent.as_deref().unwrap_or(SELF), s.number.to_string());
    let file = util::slash_path(&request(ws, s));
    let take = guide::say(l, "newface.take", &[("n", &n)]);
    if id == SELF {
        return Ok(if name == "wait" { take } else { guide::say(l, "newface.self", &[("file", &file)]) });
    }
    let Some(a) = adapter(ws) else { return Ok(guide::say(l, "newface.no-way", &[("n", &n)])) };
    let (text, command) = a.picture_texts(l);
    // (in a shell such a path would be another one)
    let plain = connect::in_quotes(&file);
    let values = [("command", command), ("agent", id), ("file", if plain { &file } else { "..." })];
    let said = guide::fill(text, name, &values);
    Ok(match name {
        "wait" => format!("{said}\n\n{take}"),
        _ if !plain => format!("{said}\n\n{}", guide::say(l, "newface.path", &[("file", &file)])),
        _ => said,
    })
}

/// Nobody waits any more for the one who was asked: how it is stopped comes first.
pub(super) fn told_to_stop(ws: &Workspace, s: &State, v: &mut Value) {
    let asked = s.asked.as_ref().and_then(|a| a.agent.as_deref()).unwrap_or(SELF);
    if let Some(a) = adapter(ws).filter(|_| asked != SELF) {
        let (text, command) = a.picture_texts(&s.lang);
        v["next"] = json!(format!("{}\n\n{}", guide::fill(text, "stop", &[("command", command)]), v["next"].as_str().unwrap_or_default()));
    }
}

// ------------------------------------------------------------------ what came

/// The request that this file lies with. A program put it down then: it is generated, whoever says what.
pub(super) fn request_of(ws: &Workspace, n: u32, file: &Path) -> Option<u32> {
    let dir = ws.root.join(rel(n)).join(ASKED).canonicalize().ok()?;
    let file = file.canonicalize().ok()?;
    // (a file that lies there without a request is from nobody known: 0 is no number of one)
    Some(file.strip_prefix(dir).ok()?.iter().next()?.to_str().and_then(|k| k.parse().ok()).unwrap_or(0))
}

/// Who made an older one is not written down any more.
pub(super) fn of_the_last_request(s: &State, mut requests: impl Iterator<Item = u32>) -> Result<(), String> {
    let last = s.asked.as_ref().map(|a| a.number);
    match requests.find(|k| Some(*k) != last) {
        Some(_) => Err("that file is from an earlier request, and nothing of those is taken any more".into()),
        None => Ok(()),
    }
}

/// Who made what came of the last request.
pub(super) fn maker(s: &State) -> String {
    s.asked.as_ref().and_then(|a| a.agent.clone()).or_else(|| s.agent.clone()).unwrap_or_else(|| SELF.into())
}

pub(super) fn small_enough(file: &Path) -> Result<(), String> {
    let len = std::fs::metadata(file).map_err(|e| e.to_string())?.len();
    if len > MOST_BYTES {
        return Err(format!("that is {}, and a picture of a program may have up to {}", util::size_text(len), util::size_text(MOST_BYTES)));
    }
    Ok(())
}

/// The files of a request, of the folder itself and with an ending. (A name could say anything after the dot.)
fn put_down(dir: &Path) -> Result<Vec<(String, String)>, String> {
    let all: Vec<_> = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", util::display_path(dir)))?.take(MOST_FILES + 1).flatten().collect();
    if all.len() > MOST_FILES {
        return Err(format!("{}: more than {MOST_FILES} files. Only those that were asked for belong there; delete the others", util::display_path(dir)));
    }
    let named = all.into_iter().filter(|e| e.file_type().is_ok_and(|t| !t.is_dir())).filter_map(|e| {
        let name = e.file_name().into_string().ok()?;
        let (stem, ending) = name.rsplit_once('.')?;
        let plain = (1..=5).contains(&ending.len()) && ending.chars().all(|c| c.is_ascii_alphanumeric());
        plain.then(|| (stem.to_lowercase(), name.clone()))
    });
    let mut named: Vec<_> = named.collect();
    named.sort();
    Ok(named)
}

/// The user has chosen another way since this was asked for, so it is not wanted any more. (That seogo went
/// over to drawing by itself is no choice: [`State::agent`] stays then.)
fn other_way(s: &State, asked: &Asked) -> Result<(), String> {
    let by = asked.agent.as_ref().or(s.agent.as_ref());
    if s.agent.is_some() && s.agent.as_ref() == by && !s.skips(FACE) {
        return Ok(());
    }
    Err(format!(
        "{n}: the user chose another way after this was asked for, so nothing was taken. `seogo newface show {n}` says what comes next; `seogo newface set {n} --agent {by}` goes back",
        n = s.number,
        by = by.map_or(SELF, |b| b)
    ))
}

/// `4h44m18s` in seconds.
fn wait_secs(text: &str) -> Result<i64, String> {
    let bad = || format!("--wait {text:?}: give how long it still lasts, e.g. 4h44m");
    let (mut all, mut number) = (0i64, String::new());
    for c in text.to_ascii_lowercase().chars().filter(|c| !c.is_ascii_whitespace()) {
        if c.is_ascii_digit() && number.len() < 7 {
            number.push(c);
            continue;
        }
        let unit = match c {
            'd' => 86_400,
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => return Err(bad()),
        };
        all += std::mem::take(&mut number).parse::<i64>().map_err(|_| bad())? * unit;
    }
    if number.is_empty() && (1..=60 * 86_400).contains(&all) { Ok(all) } else { Err(bad()) }
}

/// Take in what came of the last request. Without `why` only when all of it is there. `why`: one of
/// [`WHYS`], for what is not; `wait`: how long a limit still lasts.
pub fn take(ws: &Workspace, n: u32, why: Option<&str>, wait: Option<&str>) -> Result<Value, String> {
    let cfg = ws.config()?;
    let (_, places) = places(&cfg)?;
    let until = wait.map(wait_secs).transpose()?.map(|secs| util::rfc3339((util::now_secs() + secs) * 1000));
    if let Some(w) = why.filter(|w| !WHYS.contains(w)) {
        return Err(format!("--why {w:?}: use one of {}", WHYS.join(", ")));
    }
    if until.is_some() && why != Some(LIMIT) {
        return Err("--wait goes with --why limit".into());
    }
    let s = opened(ws, &places, n)?;
    let asked = s.asked.clone().ok_or_else(|| format!("nothing was asked for; `seogo newface show {n}` says what comes next"))?;
    other_way(&s, &asked)?;
    let dir = txn::local_folder(&ws.root, &[FOLDER, &n.to_string(), ASKED, &asked.number.to_string()], false)?;
    let names = put_down(&dir)?;
    let of = |w: &Wanted| names.iter().filter(|(stem, _)| *stem == w.file).map(|(_, f)| f.clone()).collect::<Vec<_>>();
    let mut missing: Vec<&Wanted> = asked.files.iter().filter(|w| w.n.is_none() && of(w).is_empty()).collect();
    let (mut new, mut broken) = (Vec::new(), Vec::new());
    if missing.is_empty() || why.is_some() {
        for w in asked.files.iter().filter(|w| w.n.is_none()) {
            let mut bad = None;
            for f in of(w) {
                match read(ws, places.rc, n, &(w.what.clone(), format!("{ASKED}/{}/{f}", asked.number)), None, None) {
                    Ok(p) => {
                        new.push((w.file.clone(), p));
                        bad = None;
                        break;
                    }
                    Err(e) => bad = Some(json!({"file": f, "error": e})),
                }
            }
            if let Some(b) = bad {
                broken.push(b);
                missing.push(w);
            }
        }
    }
    if !missing.is_empty() && why.is_none() {
        let waiting: Vec<&str> = missing.iter().map(|w| w.file.as_str()).collect();
        let next = guide::say(&s.lang, "newface.not-yet", &[("n", &n.to_string()), ("files", &waiting.join(", ")), ("wait", &handed(ws, &s, "wait")?)]);
        return Ok(json!({"ok": true, "number": n, "step": s.step(&places).name(), "waiting": waiting, "broken": broken, "next": next}));
    }
    let (s, ids) = change(ws, &places, n, |s| {
        // (somebody else may have taken them in, or asked for others, since the files were read)
        let Some(now) = s.asked.clone().filter(|a| a.number == asked.number) else { return Err("there is a newer request; call again".into()) };
        other_way(s, &now)?;
        new.retain(|(file, _)| now.files.iter().any(|w| w.file == *file && w.n.is_none()));
        let stems: Vec<String> = new.iter().map(|(f, _)| f.clone()).collect();
        let ids = put(ws, s, std::mem::take(&mut new).into_iter().map(|(_, p)| p).collect(), None, Some(now.face), false)?;
        let asked = s.asked.as_mut().ok_or("nothing was asked for")?;
        asked.open = false;
        for (file, id) in stems.iter().zip(&ids) {
            asked.files.iter_mut().filter(|w| w.file == *file).for_each(|w| w.n = Some(*id));
        }
        asked.why = why.filter(|_| asked.files.iter().any(|w| w.n.is_none())).map(String::from);
        let why = asked.why.clone();
        // (drawn instead, and then it came after all)
        if !ids.is_empty() && s.face().is_none() {
            s.from = WAY.into();
        }
        came(s, why.as_deref(), until.clone());
        Ok(ids)
    })?;
    txn::fault::run("newface_take");
    // (a refusal is about these looks, and that nobody waited is about nobody: neither keeps it from the next one)
    let fault = why.filter(|w| !missing.is_empty() && ![REFUSED, CANCELLED].contains(w));
    let maker = maker(&s);
    if maker != SELF && (fault.is_some() || !ids.is_empty()) {
        remember(&ws.root, &maker, !ids.is_empty(), fault, until)?;
    }
    let gave_up = !missing.is_empty() && why.is_some_and(|w| [SLOW, CANCELLED].contains(&w));
    let mut v = answer(ws, &s, &places)?;
    v["added"] = s.pictures.iter().filter(|p| ids.contains(&p.n)).map(|p| told(ws, &s, p)).collect();
    if !broken.is_empty() {
        v["broken"] = json!(broken);
    }
    if !ids.is_empty() {
        let look = guide::say(&s.lang, "newface.look", &[("n", &n.to_string())]);
        v["next"] = json!(format!("{look}\n\n{}", v["next"].as_str().unwrap_or_default()));
    }
    if gave_up {
        told_to_stop(ws, &s, &mut v);
    }
    Ok(v)
}

/// What becomes of it when something did not come: the rules for a program that fails.
fn came(s: &mut State, why: Option<&str>, until: Option<String>) {
    let faces = s.asked.as_ref().is_some_and(Asked::for_faces);
    // (what is missing of an older face holds up nothing of the one that counts now)
    let of_now = s.last().is_some();
    let Some(why) = why else {
        if of_now {
            (s.pause, s.tries) = (None, 0);
        }
        return;
    };
    let pause = || Some(Pause { why: why.into(), at: util::now_rfc3339(), until, more: Map::new() });
    if s.did_not_come(false).is_empty() {
        // there is a picture for all of it. What ended the program ends the next request too
        if of_now || ends(why) {
            (s.pause, s.tries) = (if ends(why) { pause() } else { None }, 0);
        }
        return;
    }
    if faces && why == CANCELLED {
        (s.pause, s.tries) = (None, 0);
        return;
    }
    // once more, when nobody knows why
    if why == FAILED && s.tries == 0 {
        (s.pause, s.tries) = (None, 1);
        return;
    }
    (s.pause, s.tries) = (pause(), 0);
    // no candidate at all: they are drawn, without a question. (Why a request was refused somebody has to read first.)
    if faces && why != REFUSED && s.by_agent() {
        s.from = WAYS[0].into();
    }
}

// ------------------------------------------------------------------ what this PC knows

#[derive(Serialize, Deserialize, Default)]
struct Memory {
    #[serde(default)]
    agents: BTreeMap<String, Seen>,
    #[serde(flatten)]
    more: Map<String, Value>,
}

/// The last time that a file came, and the last time that one did not.
#[derive(Serialize, Deserialize, Default)]
struct Seen {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    worked: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    why: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<String>,
    #[serde(flatten)]
    more: Map<String, Value>,
}

/// Whether a failure is over. Without a word about the time that takes some hours.
fn over(at: Option<&str>, until: Option<&str>) -> bool {
    let secs = |t: Option<&str>| t.and_then(util::rfc3339_secs);
    secs(until).or(secs(at).map(|at| at + REST)).is_none_or(|end| end <= util::now_secs())
}

impl Seen {
    fn rests(&self) -> bool {
        self.failed.is_some() && !over(self.failed.as_deref(), self.until.as_deref())
    }
}

fn memory(root: &Path) -> Memory {
    let file = txn::local_folder(root, &[], false).map(|d| d.join(MEMORY));
    file.ok().and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn remember(root: &Path, id: &str, worked: bool, why: Option<&str>, until: Option<String>) -> Result<(), String> {
    let _lock = lock(root)?;
    let mut m = memory(root);
    let seen = m.agents.entry(id.into()).or_default();
    if worked {
        seen.worked = Some(util::now_rfc3339());
    }
    (seen.failed, seen.why, seen.until) = (why.map(|_| util::now_rfc3339()), why.map(String::from), until);
    let text = serde_json::to_string_pretty(&m).map_err(|e| e.to_string())?;
    util::replace_file(&txn::local_folder(root, &[], true)?.join(MEMORY), text.as_bytes())
}

/// How the pictures are made, for whoever begins with them.
pub(super) fn way_text(ws: &Workspace, l: &str) -> String {
    guide::say(l, "newface.way", &[("agents", &choices(ws, l))])
}

/// Which programs can be asked here, for the one place where the way is chosen.
fn choices(ws: &Workspace, l: &str) -> String {
    let Some(a) = adapter(ws) else { return guide::say(l, "newface.way.none", &[]) };
    let all = a.pictures().unwrap_or_default();
    let m = memory(&ws.root);
    let rests = |id: &str| m.agents.get(id).is_some_and(Seen::rests);
    let (text, command) = a.picture_texts(l);
    let known = m.agents.iter().filter(|(id, s)| s.worked.is_some() && !rests(id)).max_by(|a, b| a.1.worked.cmp(&b.1.worked));
    let mut out = match known {
        Some((id, s)) => {
            let day: String = s.worked.iter().flat_map(|t| t.chars().take(10)).collect();
            guide::say(l, "newface.way.known", &[("agent", id), ("title", &title(ws, l, id)), ("day", &day)])
        }
        None => {
            let free: Vec<String> = all.iter().filter(|p| !rests(&p.id)).map(|p| format!("{} (`{}`)", p.title, p.id)).collect();
            if free.is_empty() {
                guide::say(l, "newface.way.none-now", &[])
            } else {
                guide::fill(text, "find", &[("command", command), ("agents", &free.join(", "))])
            }
        }
    };
    let not_now = m.agents.iter().filter(|(_, s)| s.rests()).map(|(id, s)| {
        let p = Pause { why: s.why.clone().unwrap_or_default(), at: s.failed.clone().unwrap_or_default(), until: s.until.clone(), more: Map::new() };
        format!("{}: {}", title(ws, l, id), reason(l, &p))
    });
    let not_now: Vec<String> = not_now.collect();
    if !not_now.is_empty() {
        out += &format!(" {}", guide::say(l, "newface.way.not-now", &[("agents", &not_now.join("; "))]));
    }
    out
}

// ------------------------------------------------------------------ in words

/// A time as the clock of this PC shows it, with the day when that is another one.
fn clock(secs: i64) -> String {
    let offset = i64::from(crate::pc::offset_minutes().unwrap_or(0)) * 60;
    let at = |secs: i64| util::rfc3339((secs + offset) * 1000);
    let (then, now) = (at(secs), at(util::now_secs()));
    if then[..10] == now[..10] { then[11..16].into() } else { format!("{} {}", &then[..10], &then[11..16]) }
}

fn when(at: &str) -> String {
    util::rfc3339_secs(at).map(clock).unwrap_or_default()
}

/// Why, and until when.
fn reason(l: &str, p: &Pause) -> String {
    let why = if WHYS.contains(&p.why.as_str()) { p.why.as_str() } else { FAILED };
    let said = guide::say(l, &format!("newface.why.{why}"), &[]);
    let until = p.until.as_deref().and_then(util::rfc3339_secs);
    let when = match until {
        _ if why != LIMIT => return said,
        _ if over(Some(&p.at), p.until.as_deref()) => guide::say(l, "newface.when.over", &[]),
        Some(t) => guide::say(l, "newface.when.at", &[("time", &clock(t))]),
        None => guide::say(l, "newface.when.unknown", &[]),
    };
    format!("{said}, {when}")
}

fn names(l: &str, all: &[String]) -> String {
    all.iter().map(|w| label(l, w)).collect::<Vec<_>>().join(", ")
}

/// The pictures that were to be made by now but are drawn: why, and what else there is.
pub(super) fn fell(ws: &Workspace, s: &State) -> Option<String> {
    let p = s.pause.as_ref().filter(|_| !s.by_agent())?;
    let (l, n, id) = (s.lang.as_str(), s.number.to_string(), s.agent.as_deref().unwrap_or(SELF));
    let plain = if realistic(s) { format!(" {}", guide::say(l, "newface.fell.realistic", &[])) } else { String::new() };
    let other = others_there(ws, s).map(|find| format!(" {}", guide::say(l, "newface.fell.other", &[("n", &n), ("find", &find)]))).unwrap_or_default();
    let values = [("n", n.as_str()), ("agent", id), ("title", &title(ws, l, id)), ("why", &reason(l, p)), ("plain", &plain), ("other", &other)];
    Some(guide::say(l, "newface.fell", &values))
}

fn realistic(s: &State) -> bool {
    s.style.as_deref() == Some(STYLES[1])
}

/// Other programs than the one that failed, that do not rest: how to see which of them is installed.
fn others_there(ws: &Workspace, s: &State) -> Option<String> {
    let a = adapter(ws)?;
    let m = memory(&ws.root);
    let free = a.pictures()?.iter().filter(|p| s.agent.as_deref() != Some(&p.id) && !m.agents.get(&p.id).is_some_and(Seen::rests));
    let free: Vec<String> = free.map(|p| format!("{} (`{}`)", p.title, p.id)).collect();
    let (text, command) = a.picture_texts(&s.lang);
    (!free.is_empty()).then(|| guide::fill(text, "other", &[("command", command), ("agents", &free.join(", "))]))
}

/// What the user can choose when no more pictures come. What is not possible now is left out.
fn ways(ws: &Workspace, s: &State, p: &Pause) -> String {
    let (l, n) = (s.lang.as_str(), s.number.to_string());
    let k = s.face().map(|f| f.n.to_string()).unwrap_or_default();
    let who = title(ws, l, s.way_kind());
    let say =
        |part: &str, more: &[(&str, &str)]| guide::say(l, &format!("newface.can.{part}"), &[&[("n", n.as_str()), ("k", &k), ("title", &who)], more].concat());
    let mut all = vec![match s.face() {
        None => say("these", &[]),
        Some(_) if s.begins_again() => say("back", &[]),
        Some(_) => say("as-it-is", &[]),
    }];
    if let Some(find) = others_there(ws, s) {
        all.push(say(if k.is_empty() { "other" } else { "other-like" }, &[("find", &find)]));
    }
    if !ends(&p.why) || (p.why == LIMIT && over(Some(&p.at), p.until.as_deref())) {
        all.push(say("anew", &[]));
    }
    let plain = if realistic(s) { format!(" {}", guide::say(l, "newface.fell.realistic", &[])) } else { String::new() };
    all.push(say("drawn", &[("plain", &plain)]));
    // (the faces to choose from have the numbers)
    let numbered = s.face().is_some();
    all.iter().enumerate().map(|(i, w)| if numbered { format!("{}. {w}", i + 1) } else { format!("- {w}") }).collect::<Vec<_>>().join("\n")
}

/// Before the ways: what a refusal means.
fn rule(s: &State, why: &str) -> String {
    if why == REFUSED { format!(" {}", guide::say(&s.lang, "newface.refused-rule", &[("n", &s.number.to_string())])) } else { String::new() }
}

/// A face is chosen, and the program makes no more: the cause, and what the user can choose.
pub(super) fn stopped(ws: &Workspace, s: &State, places: &Places) -> Option<String> {
    let p = s.paused()?;
    let open = s.open(places);
    if open.is_empty() || p.why == CANCELLED {
        return missing(ws, s, places);
    }
    let l = s.lang.as_str();
    let values = [("title", title(ws, l, s.way_kind())), ("what", names(l, &open)), ("why", reason(l, p)), ("rule", rule(s, &p.why)), ("ways", ways(ws, s, p))];
    Some(guide::say(l, "newface.stopped", &values.each_ref().map(|(k, v)| (*k, v.as_str()))))
}

/// What is missing and waits, in one sentence: for a list, and after the last yes.
pub(super) fn missing(ws: &Workspace, s: &State, places: &Places) -> Option<String> {
    let (p, open) = (s.paused()?, s.open(places));
    if open.is_empty() {
        return None;
    }
    let l = s.lang.as_str();
    let values = [("n", s.number.to_string()), ("what", names(l, &open)), ("why", reason(l, p)), ("title", title(ws, l, s.way_kind()))];
    Some(guide::say(l, "newface.missing", &values.each_ref().map(|(k, v)| (*k, v.as_str()))))
}

/// The last failure as a pause, also where nothing waits for it.
fn failure(s: &State) -> Option<Pause> {
    let a = s.last().filter(|a| !a.open && s.by_agent())?;
    let why = a.why.as_deref().filter(|w| *w != CANCELLED)?;
    let now = s.pause.clone().filter(|p| p.why == why);
    Some(now.unwrap_or_else(|| Pause { why: why.into(), at: a.at.clone(), until: None, more: Map::new() }))
}

/// Something was asked for again and did not come: the one before stays.
pub(super) fn kept(ws: &Workspace, s: &State) -> Option<String> {
    let p = failure(s)?;
    // (of three new faces one is enough)
    let some = s.last().is_some_and(|a| a.for_faces() && a.files.iter().any(|w| w.n.is_some()));
    let what = s.did_not_come(true);
    let l = s.lang.as_str();
    let values = [("title", title(ws, l, s.way_kind())), ("what", names(l, &what)), ("why", reason(l, &p)), ("rule", rule(s, &p.why))];
    (!what.is_empty() && !some).then(|| guide::say(l, "newface.kept", &values.each_ref().map(|(k, v)| (*k, v.as_str()))))
}

/// Refused for what they show: nobody waits for those.
pub(super) fn refused(s: &State) -> bool {
    s.paused().is_some_and(|p| p.why == REFUSED)
}

/// Pictures are missing that can still be made, or are being made.
pub(super) fn owed(ws: &Workspace, s: &State) -> bool {
    let Ok(now) = ws.snapshot() else { return false };
    s.waits() || !refused(s) && places(&now.cfg).is_ok_and(|(_, p)| missing(ws, s, &p).is_some())
}

/// While these pictures are made, the name can be found. (Before there is a face it cannot.)
fn names_meanwhile(s: &State, step: &Step) -> bool {
    *step == Step::Person && !s.asked.as_ref().is_some_and(Asked::for_faces)
}

/// The text of a step whose pictures a program makes. None: the step goes as it does for every way.
pub(super) fn step_text(ws: &Workspace, s: &State, step: &Step) -> Result<Option<String>, String> {
    let (l, n) = (s.lang.as_str(), s.number.to_string());
    let who = s.agent.as_deref().unwrap_or(SELF);
    let say = |part: &str, more: &[(&str, &str)]| guide::say(l, part, &[&[("n", n.as_str())], more].concat());
    if s.waits() && !names_meanwhile(s, step) {
        let at = s.asked.as_ref().map(|a| when(&a.at)).unwrap_or_default();
        return Ok(Some(say("newface.waiting", &[("at", &at), ("hand", &handed(ws, s, "hand-over")?), ("wait", &handed(ws, s, "wait")?)])));
    }
    if !matches!(step, Step::Candidates | Step::Body | Step::Rest(_)) {
        return Ok(None);
    }
    let text = if s.tries > 0 {
        say("newface.once-more", &[])
    } else {
        match step {
            Step::Candidates if refused(s) => {
                let other = others_there(ws, s).map(|find| format!(" {}", say("newface.fell.other", &[("find", &find)]))).unwrap_or_default();
                say("newface.refused", &[("other", &other)])
            }
            Step::Candidates if who == SELF => say("newface.candidates.self", &[]),
            Step::Candidates => say("newface.candidates.agent", &[("title", &title(ws, l, who))]),
            Step::Body => say("newface.body.agent", &[]),
            Step::Rest(open) => say("newface.rest.agent", &[("names", &names(l, open))]),
            _ => return Ok(None),
        }
    };
    Ok(Some(text))
}

/// Faces were asked for, and not all of them came.
pub(super) fn some_came(ws: &Workspace, s: &State) -> Option<String> {
    let p = failure(s).filter(|_| s.last().is_some_and(Asked::for_faces))?;
    Some(guide::say(&s.lang, "newface.some", &[("why", &reason(&s.lang, &p)), ("rule", &rule(s, &p.why)), ("ways", &ways(ws, s, &p))]))
}

pub(super) fn meanwhile(s: &State) -> Option<String> {
    let at = s.asked.as_ref().map(|a| when(&a.at)).unwrap_or_default();
    s.waits().then(|| guide::say(&s.lang, "newface.meanwhile", &[("n", &s.number.to_string()), ("at", &at)]))
}

/// How many pictures the programs made for this one.
pub(super) fn so_far(s: &State) -> String {
    s.pictures.iter().filter(|p| p.by.is_some()).count().to_string()
}
