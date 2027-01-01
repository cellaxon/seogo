//! Pictures from a program that makes them: what it is asked for, what came of it, and what this PC
//! knows about such programs.
//!
//! seogo starts nothing and hands nothing over. [`ask`] writes the request, out of the looks in the
//! state and nothing else; the agent hands that file over as the adapter of its program says; [`take`]
//! looks for the files it names. What came and what did not is in the state ([`Asked`], [`Pause`]), and
//! the next step is computed from it, so whoever goes on finds the same rules for a limit as the one
//! who met it.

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
pub const WHYS: [&str; 5] = [LIMIT, GONE, REFUSED, "slow", FAILED];
const LIMIT: &str = "limit";
/// It is not there, nobody is signed in, or it is not paid for.
const GONE: &str = "unavailable";
const REFUSED: &str = "refused";
/// The one that may be gone at the next try.
const FAILED: &str = "failed";

pub const STYLES: [&str; 2] = ["illustration", "realistic"];

/// How long a program that failed without saying until when is not the first choice.
const REST: i64 = 3 * 3600;

const TEXT: &str = include_str!("../../locales/picture-request.md");
/// The three that everybody is asked for, as the request and its files call them.
const THREE: [&str; 3] = ["smile", "thinking", "surprise"];

/// The last request.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub(super) struct Asked {
    number: u32,
    at: String,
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

    pub(super) fn waits(&self) -> bool {
        let of_now = |a: &Asked| a.face.is_none() || a.face == self.face().map(|f| f.n);
        self.by_agent() && self.asked.as_ref().is_some_and(|a| a.open && of_now(a))
    }

    pub(super) fn paused(&self) -> Option<&Pause> {
        self.pause.as_ref().filter(|_| self.by_agent())
    }

    /// The body has not to be asked for now: it is on its way, or cannot come.
    pub(super) fn body_later(&self) -> bool {
        self.paused().is_some() || self.is_asked(BODY)
    }

    /// The chosen face is from a program, and what comes from now on is drawn: that would be two
    /// styles and two faces.
    pub(super) fn would_mix(&self) -> bool {
        self.way() == WAYS[0] && self.face().is_some_and(|f| f.by.is_some())
    }
}

/// The program that reaches such agents from here, as `seogo setup` wrote it down.
fn adapter(ws: &Workspace) -> Option<connect::Adapter> {
    let connections = connect::record(&ws.root).ok()??.connections;
    connect::adapters().into_iter().find(|a| a.pictures().is_some() && connections.iter().any(|c| c.client == a.client))
}

/// How the user knows it.
fn title(ws: &Workspace, id: &str) -> String {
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
    let (s, ()) = change(&ws.root, n, |s| {
        if !s.by_agent() {
            return Err(format!("the pictures of {n} come from {}; `seogo newface set {n} --agent <id>` changes that", s.from));
        }
        let mut wants = if named.is_empty() { s.open(&places) } else { named };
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
        s.asked = Some(Asked { number, at: util::now_rfc3339(), files, face, open: true, why: None, more: Map::new() });
        s.pause = None;
        Ok(())
    })?;
    let step = s.step(&places);
    let hand = handed(ws, &s, "hand-over")?;
    let then = if step == Step::Person { next(ws, &s, &places, &step)? } else { handed(ws, &s, "wait")? };
    Ok(json!({"ok": true, "number": s.number, "step": step.name(), "request": util::slash_path(&request(ws, &s)), "next": format!("{hand}\n\n{then}")}))
}

fn wanted(what: &str, file: &str) -> Wanted {
    Wanted { what: what.into(), file: file.into(), n: None, more: Map::new() }
}

/// The path of a picture that may be a reference. Of a real person nothing is made.
fn reference(ws: &Workspace, s: &State, p: &Picture) -> Result<String, String> {
    if p.made.as_deref() == Some(PHOTO) {
        return Err(format!("picture {} is a photo of a real person: nothing is made after it", p.n));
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
    if face.svg.is_some() {
        return Err(format!(
            "the chosen face {k} is a drawing, and pictures of a program beside it would be two styles. Draw on (seogo newface set {n} --from svg), or have the face made first: seogo newface ask {n} face --like {k}",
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
                let body = match s.now(BODY).filter(|_| !new_body) {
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
    let values = [("command", command), ("agent", id), ("file", &file)];
    let said = guide::fill(text, name, &values);
    Ok(if name == "wait" { format!("{said}\n\n{take}") } else { said })
}

// ------------------------------------------------------------------ what came

/// Whether this file is one that a program put down: then it is generated, whoever says what.
pub(super) fn is_from(ws: &Workspace, n: u32, file: &Path) -> bool {
    let dir = ws.root.join(rel(n)).join(ASKED).canonicalize();
    dir.is_ok_and(|d| file.canonicalize().is_ok_and(|f| f.starts_with(d)))
}

/// `4h44m18s` in seconds.
fn wait_secs(text: &str) -> Result<i64, String> {
    let bad = || format!("--wait {text:?}: give how long it still lasts, e.g. 4h44m");
    let (mut all, mut number) = (0i64, String::new());
    for c in text.trim().chars() {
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
    let s = load(&ws.root, n)?;
    let asked = s.asked.clone().ok_or_else(|| format!("nothing was asked for; `seogo newface show {n}` says what comes next"))?;
    let dir = txn::local_folder(&ws.root, &[FOLDER, &n.to_string(), ASKED, &asked.number.to_string()], false)?;
    let names: Vec<String> = files(&dir).into_iter().map(|(f, _)| f).filter(|f| !f.contains('/')).collect();
    let of = |w: &Wanted| names.iter().filter(|f| f.rsplit_once('.').is_some_and(|(stem, _)| stem == w.file)).cloned().collect::<Vec<_>>();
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
    let (s, ids) = change(&ws.root, n, |s| {
        // (somebody else may have taken them in, or asked for others, since the files were read)
        let Some(now) = s.asked.clone().filter(|a| a.number == asked.number) else { return Err("there is a newer request; call again".into()) };
        new.retain(|(file, _)| now.files.iter().any(|w| w.file == *file && w.n.is_none()));
        let stems: Vec<String> = new.iter().map(|(f, _)| f.clone()).collect();
        let ids = put(ws, s, std::mem::take(&mut new).into_iter().map(|(_, p)| p).collect(), None)?;
        let asked = s.asked.as_mut().ok_or("nothing was asked for")?;
        asked.open = false;
        for (file, id) in stems.iter().zip(&ids) {
            asked.files.iter_mut().filter(|w| w.file == *file).for_each(|w| w.n = Some(*id));
        }
        // (the user may have chosen another face since)
        let of = asked.face;
        s.pictures.iter_mut().filter(|p| of.is_some() && ids.contains(&p.n)).for_each(|p| p.of = of);
        asked.why = why.filter(|_| asked.files.iter().any(|w| w.n.is_none())).map(String::from);
        let (why, faces) = (asked.why.clone(), asked.files.iter().any(|w| w.what == FACE));
        came(s, faces, why.as_deref(), until.clone());
        Ok(ids)
    })?;
    txn::fault::run("newface_take");
    if let Some(id) = s.agent.as_deref().filter(|id| *id != SELF && (why.is_some() || !ids.is_empty())) {
        remember(&ws.root, id, !ids.is_empty(), why.filter(|_| !missing.is_empty()), until)?;
    }
    let mut v = answer(ws, &s, &places)?;
    v["added"] = s.pictures.iter().filter(|p| ids.contains(&p.n)).map(|p| told(ws, &s, p)).collect();
    if !broken.is_empty() {
        v["broken"] = json!(broken);
    }
    if !ids.is_empty() {
        let look = guide::say(&s.lang, "newface.look", &[("n", &n.to_string())]);
        v["next"] = json!(format!("{look}\n\n{}", v["next"].as_str().unwrap_or_default()));
    }
    Ok(v)
}

/// What becomes of it when something did not come: the rules for a program that fails. `faces`: it was
/// asked for candidates.
fn came(s: &mut State, faces: bool, why: Option<&str>, until: Option<String>) {
    let Some(why) = why else {
        (s.pause, s.tries) = (None, 0);
        return;
    };
    let pause = || Some(Pause { why: why.into(), at: util::now_rfc3339(), until, more: Map::new() });
    if faces && s.pictures.iter().any(|p| p.what == FACE) {
        // there is something to choose from. What ended the program ends the rest too
        (s.pause, s.tries) = (if [LIMIT, GONE].contains(&why) { pause() } else { None }, 0);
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

impl Seen {
    fn rests(&self) -> bool {
        let secs = |t: &Option<String>| t.as_deref().and_then(util::rfc3339_secs);
        match secs(&self.until) {
            Some(until) => until > util::now_secs(),
            None => secs(&self.failed).is_some_and(|f| f + REST > util::now_secs()),
        }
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

/// Which programs can be asked here, for the one place where the way is chosen.
pub(super) fn choices(ws: &Workspace, l: &str) -> String {
    let Some(a) = adapter(ws) else { return guide::say(l, "newface.way.none", &[]) };
    let all = a.pictures().unwrap_or_default();
    let m = memory(&ws.root);
    let rests = |id: &str| m.agents.get(id).is_some_and(Seen::rests);
    let (text, command) = a.picture_texts(l);
    let known = m.agents.iter().filter(|(id, s)| s.worked.is_some() && !rests(id)).max_by(|a, b| a.1.worked.cmp(&b.1.worked));
    let mut out = match known {
        Some((id, s)) => {
            let day: String = s.worked.iter().flat_map(|t| t.chars().take(10)).collect();
            guide::say(l, "newface.way.known", &[("agent", id), ("title", &title(ws, id)), ("day", &day)])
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
        let p = Pause { why: s.why.clone().unwrap_or_default(), at: String::new(), until: s.until.clone(), more: Map::new() };
        format!("{}: {}", title(ws, id), reason(l, &p))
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
    let offset = i64::from(crate::pc::utc_offset_hours().unwrap_or(0)) * 3600;
    let at = |secs: i64| util::rfc3339((secs + offset) * 1000);
    let (then, now) = (at(secs), at(util::now_secs()));
    if then[..10] == now[..10] { then[11..16].into() } else { format!("{} {}", &then[..10], &then[11..16]) }
}

/// Why, and until when.
fn reason(l: &str, p: &Pause) -> String {
    let why = if WHYS.contains(&p.why.as_str()) { p.why.as_str() } else { FAILED };
    let said = guide::say(l, &format!("newface.why.{why}"), &[]);
    let until = p.until.as_deref().and_then(util::rfc3339_secs);
    let when = match until {
        _ if why != LIMIT => return said,
        Some(t) if t <= util::now_secs() => guide::say(l, "newface.when.over", &[]),
        Some(t) => guide::say(l, "newface.when.at", &[("time", &clock(t))]),
        None => guide::say(l, "newface.when.unknown", &[]),
    };
    format!("{said}, {when}")
}

fn names(l: &str, all: &[String]) -> String {
    all.iter().map(|w| label(l, w)).collect::<Vec<_>>().join(", ")
}

/// The pictures that were to be drawn by now but are made: why not.
pub(super) fn fell(ws: &Workspace, s: &State) -> Option<String> {
    let p = s.pause.as_ref().filter(|_| !s.by_agent())?;
    let title = title(ws, s.agent.as_deref().unwrap_or_default());
    let plain = if s.style.as_deref() == Some(STYLES[1]) { format!(" {}", guide::say(&s.lang, "newface.fell.realistic", &[])) } else { String::new() };
    Some(guide::say(&s.lang, "newface.fell", &[("title", &title), ("why", &reason(&s.lang, p)), ("plain", &plain)]))
}

/// What is missing and waits. `short`: for a list, or after the last yes.
pub(super) fn missing(ws: &Workspace, s: &State, places: &Places, short: bool) -> Option<String> {
    let p = s.paused()?;
    let open = s.open(places);
    let (l, n) = (s.lang.as_str(), s.number.to_string());
    let part = match p.why.as_str() {
        _ if open.is_empty() => return None,
        GONE if !short => "newface.gone",
        REFUSED if !short => "newface.refused-some",
        _ => "newface.missing",
    };
    let title = title(ws, s.agent.as_deref().unwrap_or_default());
    Some(guide::say(l, part, &[("n", &n), ("what", &names(l, &open)), ("why", &reason(l, p)), ("title", &title)]))
}

/// Refused for what they show: nobody waits for those.
pub(super) fn refused(s: &State) -> bool {
    s.paused().is_some_and(|p| p.why == REFUSED)
}

/// Pictures are missing that can still be made.
pub(super) fn owed(ws: &Workspace, s: &State) -> bool {
    let Ok(now) = ws.snapshot() else { return false };
    !refused(s) && places(&now.cfg).is_ok_and(|(_, p)| missing(ws, s, &p, true).is_some())
}

/// The text of a step whose pictures a program makes. None: the step goes as it does for every way.
pub(super) fn step_text(ws: &Workspace, s: &State, step: &Step) -> Result<Option<String>, String> {
    let (l, n) = (s.lang.as_str(), s.number.to_string());
    let who = s.agent.as_deref().unwrap_or(SELF);
    let say = |part: &str, more: &[(&str, &str)]| guide::say(l, part, &[&[("n", n.as_str())], more].concat());
    if !matches!(step, Step::Candidates | Step::Body | Step::Rest(_)) {
        return Ok(None);
    }
    let text = if s.waits() {
        let at = s.asked.as_ref().and_then(|a| util::rfc3339_secs(&a.at)).map(clock).unwrap_or_default();
        say("newface.waiting", &[("at", &at), ("hand", &handed(ws, s, "hand-over")?), ("wait", &handed(ws, s, "wait")?)])
    } else if s.tries > 0 {
        say("newface.once-more", &[])
    } else {
        match step {
            Step::Candidates if s.pause.as_ref().is_some_and(|p| p.why == REFUSED) => say("newface.refused", &[]),
            Step::Candidates if who == SELF => say("newface.candidates.self", &[]),
            Step::Candidates => say("newface.candidates.agent", &[("title", &title(ws, who))]),
            Step::Body => say("newface.body.agent", &[]),
            Step::Rest(open) => say("newface.rest.agent", &[("names", &names(l, open))]),
            _ => return Ok(None),
        }
    };
    Ok(Some(text))
}

/// Before the candidates, when not all that were asked for came.
pub(super) fn some_came(s: &State) -> Option<String> {
    let a = s.asked.as_ref().filter(|a| !a.open && s.by_agent() && a.files.iter().any(|w| w.what == FACE))?;
    let why = a.why.as_deref()?;
    let now = s.pause.as_ref().filter(|p| p.why == why).map_or_else(|| guide::say(&s.lang, &format!("newface.why.{why}"), &[]), |p| reason(&s.lang, p));
    Some(guide::say(&s.lang, "newface.some", &[("why", &now)]))
}

pub(super) fn meanwhile(s: &State) -> Option<String> {
    s.waits().then(|| guide::say(&s.lang, "newface.meanwhile", &[("n", &s.number.to_string())]))
}

/// How many pictures the programs made for this one.
pub(super) fn so_far(s: &State) -> String {
    s.pictures.iter().filter(|p| p.by.is_some()).count().to_string()
}
