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
                v["too_small"] = json!(format!("{w}x{h}: for this place the shorter side has at least {side} pixels"));
            } else if face.is_some_and(|f| f < *least) {
                v["too_small"] = json!(format!("the face has {} pixels: for this place at least {least}", face.unwrap_or(0)));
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
    let expressions = s.pictures.iter().filter(|p| s.list.contains(&p.n) && !SLOTS.contains(&p.what.as_str())).count();
    let is_open = |w: &String| w != SCENE && !comes(w) && (w == BODY || expressions < three(&s.lang).len());
    let open: Vec<String> = s.missing(places).into_iter().filter(is_open).map(|w| label(&s.lang, &w)).collect();
    if open.is_empty() || s.way() != WAYS[1] || s.skips(FACE) {
        return String::new();
    }
    format!(" {}", guide::say(&s.lang, "newface.own.missing", &[("what", &open.join(", "))]))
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
    let (s, ()) = change(&ws.root, n, |s| {
        let mut ids = std::mem::take(&mut s.list);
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
            p.what = what;
            if !ids.contains(k) {
                ids.push(*k);
            }
        }
        if ids.is_empty() {
            return Err("nothing waits for a place; name what should change, e.g. 3=smile".into());
        }
        if let Some(how) = made {
            s.pictures.iter_mut().filter(|p| ids.contains(&p.n)).for_each(|p| p.made = Some(how.into()));
        }
        settle(s, &ids);
        let many = s.expressions().len();
        if many > faces::MOST_EXPRESSIONS {
            return Err(format!("that would be {many} expressions, and {} is the most", faces::MOST_EXPRESSIONS));
        }
        Ok(())
    })?;
    answer(ws, &s, &places)
}
