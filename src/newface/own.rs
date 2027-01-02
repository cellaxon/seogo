//! Pictures of the user's own, one or a whole set at once: which place each one gets.
//!
//! What a picture shows is for the agent to see, and the guide says what to look for. seogo takes the files
//! in, tells what can be measured ([`measured`]), and keeps the places that the agent found as a suggestion
//! ([`State::list`]) until the user said yes ([`place`]). Until then nothing that was there changes.

use super::*;

/// What a picture should have at least for its place, in pixels: the shorter side, and the side of the square
/// with the face. The last one is for expressions, which are shown with [`faces::SIDE`].
const ENOUGH: [(&str, usize, usize); 5] = [(FACE, 512, 200), (BODY, 480, 60), (SCENE, 480, 60), (EXTRA, 320, 0), ("", faces::SIDE as usize, 100)];

/// Tell what can be measured of a picture, and which one it would replace.
pub(super) fn measured(s: &State, p: &Picture, file: &Path, v: &mut Value) {
    if let Some((w, h)) = faces::shape(file) {
        v["size"] = json!(format!("{w}x{h}"));
        let face = p.square.map(|q| q[2] as usize * w / 1000);
        if let Some(f) = face {
            v["face_pixels"] = json!(f);
        }
        let enough = ENOUGH.iter().find(|(what, ..)| *what == p.what || what.is_empty());
        if let Some((_, side, least)) = enough.filter(|_| p.what != ASIDE) {
            if w.min(h) < *side {
                v["too_small"] = json!(guide::say(&s.lang, "newface.small.side", &[("least", &side.to_string())]));
            } else if let Some(f) = face.filter(|f| f < least) {
                v["too_small"] = json!(guide::say(&s.lang, "newface.small.head", &[("pixels", &f.to_string()), ("least", &least.to_string())]));
            }
        }
    }
    if s.list.contains(&p.n)
        && let Some(now) = s.now(&p.what)
    {
        v["replaces"] = json!(now.n);
    }
}

/// The pictures that wait for a yes, each with its place.
pub(super) fn list(ws: &Workspace, s: &State) -> String {
    let line = |p: &Picture| {
        let abs = ws.root.join(rel(s.number)).join(TAKEN).join(&p.file);
        let mut v = json!({});
        measured(s, p, &abs, &mut v);
        let mut about: Vec<String> = ["size", "too_small"].iter().filter_map(|k| v[*k].as_str().map(String::from)).collect();
        about.extend(v["replaces"].as_u64().map(|k| guide::say(&s.lang, "newface.places.replaces", &[("k", &k.to_string())])));
        format!("- {}, {} ({}): `{}`", p.n, label(&s.lang, &p.what), about.join("; "), faces::line(&p.n.to_string(), &abs))
    };
    s.pictures.iter().filter(|p| s.list.contains(&p.n)).map(line).collect::<Vec<_>>().join("\n")
}

/// How pictures of the user are brought and sorted.
pub(super) fn bring(ws: &Workspace, s: &State, places: &Places) -> String {
    let l = s.lang.as_str();
    let dir = format!("{}/", util::slash_path(&ws.root.join(rel(s.number))));
    let real = if s.is_real() { format!(" {}", guide::say(l, "newface.own.real", &[])) } else { String::new() };
    let extra = if places.has(EXTRA) { format!(" {}", guide::say(l, "newface.own.extra", &[])) } else { String::new() };
    guide::say(l, "newface.own", &[("n", &s.number.to_string()), ("dir", &dir), ("real", &real), ("extra", &extra)])
}

pub(super) fn places_text(s: &State, places: &Places, list: &str) -> String {
    let n = s.number.to_string();
    // (a new face takes the place of the whole set)
    let of_list = |p: &&Picture| s.list.contains(&p.n);
    let face = s.pictures.iter().filter(of_list).any(|p| p.what == FACE);
    let rest: Vec<String> = s.expressions().iter().map(|p| p.n.to_string()).collect();
    let keep = if face && s.face().is_some() && !rest.is_empty() {
        format!("\n- {}", guide::say(&s.lang, "newface.places.face", &[("n", &n), ("numbers", &rest.join(", "))]))
    } else {
        String::new()
    };
    guide::say(&s.lang, "newface.places", &[("n", &n), ("pictures", list), ("keep", &keep), ("missing", &missing(s, places))])
}

/// What the user gave no picture for, in one sentence. Nothing where the pictures come from somebody else.
pub(super) fn missing(s: &State, places: &Places) -> String {
    let comes = |w: &str| s.pictures.iter().any(|p| s.list.contains(&p.n) && same(&p.what, w));
    // (with a new face those from before do not stay)
    let stay = s.expressions().into_iter().filter(|_| !comes(FACE));
    let names: BTreeSet<String> = on_the_list(s).filter(|p| is_expression(p)).chain(stay).map(|p| p.what.to_lowercase()).collect();
    let is_open = |w: &String| w != SCENE && !comes(w) && (w == BODY || names.len() < three(&s.lang).len());
    let open: Vec<String> = s.missing(places).into_iter().filter(is_open).map(|w| label(&s.lang, &w)).collect();
    if open.is_empty() || s.way() != WAYS[1] || s.skips(FACE) {
        return String::new();
    }
    format!(" {}", guide::say(&s.lang, "newface.own.missing", &[("what", &open.join(", "))]))
}

fn is_expression(p: &Picture) -> bool {
    !SLOTS.contains(&p.what.as_str())
}

/// Places of which each has one picture.
fn is_for_one(what: &str) -> bool {
    ![EXTRA, ASIDE].contains(&what)
}

fn on_the_list(s: &State) -> impl Iterator<Item = &Picture> {
    s.pictures.iter().filter(|p| s.list.contains(&p.n))
}

/// The registry takes a file for one expression, and says so only in the middle of it.
pub(super) fn no_twins(s: &State) -> Result<(), String> {
    let all: Vec<&Picture> = s.expressions().into_iter().chain(on_the_list(s).filter(|p| is_expression(p))).collect();
    let new = |p: &Picture| !s.done.values().any(|d| d.n == Some(p.n));
    for (i, p) in all.iter().enumerate() {
        if let Some(q) = all[..i].iter().find(|q| (new(p) || new(q)) && q.sha256 == p.sha256 && !same(&q.what, &p.what)) {
            return Err(format!("{} and {}: that is the same picture twice, and one picture is for one expression. Nothing was changed", q.what, p.what));
        }
    }
    Ok(())
}

/// These have their places now, by the word of the user. The only face among them is the chosen one, and the
/// others go with the face that counts then.
pub(super) fn settle(s: &mut State, ids: &[u32]) {
    let what: Vec<(u32, String)> = s.pictures.iter().filter(|p| ids.contains(&p.n)).map(|p| (p.n, p.what.clone())).collect();
    let faces: Vec<u32> = what.iter().filter(|(_, w)| w == FACE).map(|(k, _)| *k).collect();
    if let [k] = faces[..] {
        s.chosen.insert(FACE.into(), k);
    }
    let face = s.face().map(|f| f.n);
    for (k, w) in what {
        s.skipped.retain(|x| !same(x, &w));
        if [FACE, EXTRA, ASIDE].contains(&w.as_str()) {
            continue;
        }
        s.pictures.iter_mut().filter(|p| p.n == k).for_each(|p| p.of = face);
        s.chosen.retain(|x, _| !same(x, &w));
        s.chosen.insert(w, k);
    }
}

/// The user said yes to the places that were suggested, with these changes, and maybe how all of them were
/// made. Without a suggestion: give pictures that are there another place.
pub fn place(ws: &Workspace, n: u32, changes: &[(u32, String)], made: Option<&str>) -> Result<Value, String> {
    let cfg = ws.config()?;
    let (_, places) = places(&cfg)?;
    let made = pictures::made(made, false)?;
    let changes = changes.iter().map(|(k, w)| Ok((*k, what_of(w)?))).collect::<Result<Vec<(u32, String)>, String>>()?;
    for (i, (k, what)) in changes.iter().enumerate() {
        if let Some((j, w)) = changes[..i].iter().find(|(j, w)| j == k || is_for_one(w) && same(w, what)) {
            return Err(format!("{j}={w} and {k}={what}: a place has one picture, and a picture one place. Ask the user which one it is"));
        }
    }
    let (s, (ids, aside)) = change(ws, &places, n, |s| {
        let mut ids = std::mem::take(&mut s.list);
        // (one that had the place after an earlier yes, and is not registered: it stays as a further try)
        let named = |n: u32| changes.iter().any(|(k, _)| *k == n);
        let had = changes.iter().filter(|(_, w)| is_for_one(w)).filter_map(|(_, w)| s.now(w)).map(|p| p.n);
        let mut aside: Vec<u32> = had.filter(|n| !named(*n) && !s.done.values().any(|d| d.n == Some(*n))).collect();
        for (k, what) in &changes {
            if !places.has(what) {
                return Err(guide::say(&s.lang, "newface.no-place", &[("what", &label(&s.lang, what))]));
            }
            // (an expression keeps the way it was written first)
            let what = s.pictures.iter().find(|q| same(&q.what, what)).map_or(what.clone(), |q| q.what.clone());
            let taken = s.done.values().any(|d| d.n == Some(*k));
            let p = s.pictures.iter_mut().find(|p| p.n == *k).ok_or_else(|| format!("there is no picture {k}; `seogo newface show {n}` lists them"))?;
            if taken && p.what != what {
                return Err(format!("picture {k} is registered as {}; `add` its file again for another place", p.what));
            }
            s.chosen.retain(|_, c| c != k);
            (p.what, p.gone) = (what, false);
            if !ids.contains(k) {
                ids.push(*k);
            }
        }
        if ids.is_empty() {
            return Err("nothing waits for a place; name what should change, e.g. 3=smile".into());
        }
        // what the user says wins: the one that was suggested for that place goes aside
        for p in s.pictures.iter_mut().filter(|p| ids.contains(&p.n) && is_for_one(&p.what) && !named(p.n)) {
            if changes.iter().any(|(_, w)| same(w, &p.what)) {
                p.what = ASIDE.into();
                aside.push(p.n);
            }
        }
        let placed: Vec<&Picture> = s.pictures.iter().filter(|p| ids.contains(&p.n) && is_for_one(&p.what)).collect();
        for (i, p) in placed.iter().enumerate() {
            if let Some(q) = placed[..i].iter().find(|q| same(&q.what, &p.what)) {
                return Err(format!("pictures {} and {} are both for {}: name the one that it is, e.g. {0}={2}; the other one is put aside", q.n, p.n, p.what));
            }
        }
        if let Some(how) = made {
            s.pictures.iter_mut().filter(|p| ids.contains(&p.n)).for_each(|p| p.made = Some(how.into()));
        }
        if let Some(p) = s.pictures.iter().find(|p| ids.contains(&p.n) && p.what == FACE && p.svg.is_none() && p.made.is_none()) {
            return Err(format!("picture {}: {UNSAID}", p.n));
        }
        settle(s, &ids);
        no_twins(s)?;
        let many = s.expressions().len();
        if many > faces::MOST_EXPRESSIONS {
            return Err(format!("that would be {many} expressions, and {} is the most", faces::MOST_EXPRESSIONS));
        }
        Ok((ids, aside))
    })?;
    let mut v = answer(ws, &s, &places)?;
    // (another chat may have put some on the list: the user hears all that is confirmed)
    let placed: Vec<&Picture> = s.pictures.iter().filter(|p| ids.contains(&p.n) && p.what != ASIDE).collect();
    v["placed"] = placed.iter().map(|p| json!({"number": p.n, "what": p.what})).collect();
    let all: Vec<String> = placed.iter().map(|p| format!("{} {}", p.n, label(&s.lang, &p.what))).collect();
    let mut said = guide::say(&s.lang, "newface.placed", &[("all", &all.join(", "))]);
    if !aside.is_empty() {
        v["aside"] = json!(aside);
        let numbers: Vec<String> = aside.iter().map(u32::to_string).collect();
        said += &format!(" {}", guide::say(&s.lang, "newface.placed.aside", &[("numbers", &numbers.join(", "))]));
    }
    v["next"] = json!(format!("{said}\n\n{}", v["next"].as_str().unwrap_or_default()));
    Ok(v)
}
