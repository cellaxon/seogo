//! A whole folder out of a backup: `seogo restore <backup> --into <new folder>`.
//!
//! It is made beside its place and gets its name when it is finished, as a folder with a pack does
//! ([`crate::pack::new`]). A folder that is in use is never written over: there is no command for
//! that. [`super::people`] brings single people back into one.
//!
//! The settings of a backup are only files here. No command of its `.seogo/setup.toml` runs before a
//! person says so in the new folder (`seogo setup`).

use super::{Backup, MOST_TEXT, What, made_here};
use crate::memory::MemoryItem;
use crate::pack::{files, import, new};
use crate::perms::Caller;
use crate::store::Workspace;
use crate::util;
use crate::{approval, memory, private, server, tools, txn};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// What the code is for.
pub const GATE: &str = "backup_restore";

/// Where the memories lie when the store of the settings is not in the folder.
const LEFT_OUT: &str = "restored-memories";

/// One call.
#[derive(Debug, Clone, Default)]
pub struct Req {
    pub from: PathBuf,
    pub into: PathBuf,
    pub confirm: Option<String>,
}

/// Show what the new folder would have, or with the right code make it.
pub fn restore(r: &Req) -> Result<Value, String> {
    let into = new::target(&r.into)?;
    let root = new::state()?;
    new::sweep(&root);
    let mut b = Backup::open(&r.from)?;
    if b.list.what == What::Private {
        return Err("this file has only private memories: restore the folder first, and then this file in it, with `seogo restore <file>`".into());
    }
    super::room_for(into.parent(), b.all_bytes())?;
    let made = made_here(&b);
    let config = String::from_utf8(b.text("seogo.toml")?).map_err(|_| "seogo.toml of the backup is no text")?;
    let cfg = server::read_config(config.trim_start_matches('\u{feff}')).map_err(|e| format!("seogo.toml of the backup: {e}"))?;
    let mut shown = json!({
        "backup": b.json(made.as_ref()), "folder": util::display_path(&into), "people": b.list.people.len(), "rooms": b.list.rooms.len(),
        "about": "it has rules and settings, and agents in that folder will follow them. No command of its `.seogo/setup.toml` runs by itself",
    });
    let programs = b.programs();
    let left_out = (!programs.is_empty()).then(|| {
        let first: Vec<String> = programs.iter().take(5).map(|p| super::shown(p)).collect();
        json!([{"why": "programs and scripts: `seogo backup` puts none in, so somebody else did", "count": programs.len(), "first": first}])
    });
    if let Some(l) = &left_out {
        shown["left_out"] = l.clone();
    }
    let code = txn::sha256(json!([b.id, into.to_string_lossy()]).to_string().as_bytes()).rsplit(':').next().unwrap_or_default()[..16].to_string();
    if r.confirm.as_deref() != Some(code.as_str()) {
        let who = Caller { role: String::new(), room: String::new(), actor: "seogo restore".into() };
        let files = json!([{"path": util::display_path(&into), "action": "a new folder out of a backup", "diff": ""}]);
        import::ask(&root, (GATE, &code), &[util::display_path(&into)], files, &who, false)?;
        shown["dry_run"] = json!(true);
        shown["confirm"] = json!(code);
        shown["confirmation_required"] = json!(say_yes(&code));
        if r.confirm.is_some() {
            shown["next"] = json!("the backup or the place changed since that code, or it is another one: show this again and ask again");
        }
        return Ok(shown);
    }
    approval::given(&root, &code, GATE)?;
    let items = b.memories()?;
    let place = Store::of(&cfg);
    let (check, files) = new::made_beside(&into, &root, |dir| {
        let files = unpack(&mut b, dir)?;
        txn::fault::run("restore_files");
        place.write(dir, &items)?;
        // what was deleted for good before the backup stays so in the new folder
        place.gone(dir, &b.list.purged)?;
        // (a folder that had errors is put back as it was, and that is said)
        let check = Workspace::open(dir, None).and_then(|ws| {
            let check = tools::check(&ws);
            ws.close_memory();
            check
        });
        new::without_state(dir)?;
        Ok((check, files))
    })?;
    let _ = approval::take(&root, &code, GATE);
    let mut next = vec![
        "tell the user where the new folder is and what is in it".to_string(),
        "in it, `seogo setup` shows what it would do on this computer: show that too, and ask before `seogo setup --apply`".into(),
    ];
    if made.as_ref().is_some_and(|m| Path::new(&m.root).join("seogo.toml").is_file()) {
        next.push(format!(
            "the old folder is still there and both have port {} in seogo.toml: give the new one another `[server] port` before servers run for both",
            cfg.server.port
        ));
    }
    if cfg.permissions.room_tokens_file.is_some() {
        next.push("the tokens of the rooms are not in a backup: make new ones there with `seogo token <room>`".into());
    }
    if b.list.private_left_out > 0 {
        next.push("private memories come from a file of their own: `seogo restore <that file>` in the new folder".into());
    }
    if let Store::Aside = place {
        next.push(format!("the settings keep the memories outside of the folder ({:?}), and that place is not touched: they are in {LEFT_OUT}/, and `seogo migrate --from markdown:{LEFT_OUT} --to <backend>:<path> --merge` puts them where the user wants them", cfg.memory.as_ref().map(|m| m.path.as_str()).unwrap_or_default()));
    }
    let mut out = json!({
        "ok": true, "folder": util::display_path(&into), "files": files, "memories": items.len(), "people": b.list.people.len(), "rooms": b.list.rooms.len(), "next": next,
    });
    if let Some(l) = left_out {
        out["left_out"] = l;
    }
    match check {
        Ok(c) if c["ok"] == true => {}
        Ok(c) => out["check"] = json!({"errors": c["errors"], "note": "`seogo check` says this in the new folder; it may have been so in the old one too"}),
        Err(e) => out["check"] = json!({"errors": [e]}),
    }
    if !b.list.missing.is_empty() {
        out["missing"] = json!({"count": b.list.missing.len(), "note": "registered files that were not on the computer where the backup was made"});
    }
    Ok(out)
}

fn say_yes(code: &str) -> String {
    format!(
        "nothing was made. Show the user all of this: when the backup was made and of which folder, what is in it, and where the new folder would be. Ask. Only after a clear yes run the same command again with --confirm {code} (it works once, for 30 minutes)"
    )
}

/// All files of the folder but programs.
fn unpack(b: &mut Backup, dir: &Path) -> Result<usize, String> {
    std::fs::create_dir(dir).map_err(|e| format!("{}: {e}", util::display_path(dir)))?;
    let names: Vec<String> = b.files().map(|(rel, _)| rel.to_string()).filter(|rel| !files::is_a_program(rel)).collect();
    for rel in &names {
        #[cfg(windows)]
        if let Some(why) = rel.split('/').find_map(txn::not_on_windows) {
            return Err(format!("{rel}: {why}; this folder can only be put back where it was made"));
        }
        let path = txn::safe_path(dir, rel)?;
        let e = |e: std::io::Error| format!("{}: {e}", util::display_path(&path));
        path.parent().map_or(Ok(()), std::fs::create_dir_all).map_err(e)?;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(e)?;
        b.file(rel, &mut f)?;
    }
    Ok(names.len())
}

/// Where the memories go.
enum Store {
    None,
    /// The store that the settings name, in the new folder.
    Own {
        kind: String,
        path: String,
        owner_type: Option<String>,
    },
    Aside,
}

impl Store {
    fn of(cfg: &crate::config::Config) -> Store {
        let Some(m) = &cfg.memory else { return Store::None };
        let path = m.path.replace('\\', "/");
        let path = path.trim_start_matches("./").trim_end_matches('/').to_string();
        if txn::plain_path(&path).is_err() || super::never(&path) {
            return Store::Aside;
        }
        Store::Own { kind: m.backend.clone(), path, owner_type: (m.owner_types.len() == 1).then(|| m.owner_types[0].clone()) }
    }

    fn gone(&self, dir: &Path, ids: &[String]) -> Result<(), String> {
        match self {
            Store::Own { kind, path, .. } => private::add_gone(kind, &txn::safe_path(dir, path)?, ids),
            _ => private::add_gone("markdown", &dir.join(LEFT_OUT), ids),
        }
    }

    fn write(&self, dir: &Path, items: &[MemoryItem]) -> Result<(), String> {
        let (kind, path, owner_type) = match self {
            _ if items.is_empty() => return Ok(()),
            Store::None => ("markdown", LEFT_OUT, None),
            Store::Aside => ("markdown", LEFT_OUT, None),
            Store::Own { kind, path, owner_type } => (kind.as_str(), path.as_str(), owner_type.clone()),
        };
        let path = txn::safe_path(dir, path)?;
        path.parent().map_or(Ok(()), std::fs::create_dir_all).map_err(|e| e.to_string())?;
        let store = memory::open_typed(kind, &path, "Active", "Archived", owner_type)?;
        store.replace_all(items)?;
        store.flush()
    }
}

/// A text of a backup by itself, for whoever looks at one before it is put anywhere.
pub(super) fn is_a_text(b: &Backup, rel: &str) -> bool {
    crate::files::media(rel).is_none() && b.bytes(rel) <= MOST_TEXT
}
