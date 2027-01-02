//! Somebody who is in the workspace already, and gets pictures, or other ones.
//!
//! [`start`] begins with the steps that are done: the person, and the pictures that the registry has of them,
//! of which seogo takes a copy. From there it is the way of somebody new, so what is missing comes in the same
//! order, a new set begins with a new face, and `register` puts it in the place of the old one. One person
//! has one state: to begin again with them goes on with it.

use super::*;
use crate::graph::Node;
use crate::store::Snapshot;

/// Most people that [`people`] tells of.
const MOST: usize = 60;

/// A registered picture of somebody: as [`State::done`] calls it, and what it is for.
struct Has<'a> {
    key: String,
    what: String,
    node: &'a Node,
    /// `newface` registered it, or it is the portrait itself. Anything else may be for something that seogo does
    /// not know, like a coat.
    sure: bool,
}

/// The file has the name that [`put`] gives: `7-body`, in a place for photos behind the day.
fn is_named(n: &Node, what: &str) -> bool {
    let path = n.get_str("path");
    let stem = Path::new(&path).file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    let mut parts: Vec<&str> = stem.split('-').collect();
    let digits = |p: &str, many: usize| p.len() == many && p.chars().all(|c| c.is_ascii_digit());
    if parts.len() > 3 && digits(parts[0], 4) && digits(parts[1], 2) && digits(parts[2], 2) {
        parts.drain(..3);
    }
    matches!(parts[..], [n, w, ..] if w == what && !n.is_empty() && digits(n, n.len()))
}

fn is_labelled(n: &Node, what: &str) -> bool {
    let text = n.get_str("description");
    guide::languages().any(|l| text.starts_with(&format!("{}:", label(l, what))))
}

/// The pictures of theirs that are in use, and how many photos there are. Nobody replaces those.
fn registered<'s>(ws: &Workspace, s: &'s Snapshot, places: &Places, ty: &str, id: &str) -> (Vec<Has<'s>>, usize) {
    let files = s.cfg.resources.as_ref().map_or("", |rc| rc.node_type.as_str());
    let of = |kind: Option<&ResourceKind>| -> Vec<&'s Node> {
        let Some(kind) = kind else { return Vec::new() };
        let is = |n: &Node| n.get_str("kind") == kind.name && n.get_str("owner") == id && n.get_str("owner_type") == ty && n.get_str("status") == "active";
        s.graph.of_type(files).map(|(_, n)| n).filter(|n| is(n)).collect()
    };
    let mut all = Vec::new();
    let portrait = of(Some(places.portrait)).pop();
    let mut add = |key: &str, what: &str, node: &'s Node, sure: bool| all.push(Has { key: key.into(), what: what.into(), node, sure });
    if let Some(p) = portrait {
        add("portrait", FACE, p, true);
    }
    let references = of(places.reference);
    // (the registry has only words for what a reference shows: a full figure is a high picture)
    let high = |n: &Node| faces::shape(&ws.root.join(n.get_str("path"))).is_some_and(|(w, h)| h * 10 >= w * 13);
    let is_face = |n: &&&Node| is_named(n, FACE) || portrait.is_some_and(|p| p.get_str("sha256") == n.get_str("sha256"));
    let newest = || references.iter().rev();
    let body = newest().find(|n| is_named(n, BODY)).or_else(|| newest().find(|n| is_labelled(n, BODY)));
    if let Some(b) = body.or_else(|| newest().find(|n| !is_face(n) && !is_labelled(n, FACE) && high(n))) {
        add("reference-body", BODY, b, is_named(b, BODY));
    }
    if let Some(f) = newest().find(is_face).or_else(|| newest().find(|n| is_labelled(n, FACE))) {
        add("reference-face", FACE, f, is_face(&f));
    }
    for n in of(places.expression) {
        if let Ok(e) = faces::expression(&n.get_str(ResourceKind::EXPRESSION)) {
            add(&format!("expression-{}", e.to_lowercase()), &e, n, true);
        }
    }
    let photos = of(places.photo);
    if let Some(s) = photos.iter().rev().find(|n| is_named(n, SCENE)) {
        add(SCENE, SCENE, s, true);
    }
    (all, photos.len())
}

/// A copy of a registered picture, with the drawing it was made from.
fn copied(ws: &Workspace, rc: &ResourcesConfig, h: &Has) -> Result<New, String> {
    let path = h.node.get_str("path");
    let file = faces::file(&ws.root, &path).ok_or_else(|| {
        format!("{path} is registered for them, and its file is not on this computer. Bring it here first, or archive it (resource_delete); nothing was begun")
    })?;
    let drawing = file.with_extension("svg");
    let svg = Some(drawing).filter(|p| *p != file && crate::convert::is_svg_file(p)).and_then(|p| std::fs::read(p).ok());
    let (from, out) = (Incoming::new(ws)?, Incoming::new(ws)?);
    let io = |e: std::io::Error| format!("{path}: {e}");
    util::write_new_file(&from.abs, &std::fs::read(&file).map_err(io)?).map_err(io)?;
    convert::shown(&from.abs, &out.abs, rc.max_bytes).map_err(|e| format!("{path}: {e}"))?;
    Ok(New {
        what: h.what.clone(),
        webp: std::fs::read(&out.abs).map_err(io)?,
        made: pictures::made_of(h.node).or_else(|| svg.as_ref().map(|_| "drawn".into())),
        svg,
        text: h.node.get_str("description"),
        square: faces::square_of(h.node),
        request: None,
    })
}

/// Bring the state in line with what is registered, for the pictures that it knows. Every command reads it through
/// here, so what comes next is right also after somebody archived a picture, after a registration that was broken off
/// before it was noted, and with a record of an older seogo.
pub(super) fn agree(ws: &Workspace, places: &Places, s: &mut State) {
    for (key, d) in &s.done {
        if let Some(n) = d.n {
            s.was.entry(State::was_key(key, n)).or_insert_with(|| d.id.clone());
        }
    }
    let Some(owner) = s.done.get(PERSON).map(|d| d.id.clone()) else { return };
    let Ok(snap) = ws.snapshot() else { return };
    let Some(ty) = snap.cfg.resources.as_ref().map(|rc| rc.node_type.as_str()) else { return };
    let node = |id: &str| snap.graph.node(ty, id).map(|i| &snap.graph.nodes[i]);
    let is_out = |id: &str| node(id).is_some_and(|n| n.get_str("status") != "active");
    // written, and not noted. (Where the one before is still in use, `register` has to archive it first.)
    let left: Vec<(String, Picture)> = s.left(places).into_iter().map(|(k, p)| (k, p.clone())).collect();
    for (key, p) in left {
        if s.done.get(&key).is_none_or(|d| is_out(&d.id))
            && let Some(id) = places.kind_of(&key, &p).and_then(|kind| found(ws, kind, &owner, &p, "active"))
        {
            s.has_now(key, id, p.n);
        }
    }
    // somebody archived it: it is missing, and comes back only when it is chosen again
    let counted: Vec<u32> = s.counting().iter().map(|p| p.n).collect();
    for (key, d) in s.done.clone() {
        let Some(p) = d.n.and_then(|n| s.picture(n)).filter(|_| is_out(&d.id) && key != "reference-face").cloned() else { continue };
        // (another one is in its place: `start` takes that in)
        let has_its_place = |n: &Node, kind: &ResourceKind| {
            let of_them = n.get_str("owner") == owner && n.get_str("kind") == kind.name && n.get_str("status") == "active";
            of_them && (kind.single || same(&n.get_str(ResourceKind::EXPRESSION), &p.what))
        };
        let kind = places.kind_of(&key, &p).filter(|k| k.one_each());
        if kind.is_some_and(|k| snap.graph.of_type(ty).any(|(_, n)| has_its_place(n, k))) {
            continue;
        }
        s.done.remove(&key);
        if counted.contains(&p.n) {
            s.pictures.iter_mut().filter(|q| q.n == p.n).for_each(|q| q.gone = true);
            s.chosen.retain(|_, n| *n != p.n);
        }
    }
    // and how it was made may be written down by now
    for d in s.done.values() {
        if let Some(made) = node(&d.id).and_then(pictures::made_of) {
            s.pictures.iter_mut().filter(|p| Some(p.n) == d.n).for_each(|p| p.made = Some(made.clone()));
        }
    }
}

/// Take in what the workspace has of them and the state does not know: all of it at the beginning, and later
/// what somebody put there. With another portrait everything goes with that one.
fn adopt(ws: &Workspace, places: &Places, s: &mut State, all: &[Has]) -> Result<(), String> {
    // (a registration was broken off: what it wrote last may not be noted yet, and it goes on first)
    if !s.list.is_empty() || (!s.pictures.is_empty() && !s.left(places).is_empty()) {
        return Ok(());
    }
    let known = |s: &State, h: &Has| s.done.get(&h.key).is_some_and(|d| d.id == h.node.id);
    let Some(portrait) = all.iter().find(|h| h.key == "portrait") else { return Ok(()) };
    let other_face = !known(s, portrait);
    let mut new: Vec<(&Has, New)> = Vec::new();
    for h in all.iter().filter(|h| h.key != "reference-face" && !known(s, h)) {
        new.push((h, copied(ws, places.rc, h)?));
    }
    let (has, files): (Vec<&Has>, Vec<New>) = new.into_iter().unzip();
    let ids = put(ws, s, files, None, None, false)?;
    for (h, n) in has.iter().zip(&ids) {
        s.pictures.iter_mut().filter(|p| p.n == *n).for_each(|p| p.there = true);
        s.chosen.retain(|k, _| !same(k, &h.what));
        s.chosen.insert(h.what.clone(), *n);
        s.has_now(h.key.clone(), h.node.id.clone(), *n);
        s.done.entry(h.key.clone()).and_modify(|d| d.unsure = !h.sure);
    }
    let Some(face) = s.chosen.get(FACE).copied() else { return Ok(()) };
    if let Some(f) = all.iter().find(|h| h.key == "reference-face").filter(|f| !known(s, f) || other_face) {
        s.has_now(f.key.clone(), f.node.id.clone(), face);
        s.done.entry(f.key.clone()).and_modify(|d| d.unsure = !f.sure);
    }
    let of_now: Vec<u32> = all.iter().filter(|h| h.what != FACE).filter_map(|h| s.done.get(&h.key)?.n).collect();
    for p in s.pictures.iter_mut().filter(|p| if other_face { of_now.contains(&p.n) } else { ids.contains(&p.n) && p.what != FACE }) {
        (p.of, p.there) = (Some(face), true);
    }
    Ok(())
}

/// The state of somebody, by their id.
fn of_them(root: &Path, id: &str) -> Option<State> {
    numbers(root).into_iter().rev().filter_map(|n| load(root, n).ok()).find(|s| s.done.get(PERSON).is_some_and(|d| d.id == id))
}

pub(super) fn start(ws: &Workspace, t: &TypeDef, places: &Places, a: &About, id: &str) -> Result<Value, String> {
    let said = a.looks.as_deref().map(looks).transpose()?;
    let style = a.style.as_deref().map(agent::style).transpose()?;
    let who = agent::who(ws, a.from.as_deref(), a.agent.as_deref())?;
    let asked_for = who.is_some();
    // (what is registered is read under the lock: another chat may be registering for them)
    let locked = lock(&ws.root)?;
    let snap = ws.snapshot()?;
    let node = &snap.graph.nodes[crate::bundle::resolve_exact(&snap.graph, id, std::slice::from_ref(&t.name))?];
    if persona::ended(&snap.cfg, node) {
        return Err(format!("{} ({}) left, so they get no pictures. Somebody who left can come back: workspace_guide(topic=\"person\")", node.label, node.id));
    }
    let (all, photos) = registered(ws, &snap, places, &t.name, &node.id);
    let (s, out) = {
        let before = of_them(&ws.root, &node.id);
        // (nobody chose a way yet, or it was open whether anything may be made)
        let open = before.as_ref().is_none_or(|s| s.step(places) == Step::Origin && s.way() == WAYS[0]);
        let mut s = match before {
            Some(mut s) => {
                agree(ws, places, &mut s);
                s
            }
            None => {
                let looks = said
                    .clone()
                    .ok_or("--looks: say in one line what they look like, as their card and their texts have it; no name, and nothing about the user")?;
                begun(&ws.root, crate::summary::text::language(a.lang.as_deref()).into(), looks)?
            }
        };
        // (also who came by `newface`: now they are here. Their card is theirs: of it only what the answers name)
        s.there = true;
        let fields = node.fields.iter().filter(|(k, _)| *k == "name").map(|(k, v)| (k.clone(), v.clone())).collect();
        s.person = Some(Person { fields, docs: Map::new(), more: Map::new() });
        s.done.entry(PERSON.into()).or_insert_with(|| Done::new(node.id.clone(), None));
        if let Some(l) = a.lang.as_deref().filter(|l| guide::languages().any(|x| x == *l)) {
            s.lang = l.into();
        }
        s.looks = said.unwrap_or(s.looks);
        s.style = style.or(s.style);
        adopt(ws, places, &mut s, &all)?;
        if photos > 0 && s.now(SCENE).is_none() {
            s.skipped.insert(SCENE.into());
        }
        let mut out = false;
        if let Some((from, agent)) = who {
            agent::may_make(&s, &from)?;
            if (s.way(), s.agent.as_deref()) != (from.as_str(), agent.as_deref()) {
                out = agent::turn(&mut s, from, agent);
            }
        } else if s.is_real() && s.way() != WAYS[1] {
            out = agent::turn(&mut s, WAYS[1].into(), None);
        } else if open
            && !s.is_unsaid()
            && let Some(face) = s.face().map(|f| (f.n, f.kind().is_none_or(|k| k == OTHER)))
        {
            // what is made goes with the portrait, and where nothing does, only the user has more of them
            out = if face.1 { agent::turn(&mut s, WAYS[1].into(), None) } else { agent::follow(ws, &mut s, face.0) };
        }
        save(&ws.root, &s)?;
        (s, out)
    };
    drop(locked);
    txn::fault::run("newface_there");
    let mut v = answer(ws, &s, places)?;
    v["has"] = s.counting().into_iter().map(|p| told(ws, &s, p)).collect();
    let other = ![Step::Places, Step::Origin].contains(&s.step(places)) && s.way() == WAYS[1] && s.face().is_some();
    if other {
        v["next"] = json!(beside_no_kind(ws, &s, places, asked_for));
    }
    if out {
        agent::told_to_stop(ws, &s, &mut v);
    }
    Ok(v)
}

/// Nothing that is made goes with their portrait: the user brings more, or is asked what they want.
fn beside_no_kind(ws: &Workspace, s: &State, places: &Places, asked_for: bool) -> String {
    let missing = s.missing(places);
    if asked_for || s.is_real() || missing.is_empty() {
        own::bring(ws, s, places)
    } else {
        let what: Vec<String> = missing.iter().map(|w| label(&s.lang, w)).collect();
        let values = [("n", s.number.to_string()), ("name", s.name()), ("missing", what.join(", ")), ("way", agent::way_text(ws, &s.lang))];
        guide::say(&s.lang, "newface.there.other", &values.each_ref().map(|(k, v)| (*k, v.as_str())))
    }
}

/// Who is here, and which pictures they have: for somebody who asks for those that are missing.
pub(super) fn people(ws: &Workspace, places: &Places) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let Some(t) = guide::person_type(&s.cfg) else { return Ok(json!([])) };
    let all: Vec<&Node> = s.graph.of_type(&t.name).map(|(_, n)| n).filter(|n| !persona::ended(&s.cfg, n)).collect();
    let one = |n: &Node| {
        let (has, photos) = registered(ws, &s, places, &t.name, &n.id);
        let portrait = has.iter().find(|h| h.key == "portrait").map_or("none".into(), |h| {
            let svg = ws.root.join(h.node.get_str("path")).with_extension("svg").is_file();
            pictures::made_of(h.node)
                .filter(|m| m != "drawn" || !svg)
                .unwrap_or_else(|| if svg { "drawn here".into() } else { "nobody wrote down how it was made".into() })
        });
        let expressions: Vec<&str> = has.iter().filter(|h| h.key.starts_with("expression-")).map(|h| h.what.as_str()).collect();
        json!({"id": n.id, "name": n.label, "portrait": portrait, "whole_body": has.iter().any(|h| h.what == BODY), "expressions": expressions, "photos": photos})
    };
    let mut list: Vec<Value> = all.iter().take(MOST).map(|n| one(n)).collect();
    if all.len() > MOST {
        list.push(json!({"not_listed": all.len() - MOST}));
    }
    Ok(list.into())
}
