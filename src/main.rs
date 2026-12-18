//! seogo command line.

use seogo::store::Workspace;
use seogo::{migrate, server, tools, util, write};
use std::path::PathBuf;

const USAGE: &str = "seogo - context server, multi-persona manager and LLM wiki over plain files

USAGE: seogo [--workspace DIR] [--config FILE] <command> [args]

  serve [--http | --stdio] [--port N]   run the MCP server (default: --stdio); hooks come only from the
                                         per-PC local config (`seogo check` shows its path)
  status                                 query a running HTTP server's /health
  check                                  load everything and run all checks (exit 1 on errors)
  bundle [name] [target] [--room R] [--people a,b] [--include DOC,...] [--format markdown|json] [--direct] [--time]
                                         asks a running server first, else reads the files (same output);
                                         defaults come from .seogo/client.toml (room, bundle, workspace)
  get <id> [--type T] [--docs D,...]
  search <text> [--type T] [--limit N]
  aliases [--type T]                     print every alias (for leak-check deny lists)
  import [--dry-run] [--owner ID --file PATH]   legacy Markdown memories -> configured store
  export --to <backend:path>             configured store -> another store
  migrate --from <backend:path> --to <backend:path> [--merge|--force] [--dry-run]
  memory add --owner ID --text T [--tags a,b] [--date D] --room R --actor A [--dry-run]
  memory list [--owner ID] [--all]       memory search --text T [--owner ID] [--all]
  memory review [--since YYYY-MM-DD | --days N]   weekly cleanup report (no writes)
  approve [<code> | --list]              a person approves a gated change (interactive terminal only)
  commit [--dry-run]                     commit files seogo changed since the last commit (never pushes)
  init                                   interactive seogo.toml generator
  service install|uninstall              print the OS command for autostart at login
  token [--room NAME]                    print the server URL with its token (creates it); --room issues a room token

The workspace defaults to $SEOGO_WORKSPACE or the current directory; the config to <workspace>/seogo.toml.
Backends: markdown:<dir> or sqlite:<file>.
";

struct Args {
    list: Vec<String>,
}

impl Args {
    fn flag(&mut self, name: &str) -> bool {
        match self.list.iter().position(|a| a == name) {
            Some(i) => {
                self.list.remove(i);
                true
            }
            None => false,
        }
    }
    fn opt(&mut self, name: &str) -> Option<String> {
        let i = self.list.iter().position(|a| a == name)?;
        self.list.remove(i);
        (i < self.list.len()).then(|| self.list.remove(i))
    }
    fn csv(&mut self, name: &str) -> Vec<String> {
        self.opt(name).map(|s| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()).unwrap_or_default()
    }
    fn pos(&mut self) -> Option<String> {
        (!self.list.is_empty()).then(|| self.list.remove(0))
    }
}

fn main() {
    let code = match run() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    };
    std::process::exit(code);
}

fn workspace(a: &mut Args) -> Result<Workspace, String> {
    let root = a.opt("--workspace").or_else(|| std::env::var("SEOGO_WORKSPACE").ok()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let cfg = a.opt("--config").map(PathBuf::from);
    Workspace::open(&root, cfg.as_deref())
}

/// `seogo approve <code>`: a person reads the change and answers y/N in an
/// interactive terminal. Refused when stdin or stdout is not a terminal, so an
/// agent's ordinary shell tool cannot approve.
fn approve_interactive(ws: &Workspace, code: &str) -> Result<i32, String> {
    use std::io::{BufRead as _, IsTerminal as _, Write as _};
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err("seogo approve must be run by a person in an interactive terminal".into());
    }
    let p = seogo::approval::load(&ws.root, code)?;
    println!("Change waiting for approval: {}", p.gate);
    println!("  targets: {}", p.targets.join(", "));
    println!("  asked by: {} in room {} at {}", if p.actor.is_empty() { "-" } else { &p.actor }, if p.room.is_empty() { "-" } else { &p.room }, p.created);
    for f in p.preview.as_array().into_iter().flatten() {
        println!("\n--- {} ({})", f["path"].as_str().unwrap_or(""), f["action"].as_str().unwrap_or(""));
        print!("{}", f["diff"].as_str().unwrap_or(""));
    }
    print!("\nApprove this change? [y/N] ");
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).map_err(|e| e.to_string())?;
    if !matches!(line.trim().to_lowercase().as_str(), "y" | "yes") {
        println!("Not approved.");
        return Ok(1);
    }
    seogo::approval::approve(&ws.root, code)?;
    println!("Approved. The agent can now call again with confirm=\"{code}\" (valid once, until the approval expires).");
    Ok(0)
}

fn print(v: &serde_json::Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap());
}

fn run() -> Result<i32, String> {
    let mut a = Args { list: std::env::args().skip(1).collect() };
    if a.flag("--help") || a.flag("-h") {
        print!("{USAGE}");
        return Ok(0);
    }
    if a.flag("--version") {
        println!("seogo {}", env!("CARGO_PKG_VERSION"));
        return Ok(0);
    }
    let ws_root = a.opt("--workspace");
    let ws_cfg = a.opt("--config");
    let put_back = |a: &mut Args| {
        if let Some(r) = &ws_root {
            a.list.extend(["--workspace".into(), r.clone()]);
        }
        if let Some(c) = &ws_cfg {
            a.list.extend(["--config".into(), c.clone()]);
        }
    };
    let cmd = a.pos().unwrap_or_else(|| "serve".into());
    put_back(&mut a);
    match cmd.as_str() {
        "serve" => {
            let http = a.flag("--http");
            a.flag("--stdio");
            let port = a.opt("--port").map(|p| p.parse::<u16>().map_err(|e| e.to_string())).transpose()?;
            let mut ws = workspace(&mut a)?;
            ws.hold_memory = true;
            server::run_with(ws, http, port)?;
            Ok(0)
        }
        "status" => {
            let ws = workspace(&mut a)?;
            server::status(&ws)
        }
        "token" => {
            let room = a.opt("--room");
            let ws = workspace(&mut a)?;
            let cfg = ws.config()?;
            if let Some(room) = room {
                if !cfg.permissions.rooms.iter().any(|g| g.room == room) {
                    return Err(format!("room {room} is not listed in [[permissions.rooms]]"));
                }
                let t = seogo::perms::issue_room_token(&cfg, &room)?;
                println!("{t}");
                eprintln!(
                    "room token for {room} stored in {}; give it to that room only",
                    seogo::perms::expand(cfg.permissions.room_tokens_file.as_deref().unwrap_or(""))
                );
                return Ok(0);
            }
            let token = server::load_or_create_token(&cfg.server.token_file)?;
            println!("http://127.0.0.1:{}/mcp/{token}", cfg.server.port);
            Ok(0)
        }
        "check" => {
            let ws = workspace(&mut a)?;
            let v = tools::check(&ws)?;
            print(&v);
            Ok(if v["ok"].as_bool() == Some(true) { 0 } else { 1 })
        }
        "bundle" => {
            let people = a.csv("--people");
            let include = a.csv("--include");
            let timing = a.flag("--time");
            let direct = a.flag("--direct");
            let with_token = a.flag("--with-room-token");
            let format = a.opt("--format").unwrap_or_else(|| "markdown".into());
            if !matches!(format.as_str(), "markdown" | "json") {
                return Err("--format must be markdown or json".into());
            }
            let room = a.opt("--room");
            // project client settings (.seogo/client.toml), found from the current folder upwards
            let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
            let client = seogo::client::find(&cwd)?;
            let (cc, cdir) = client.clone().unwrap_or_default();
            if ws_root.is_none() && std::env::var("SEOGO_WORKSPACE").is_err() {
                let w = cc.workspace.as_ref().map(|w| {
                    let p = PathBuf::from(seogo::perms::expand(w));
                    if p.is_absolute() { p } else { cdir.join(p) }
                });
                if let Some(w) = w.or_else(|| client.as_ref().map(|_| cdir.clone())) {
                    a.list.extend(["--workspace".into(), w.to_string_lossy().to_string()]);
                }
            }
            let mut ws = workspace(&mut a)?;
            ws.hold_memory = false;
            let first = a.pos();
            let second = a.pos();
            let (name, target) = match (first, second) {
                (Some(n), Some(t)) => (n, t),
                (Some(n), None) => (n, room.clone().or(cc.room.clone()).ok_or("bundle <name> <target>, or --room, or room in .seogo/client.toml")?),
                (None, _) => (
                    cc.bundle.clone().unwrap_or_else(|| "room".into()),
                    room.clone().or(cc.room.clone()).ok_or("bundle <name> <target>, or --room, or room in .seogo/client.toml")?,
                ),
            };
            let cfg = ws.config()?;
            let t = std::time::Instant::now();
            let mut source = "files";
            let mut text = None;
            if !direct {
                let port = cc.port.unwrap_or(cfg.server.port);
                let token_file = cc.token_file.clone().unwrap_or_else(|| cfg.server.token_file.clone());
                if let Some(token) = seogo::client::read_token(&token_file) {
                    let q = seogo::client::BundleQuery { name: &name, target: &target, people: &people, include: &include };
                    if let Ok(t) = seogo::client::bundle_from_server(port, &token, &ws.root, &q) {
                        text = Some(t);
                        source = "server";
                    }
                }
            }
            let mut text = match text {
                Some(t) => t,
                None => tools::bundle(&ws, &name, &target, &people, &include)?,
            };
            if timing {
                eprintln!("{source}: {} ms, {} bytes", t.elapsed().as_millis(), text.len());
            }
            if with_token
                && let Some(f) = &cc.room_token_file
                && let Some(tok) = seogo::client::read_token(f)
            {
                text.push_str(&format!("\n<!-- seogo room: {target}; room_token: {tok} -->\n"));
            }
            if format == "json" {
                println!("{}", serde_json::to_string(&serde_json::json!({"name": name, "target": target, "text": text})).unwrap());
            } else {
                print!("{text}");
            }
            Ok(0)
        }
        "get" => {
            let ty = a.opt("--type");
            let docs = a.csv("--docs");
            let ws = workspace(&mut a)?;
            let id = a.pos().ok_or("get <id>")?;
            print(&tools::get(&ws, &id, ty.as_deref(), &[], &docs)?);
            Ok(0)
        }
        "search" => {
            let ty = a.opt("--type");
            let limit = a.opt("--limit").and_then(|l| l.parse().ok()).unwrap_or(10);
            let ws = workspace(&mut a)?;
            let text = a.list.iter().filter(|x| !x.starts_with("--")).cloned().collect::<Vec<_>>();
            let text = text.into_iter().take_while(|_| true).collect::<Vec<_>>().join(" ");
            print(&tools::search(&ws, &text, ty.as_deref(), None, limit)?);
            Ok(0)
        }
        "aliases" => {
            let ty = a.opt("--type");
            let ws = workspace(&mut a)?;
            let s = ws.snapshot()?;
            let mut out: Vec<String> = Vec::new();
            let ty_def = |t: &str| s.cfg.types.iter().find(|x| x.name == t).cloned();
            for n in &s.graph.nodes {
                if ty.as_ref().is_some_and(|t| t != &n.ty) {
                    continue;
                }
                let Some(def) = ty_def(&n.ty) else { continue };
                for f in &def.aliases {
                    if let Some(v) = n.get(f) {
                        out.push(util::value_str(&v));
                    }
                }
            }
            out.sort();
            out.dedup();
            for o in out.iter().filter(|o| o.chars().count() >= 2) {
                println!("{o}");
            }
            Ok(0)
        }
        "import" => {
            let dry = a.flag("--dry-run");
            let owner = a.opt("--owner");
            let file = a.opt("--file");
            let ws = workspace(&mut a)?;
            let report = migrate::import(&ws, owner.as_deref(), file.as_deref(), dry)?;
            print(&report);
            Ok(if report["failed_lines"].as_array().is_some_and(|f| !f.is_empty()) { 2 } else { 0 })
        }
        "export" => {
            let to = a.opt("--to").ok_or("export --to <backend:path>")?;
            let merge = a.flag("--merge");
            let force = a.flag("--force");
            let dry = a.flag("--dry-run");
            let ws = workspace(&mut a)?;
            let cfg = ws.config()?;
            let m = cfg.memory.as_ref().ok_or("no [memory] configured")?;
            let from = format!("{}:{}", m.backend, ws.root.join(&m.path).display());
            let r = migrate::migrate(&from, &to, merge, force, dry, &cfg.settings.protected_paths)?;
            print(&r);
            Ok(if r["ok"].as_bool() == Some(false) { 1 } else { 0 })
        }
        "migrate" => {
            let from = a.opt("--from").ok_or("migrate --from <backend:path> --to <backend:path>")?;
            let to = a.opt("--to").ok_or("migrate --to <backend:path>")?;
            let merge = a.flag("--merge");
            let force = a.flag("--force");
            let dry = a.flag("--dry-run");
            // protected paths come from the workspace config when there is one
            let protected = workspace(&mut a).ok().and_then(|w| w.config().ok()).map(|c| c.settings.protected_paths.clone()).unwrap_or_default();
            let r = migrate::migrate(&from, &to, merge, force, dry, &protected)?;
            print(&r);
            Ok(if r["ok"].as_bool() == Some(false) { 1 } else { 0 })
        }
        "memory" => {
            let sub = a.pos().ok_or("memory add|list|search|review")?;
            if sub == "add" || sub == "list" || sub == "search" {
                let owner = a.opt("--owner");
                let text = a.opt("--text");
                let tags = a.csv("--tags");
                let date = a.opt("--date");
                let room = a.opt("--room").unwrap_or_default();
                let actor = a.opt("--actor").unwrap_or_default();
                let dry = a.flag("--dry-run");
                let all = a.flag("--all");
                let ws = workspace(&mut a)?;
                let v = match sub.as_str() {
                    "add" => {
                        let owner = owner.ok_or("memory add --owner ID --text TEXT [--tags a,b] [--date D] --room R --actor A")?;
                        let text = text.ok_or("memory add needs --text")?;
                        if room.trim().is_empty() || actor.trim().is_empty() {
                            return Err("memory add needs --room and --actor (recorded in the audit log)".into());
                        }
                        let cfg = ws.config()?;
                        let caller = seogo::perms::authorize(
                            &cfg,
                            &seogo::perms::Request { group: "memory", node_type: None, room: Some(&room), room_token: None, actor: Some(&actor), write: true },
                        )?;
                        let v = tools::memory_add(
                            &ws,
                            tools::NewMemory {
                                owner: &owner,
                                text: &text,
                                tags: &tags,
                                date: date.as_deref(),
                                source: &format!("cli:{room}:{actor}"),
                                dry_run: dry,
                                ..Default::default()
                            },
                        )?;
                        if let Some(o) = v["item"]["owner"].as_str().filter(|_| !dry && v.get("duplicate").is_none()) {
                            tools::audit_memory(&ws, &caller, "memory_add", o)?;
                        }
                        v
                    }
                    "list" => {
                        let f = seogo::memory::ListFilter { status: all.then(|| "all".to_string()), ..Default::default() };
                        tools::memory_list(&ws, owner.as_deref(), &f)?
                    }
                    _ => tools::memory_search(&ws, &text.ok_or("memory search --text TEXT")?, owner.as_deref(), all)?,
                };
                print(&v);
                return Ok(0);
            }
            if sub != "review" {
                return Err(format!("unknown memory command {sub}"));
            }
            let since = a.opt("--since");
            let days = a.opt("--days").and_then(|d| d.parse::<i64>().ok());
            let ws = workspace(&mut a)?;
            print(&migrate::review(&ws, since.as_deref(), days.unwrap_or(7))?);
            Ok(0)
        }
        "approve" => {
            let list = a.flag("--list");
            let code = a.pos();
            let ws = workspace(&mut a)?;
            if list || code.is_none() {
                let v: Vec<_> = seogo::approval::list(&ws.root)
                    .into_iter()
                    .map(|p| serde_json::json!({"confirm": p.confirm, "gate": p.gate, "targets": p.targets, "room": p.room, "actor": p.actor, "created": p.created, "approved": p.approved_at.is_some()}))
                    .collect();
                print(&serde_json::json!({"pending": v}));
                return Ok(0);
            }
            approve_interactive(&ws, &code.unwrap())
        }
        "commit" => {
            let dry = a.flag("--dry-run");
            let ws = workspace(&mut a)?;
            let r = write::commit(&ws, dry)?;
            print(&r);
            Ok(if r["ok"].as_bool() == Some(false) { 1 } else { 0 })
        }
        "init" => {
            let ws_dir = a.opt("--workspace").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
            server::init_interactive(&ws_dir)?;
            Ok(0)
        }
        "service" => {
            let sub = a.pos().ok_or("service install|uninstall")?;
            let ws = workspace(&mut a)?;
            server::service(&ws, &sub)?;
            Ok(0)
        }
        "help" => {
            print!("{USAGE}");
            Ok(0)
        }
        other => Err(format!("unknown command {other}\n\n{USAGE}")),
    }
}
