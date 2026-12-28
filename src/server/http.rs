//! The HTTP server: who may call it, its paths, and how it starts and ends. And one call of a
//! tool without a server.

use super::answers::error_json;
use super::instance::{Running, already_running, instance_paths, load_or_create_token, running, state_dir};
use super::{Seogo, changed_since, loaded_at, only_shows, stale_hint, stale_text};
use crate::store::{Workspace, going_on};
use crate::{keep, perms, tools};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::path::Path;
use std::sync::Arc;

pub fn run(ws: Workspace, http: bool, port: Option<u16>) -> Result<(), String> {
    run_with(ws, http, port, false)
}

/// Largest MCP or HTTP request body accepted (bytes).
pub const MAX_BODY: usize = 4 * 1024 * 1024;

/// Refuse requests whose Host is not this loopback server (DNS rebinding).
fn host_ok(headers: &axum::http::HeaderMap, port: u16) -> bool {
    let Some(h) = headers.get(axum::http::header::HOST).and_then(|v| v.to_str().ok()) else { return false };
    let h = h.to_ascii_lowercase();
    ["127.0.0.1", "localhost", "[::1]"].iter().any(|n| h == *n || h == format!("{n}:{port}"))
}

/// Refuse cross-origin requests (MCP Streamable HTTP: servers must check
/// Origin). A request without Origin (not from a browser) is fine; a browser
/// request must come from this loopback server's own origin.
pub fn origin_ok(headers: &axum::http::HeaderMap, port: u16) -> bool {
    let Some(o) = headers.get(axum::http::header::ORIGIN) else { return true };
    let Ok(o) = o.to_str() else { return false };
    let o = o.trim().trim_end_matches('/').to_ascii_lowercase();
    ["127.0.0.1", "localhost", "[::1]"].iter().any(|h| o == format!("http://{h}:{port}") || (port == 80 && o == format!("http://{h}")))
}

/// `Authorization: Bearer <token>`; the scheme is case-insensitive (RFC 9110).
pub fn bearer_ok(headers: &axum::http::HeaderMap, token: &str) -> bool {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .is_some_and(|(_, t)| perms::same_secret(t.trim(), token))
}

/// `direct`: a stdio server that never hands calls to the HTTP server.
pub fn run_with(ws: Workspace, http: bool, port: Option<u16>, direct: bool) -> Result<(), String> {
    crate::writer::set_role(if http { "the HTTP server" } else { "a stdio server" });
    if !http {
        return serve(ws, port, direct, None);
    }
    let root = ws.root.clone();
    let mut attempt = crate::service::Attempt::begin(&root)?;
    let secrets = ws.config().map(|c| crate::setup::secrets(&c)).unwrap_or_default();
    let r = serve(ws, port, direct, Some(&mut attempt));
    attempt.end(&r, &secrets);
    r
}

/// `attempt`: serve over HTTP, and say there when the port is open.
fn serve(ws: Workspace, port: Option<u16>, direct: bool, attempt: Option<&mut crate::service::Attempt>) -> Result<(), String> {
    #[cfg(feature = "fault-injection")]
    if attempt.is_some() {
        // a test that is ended in the middle leaves no server behind
        if let Some(test) = crate::txn::fault::number("SEOGO_TEST_ENDS_WITH").and_then(|p| u32::try_from(p).ok()) {
            std::thread::spawn(move || {
                while crate::update::servers::alive(test) {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                std::process::exit(1);
            });
        }
        let told = crate::txn::fault::program();
        std::thread::sleep(std::time::Duration::from_millis(told["slow_start_ms"].as_u64().unwrap_or(0)));
        let not_here = told["fails_in"].as_str().is_some_and(|f| ws.root.file_name().is_some_and(|n| n == f));
        // `fails_once`: the next start works
        let before = || std::fs::File::create_new(state_dir().join("failed-once")).is_err();
        if not_here && !(told["fails_once"] == true && before()) {
            return Err("this version does not start here".into());
        }
    }
    let http = attempt.is_some();
    keep::sweep(&ws.root);
    let cfg = ws.config()?;
    // commands come only from this PC's local config, never from the repository
    let hooks = crate::local::load(&ws.root)?.hooks;
    if !cfg.hooks.on_change.is_empty() || !cfg.hooks.on_commit.is_empty() || !cfg.hooks.on_conflict.is_empty() {
        eprintln!("seogo: [hooks] in the workspace config is ignored; put hooks in {}", crate::util::display_path(&crate::local::path(&ws.root)));
    }
    let port = port.unwrap_or(cfg.server.port);
    // next to a running HTTP server, what waits for a writer is that server's
    let second = !http && !matches!(running(&ws), Running::No);
    // finish transactions a crash left behind (only when writes are on)
    if cfg.write.enabled && !second {
        // a journal seogo will not act on blocks writes (each write reports
        // it), not reading
        match crate::txn::recover(&ws.root, &cfg.write.audit_log, &crate::write::protected_paths(&ws, &cfg)) {
            Ok(done) => {
                for r in done {
                    eprintln!("seogo: recovered transaction {r}");
                }
            }
            Err(e) => eprintln!("seogo: {e}"),
        }
    }
    if cfg.write.enabled
        && !second
        && let Some(n) = crate::moves::tidy(&ws, std::time::Duration::ZERO)
    {
        eprintln!("seogo: {n}");
    }
    let ws = Arc::new(ws);
    let log = crate::calllog::CallLog::open_default().map(Arc::new);
    // warm up (fails fast on a broken config)
    ws.snapshot()?;
    ws.memory()?;
    // answered writes: accepted by this server from now on, or left by the last one
    let accept = crate::saver::Settings::for_workspace(&ws.root)?;
    let saves = http && (accept.is_some() || crate::accept_place::mark(&ws.root).map_or(true, |m| m.is_some()));
    // memory entries `seogo memory add` queued while it could not write
    let no_queue = second || cfg.memory.as_ref().is_none_or(|m| m.read_only);
    let queued = move |ws: &Workspace| {
        if no_queue || crate::pending::files(&ws.root).is_empty() {
            return;
        }
        let r = crate::pending::apply(ws);
        eprintln!(
            "seogo: pending memory entries: {} written, {} already there, {} failed, {} left",
            r["applied"].as_array().map_or(0, Vec::len),
            r["duplicates"].as_array().map_or(0, Vec::len),
            r["failed"].as_array().map_or(0, Vec::len),
            r["left"]
        );
    };
    if !saves {
        queued(&ws);
    }
    // outside changes are applied in the background (falls back to a check
    // on every call where folders cannot be watched)
    crate::watch::start(&ws, log.clone());
    crate::undo::sweep_from_now_on();
    if http {
        match crate::panel::install::refresh(&ws) {
            Ok(w) if w.is_empty() => {}
            Ok(w) => eprintln!("seogo: the panel of personas has the files of this version now: {}", w.join(", ")),
            Err(e) => eprintln!("seogo: the panel of personas: {e}"),
        }
    }
    crate::page::let_go_when_idle(&ws);
    let last_lines = log.clone();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    if !http {
        let ws_end = ws.clone();
        let res = rt.block_on(async move {
            use rmcp::ServiceExt;
            let svc = Seogo::with_hooks(ws, hooks).with_log(log).forwarding(!direct).serve(rmcp::transport::stdio()).await.map_err(|e| e.to_string())?;
            // the client closing stdin, Ctrl+C or a stop signal all end here
            tokio::select! {
                r = svc.waiting() => { r.map_err(|e| e.to_string())?; }
                _ = shutdown_signal() => {}
            }
            Ok(())
        });
        // memory changes still held in memory go to the file before exit
        ws_end.close_memory();
        settle(&last_lines);
        return res;
    }
    let (lock_path, info_path) = instance_paths(&ws);
    std::fs::create_dir_all(state_dir()).map_err(|e| e.to_string())?;
    // a command that looks whether a server runs holds the lock for a moment, and
    // one that has ended may still have it on a busy PC
    let before = std::fs::read_to_string(&info_path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let before = before.and_then(|v| u32::try_from(v["pid"].as_u64()?).ok());
    let wait = match before {
        Some(p) if !crate::update::servers::alive(p) => crate::service::LET_GO,
        _ => std::time::Duration::from_millis(500),
    };
    let Ok(lock) = crate::txn::lock_file(&lock_path, wait) else {
        return Err(already_running(&ws.root));
    };
    let token = load_or_create_token(&cfg.server.token_file)?;
    let started = crate::util::now_rfc3339();
    let info = json!({"pid": std::process::id(), "port": port, "workspace": crate::util::display_path(&ws.root), "started": started});
    crate::util::replace_file(&info_path, info.to_string().as_bytes())?;
    if saves {
        let accepting = accept.is_some();
        let settings = accept.unwrap_or_default();
        match crate::saver::Saver::start(&ws, settings.clone(), accepting) {
            Ok(s) if accepting => eprintln!("seogo: writes are answered from {}", crate::util::display_path(&s.mark.log)),
            Ok(_) => {}
            // nothing is written past answered writes: `accept::writer`
            Err(e) => {
                eprintln!("seogo: writes are not answered early yet; this is tried again: {e}");
                crate::saver::Saver::start_later(&ws, settings, accepting, e, queued);
            }
        }
        queued(&ws);
    }
    let ws_flush = ws.clone();
    let res = rt.block_on(async move {
        use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager};
        let ws2 = ws.clone();
        let hooks2 = hooks.clone();
        let log2 = log.clone();
        let (ws5, hooks3, log3) = (ws.clone(), hooks.clone(), log.clone());
        let service = StreamableHttpService::new(
            move || Ok(Seogo::with_hooks(ws2.clone(), hooks2.clone()).with_log(log2.clone())),
            Arc::new(LocalSessionManager::default()), StreamableHttpServerConfig::default());
        let ws3 = ws.clone();
        let health = move || {
            let ws = ws3.clone();
            let started = started.clone();
            async move {
                // file reads run off the async threads
                let root = crate::util::display_path(&ws.root);
                let ws_watch = ws.watcher().cloned();
                let saver = crate::saver::health(&ws);
                let snap = tokio::task::spawn_blocking(move || ws.snapshot().map(|s| (s.graph.nodes.len(), s.load_ms as u64, s.loaded_at.clone(), ws.memory_sync_status())))
                    .await
                    .unwrap_or_else(|e| Err(format!("health check failed: {e}")));
                let (ok, detail, sync) = match snap {
                    Ok((nodes, ms, at, sync)) => (true, json!({"nodes": nodes, "load_ms": ms, "loaded_at": at}), sync),
                    Err(e) => (false, json!({"error": e}), None),
                };
                let watch = ws_watch.as_ref().map(|w| w.status());
                let mut v = json!({"ok": ok, "name": "seogo", "version": crate::util::version(), "workspace": root, "pid": std::process::id(), "started": started, "graph": detail, "watch": watch});
                if let Some(p) = crate::priority::status() {
                    v["priority"] = p;
                }
                if let Some(s) = sync {
                    v["memory_sync"] = s;
                }
                if let Some(w) = saver {
                    v["writes"] = w;
                }
                axum::Json(v)
            }
        };
        let ws4 = ws.clone();
        let bundle = move |axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| {
            let ws = ws4.clone();
            async move {
                use axum::response::IntoResponse;
                match tokio::task::spawn_blocking(move || bundle_endpoint(&ws, &q).into_response()).await {
                    Ok(r) => r,
                    Err(e) => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, format!("bundle failed: {e}")).into_response(),
                }
            }
        };
        let call = move |axum::Json(c): axum::Json<CliCall>| {
            let seogo = Seogo::with_hooks(ws5.clone(), hooks3.clone()).with_log(log3.clone());
            call_endpoint(seogo, c)
        };
        let ws6 = ws.clone();
        let panel = move |axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| {
            use axum::response::IntoResponse;
            let ws = ws6.clone();
            async move {
                match tokio::task::spawn_blocking(move || panel_endpoint(&ws, &q).into_response()).await {
                    Ok(r) => r,
                    Err(e) => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, format!("panel failed: {e}")).into_response(),
                }
            }
        };
        // proves to a command that this is the server, before it sends its token
        let hello_token = token.clone();
        let hello = move |axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| {
            use axum::response::IntoResponse;
            let r = match q.get("nonce").filter(|n| perms::valid_token(n)) {
                Some(n) => axum::Json(json!({"proof": crate::client::proof(&hello_token, n, port)})).into_response(),
                None => (axum::http::StatusCode::BAD_REQUEST, "nonce is required").into_response(),
            };
            std::future::ready(r)
        };
        // the same endpoints with the token in an Authorization: Bearer header
        let bearer_token = token.clone();
        let bearer = axum::Router::new()
            .route("/health", axum::routing::get(health.clone()))
            .route("/bundle", axum::routing::get(bundle.clone()))
            .route("/call", axum::routing::post(call))
            // (only with the header: no address with the token in it)
            .route("/panel", axum::routing::get(panel))
            .nest_service("/mcp", service.clone())
            .route_layer(axum::middleware::from_fn(move |req: axum::extract::Request, next: axum::middleware::Next| {
                let ok = bearer_ok(req.headers(), &bearer_token);
                async move {
                    use axum::response::IntoResponse;
                    if ok { next.run(req).await } else { (axum::http::StatusCode::UNAUTHORIZED, "missing or wrong bearer token").into_response() }
                }
            }));
        if !perms::valid_token(&token) {
            return Err("the server token is not a valid token".into());
        }
        let app = axum::Router::new()
            .route("/hello", axum::routing::get(hello))
            .route(&format!("/health/{token}"), axum::routing::get(health))
            .route(&format!("/bundle/{token}"), axum::routing::get(bundle))
            .nest_service(&format!("/mcp/{token}"), service)
            .merge(bearer)
            .layer(axum::extract::DefaultBodyLimit::max(MAX_BODY))
            .layer(axum::middleware::from_fn(move |req: axum::extract::Request, next: axum::middleware::Next| {
                let host = host_ok(req.headers(), port);
                let origin = origin_ok(req.headers(), port);
                let too_big = req
                    .headers()
                    .get(axum::http::header::CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<usize>().ok())
                    .is_some_and(|n| n > MAX_BODY);
                async move {
                    use axum::response::IntoResponse;
                    if !host {
                        (axum::http::StatusCode::FORBIDDEN, "unexpected Host header").into_response()
                    } else if !origin {
                        (axum::http::StatusCode::FORBIDDEN, "cross-origin requests are refused").into_response()
                    } else if too_big {
                        (axum::http::StatusCode::PAYLOAD_TOO_LARGE, "request body too large").into_response()
                    } else {
                        next.run(req).await
                    }
                }
            }));
        // always: each tick reads the config, so a schedule turned on later runs too
        crate::schedule::start(ws.clone(), hooks.clone());
        if let Some(s) = cfg.commit.schedule.as_ref().filter(|s| s.enabled) {
            eprintln!("seogo: daily commit scheduled at {}", s.at);
        }
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
        if let Some(a) = attempt {
            a.serving(port);
        }
        eprintln!("seogo serving {} on http://127.0.0.1:{port}/mcp/<token> (token in {})", crate::util::display_path(&ws.root), perms::expand(&cfg.server.token_file));
        let ws_end = ws.clone();
        let (saved, all_saved) = tokio::sync::oneshot::channel::<()>();
        let served = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                shutdown_signal().await;
                // write memory changes at once: what is open may still be
                // cut off when it takes too long
                let _ = tokio::task::spawn_blocking(move || {
                    if let Some(s) = ws_end.saver() {
                        s.stop(&ws_end, SAVE_AT_END);
                    }
                    ws_end.close_memory()
                })
                .await;
                let _ = saved.send(());
            })
            .into_future();
        // an MCP client keeps a stream open for as long as it runs, so the
        // server cannot wait for its clients to go
        let cut = async {
            match all_saved.await {
                Ok(()) => tokio::time::sleep(ANSWER_AT_END).await,
                Err(_) => std::future::pending().await,
            }
        };
        tokio::select! {
            r = served => r.map_err(|e| e.to_string()),
            () = cut => Ok(()),
        }
    });
    // ends the connections that are left, and waits for a call that still writes.
    // One that takes longer is undone or finished by the next start, as after a kill
    rt.shutdown_timeout(CALL_AT_END);
    ws_flush.close_memory();
    settle(&last_lines);
    let _ = std::fs::remove_file(&info_path);
    drop(lock);
    res
}

fn csv(s: Option<&String>) -> Vec<String> {
    s.map(|x| x.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()).unwrap_or_default()
}

/// How long a server that is asked to end goes on saving answered writes. The
/// next one saves what is left.
const SAVE_AT_END: std::time::Duration = std::time::Duration::from_secs(30);

/// After that, how long calls that run may still answer, and connections stay open.
const ANSWER_AT_END: std::time::Duration = std::time::Duration::from_secs(3);

/// How long a call that is in the middle of its work may then go on.
const CALL_AT_END: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether a workspace folder, as a client or a server wrote it, is this one.
pub(crate) fn serves(ws: &Workspace, folder: &str) -> bool {
    match Path::new(folder).canonicalize() {
        Ok(p) => p == ws.root,
        // what `/health` says of a folder on a network share (`UNC\server\share`) is no path
        // that opens. (It stays as it is: names of tasks are made of it, and logs have it)
        Err(_) => folder == crate::util::display_path(&ws.root),
    }
}

/// The body of `POST /call`: one tool call of the command line or a stdio server.
#[derive(Deserialize)]
pub(crate) struct CliCall {
    workspace: String,
    /// The config file of the command: it may set other permissions.
    config: String,
    tool: String,
    args: Map<String, Value>,
    /// What the `source` of a memory entry starts with ("cli" for `seogo memory add`).
    #[serde(default)]
    source: String,
    /// "stdio" for a stdio server, else the command line.
    #[serde(default)]
    client: String,
    /// The rooms that the session of a stdio server has ([`crate::room_news`]).
    #[serde(default)]
    rooms: Vec<crate::room_news::Asked>,
}

/// `POST /call` (bearer token): run one tool as `seogo call` does in its own
/// process, with the same permissions, and answer
/// `{"seogo": version, "is_error": bool, "text": answer}`, for a stdio server also what its rooms
/// are now (`rooms`).
async fn call_endpoint(mut seogo: Seogo, c: CliCall) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    if !serves(&seogo.ws, &c.workspace) {
        return (StatusCode::CONFLICT, "this server serves another workspace").into_response();
    }
    if Path::new(&c.config).canonicalize().ok() != seogo.ws.config_path.canonicalize().ok() {
        return (StatusCode::PRECONDITION_FAILED, "this server uses another config file").into_response();
    }
    // asked by the commands that need the files to be complete, not by an agent:
    // whoever has the server's token may
    if c.tool == crate::saver::FLUSH && c.client != "stdio" {
        let stop = c.args.get("stop") == Some(&json!(true));
        // a part of it: the command says how far it is, and asks for the next
        let part = (c.args.get("part") == Some(&json!(true))).then(|| crate::saver::Further::of(&c.args));
        return match tokio::task::spawn_blocking(move || crate::saver::flush_here(&seogo.ws, crate::saver::PATIENCE, stop, part)).await {
            Ok(v) => axum::Json(json!({"seogo": crate::util::version(), "is_error": false, "text": v.to_string()})).into_response(),
            Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        };
    }
    // the commands `seogo pack import` and `seogo restore`; no agent has them as a tool
    let back = c.tool == crate::backup::people::TOOL;
    if (back || c.tool == crate::pack::import::TOOL) && c.client != "stdio" {
        let version = crate::util::version();
        let work = move || {
            let (ts, start) = (crate::util::now_rfc3339(), std::time::Instant::now());
            let said = crate::calllog::summarize_args(Some(&c.args));
            let args = Value::Object(c.args);
            let v = match back {
                true => serde_json::from_value(args).map_err(|e| e.to_string()).and_then(|r| crate::backup::people::restore(&seogo.ws, &r)),
                false => serde_json::from_value(args).map_err(|e| e.to_string()).and_then(|r| crate::pack::import::import(&seogo.ws, &r)),
            };
            if let Some(v) = v.as_ref().ok().filter(|v| v["ok"] == true) {
                let actor = if back { crate::backup::people::ACTOR } else { "seogo pack import" };
                seogo.changed(&crate::perms::Caller { role: String::new(), room: String::new(), actor: actor.into() }, &c.tool, &v["changed"], v);
            }
            if let Some(log) = &seogo.log {
                let ms = (start.elapsed().as_secs_f64() * 10_000.0).round() / 10.0;
                let mut entry = json!({
                    "ts": ts, "call": crate::util::random_hex(), "tool": c.tool, "ms": ms, "ok": v.is_ok(), "bytes": v.as_ref().map_or_else(String::len, |v| v.to_string().len()),
                    "transport": "http", "seogo": version, "pid": std::process::id(), "workspace": crate::util::display_path(&seogo.ws.root), "client": "cli",
                    "wrote": v.as_ref().is_ok_and(|v| v["ok"] == true), "args": said,
                });
                if let Err(e) = &v {
                    entry["error"] = crate::calllog::error_entry("failed", e, &[]);
                }
                log.write_later(entry);
            }
            v
        };
        return match tokio::task::spawn_blocking(work).await {
            Ok(r) => axum::Json(json!({"seogo": version, "is_error": r.is_err(), "text": r.map_or_else(|e| e, |v| v.to_string())})).into_response(),
            Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        };
    }
    (seogo.via, seogo.client) = ("http", Some(if c.client == "stdio" { "stdio" } else { "cli" }));
    if c.source == "cli" {
        seogo.source = "cli";
    }
    // a task of its own: it goes on, and is logged, when the client is gone
    let ws = seogo.ws.clone();
    match tokio::spawn(async move { call_in_process(seogo, &c.tool, Value::Object(c.args)).await }).await {
        Ok(Ok((is_error, text))) => {
            let mut v = json!({"seogo": crate::util::version(), "is_error": is_error, "text": text});
            if !is_error && !c.rooms.is_empty() {
                let look = tokio::task::spawn_blocking(move || ws.shown().map(|s| crate::room_news::find(&s, &c.rooms)));
                if let Ok(Ok(Some(found))) = tokio::time::timeout(crate::room_news::LIMIT, look).await {
                    v["rooms"] = json!(found);
                }
            }
            axum::Json(v).into_response()
        }
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// GET /bundle/<token>?name=&target=&people=&include=&workspace= (plain text).
fn bundle_endpoint(ws: &Workspace, q: &std::collections::HashMap<String, String>) -> (axum::http::StatusCode, String) {
    use axum::http::StatusCode;
    if q.get("workspace").is_some_and(|w| !serves(ws, w)) {
        return (StatusCode::CONFLICT, "this server serves another workspace".into());
    }
    let (Some(name), Some(target)) = (q.get("name"), q.get("target")) else {
        return (StatusCode::BAD_REQUEST, "name and target are required".into());
    };
    let render = || going_on(|| tools::bundle(ws, name, target, &csv(q.get("people")), &csv(q.get("include"))));
    let waiting = || ws.watcher().filter(|w| w.active()).map_or(0, |w| w.pending());
    let before = loaded_at(ws);
    let mut r = render();
    // as in `run_tool`: a new room's file may be among the waiting changes
    if r.is_err() && changed_since(ws, &before) {
        r = render();
    }
    match r {
        Ok(t) => match ws.trouble() {
            Some(why) => (StatusCode::OK, stale_text(&t, waiting(), &loaded_at(ws), Some(&why))),
            None => (StatusCode::OK, t),
        },
        Err(e) => match waiting() {
            0 => (StatusCode::UNPROCESSABLE_ENTITY, e),
            n => (StatusCode::UNPROCESSABLE_ENTITY, format!("{e} ({})", stale_hint(n))),
        },
    }
}

/// The people and rooms for [`crate::panel`].
fn panel_endpoint(ws: &Workspace, q: &std::collections::HashMap<String, String>) -> (axum::http::StatusCode, String) {
    use axum::http::StatusCode;
    if q.get("workspace").is_some_and(|w| !serves(ws, w)) {
        return (StatusCode::CONFLICT, "this server serves another workspace".into());
    }
    let want = crate::panel::Want { group: q.get("group").cloned(), picture: q.get("picture").cloned() };
    match going_on(|| crate::panel::people(ws, &want)) {
        Ok(v) => (StatusCode::OK, v.to_string()),
        Err(e) => (StatusCode::UNPROCESSABLE_ENTITY, e),
    }
}

/// Print (never run) the command that starts the server at login.
pub fn service(ws: &Workspace, sub: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.to_string_lossy();
    let root = ws.root.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let name = crate::util::task_name(&ws.root);
    let install = sub == "install";
    if !install && sub != "uninstall" {
        return Err("service install|uninstall".into());
    }
    println!("# seogo does not change your system; run the command below yourself.");
    if cfg!(windows) {
        // PowerShell, for this user only: no administrator rights needed
        let task =
            crate::setup::WindowsTask { name: &name, exe: &exe, workspace: &root, args: &["serve", "--http"], trigger: crate::setup::WindowsTrigger::Logon };
        println!("# in PowerShell (a standard user is enough):");
        if install {
            for l in task.script_lines() {
                println!("{l}");
            }
            println!("Start-ScheduledTask -TaskName '{name}'");
        } else {
            println!("Stop-ScheduledTask -TaskName '{name}' -ErrorAction SilentlyContinue\nUnregister-ScheduledTask -TaskName '{name}' -Confirm:$false");
        }
    } else {
        let unit = crate::service::Unit { name, exe: exe.to_string(), workspace: root, env: crate::service::folders() };
        println!("{}", crate::service::by_hand(&unit, install)?);
    }
    Ok(())
}

/// The process ends: wait for the last lines of the call log.
fn settle(log: &Option<Arc<crate::calllog::CallLog>>) {
    if let Some(l) = log {
        l.settle();
    }
}

/// Call one tool through the real MCP protocol in this process (`seogo call`
/// without a server). Returns (is_error, text).
pub fn call_tool(ws: Workspace, name: &str, args: Value) -> Result<(bool, String), String> {
    // what a killed server left comes first. The call itself has only a part of its limit for that
    if Seogo::writes(name) == Some(true)
        && args["dry_run"] != true
        && !args.as_object().is_some_and(|a| only_shows(name, a))
        && let Err(e) = crate::accept::settled(&ws, crate::txn::command_wait())
    {
        return Ok((true, error_json(&crate::accept::not_started(&e))));
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    let log = crate::calllog::CallLog::open_default().map(Arc::new);
    let mut seogo = Seogo::new(Arc::new(ws)).with_log(log.clone());
    (seogo.via, seogo.client) = ("call", Some("cli"));
    let r = rt.block_on(call_in_process(seogo, name, args));
    settle(&log);
    r
}

async fn call_in_process(seogo: Seogo, name: &str, args: Value) -> Result<(bool, String), String> {
    use rmcp::ServiceExt;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let (client, server) = tokio::io::duplex(1 << 20);
    let (sr, sw) = tokio::io::split(server);
    // serve() waits for the handshake, so it runs alongside the client side
    let server_task = tokio::spawn(async move {
        if let Ok(svc) = seogo.serve((sr, sw)).await {
            let _ = svc.waiting().await;
        }
    });
    let (cr, mut cw) = tokio::io::split(client);
    let mut lines = tokio::io::BufReader::new(cr).lines();
    let send = |v: Value| format!("{v}\n");
    cw.write_all(
            send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "seogo-call", "version": crate::util::version()}}}))
                .as_bytes(),
        )
        .await
        .map_err(|e| e.to_string())?;
    // wait for the initialize answer
    loop {
        let l = lines.next_line().await.map_err(|e| e.to_string())?.ok_or("server closed")?;
        if serde_json::from_str::<Value>(&l).ok().is_some_and(|v| v["id"] == 1) {
            break;
        }
    }
    cw.write_all(send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).as_bytes()).await.map_err(|e| e.to_string())?;
    cw.write_all(send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": name, "arguments": args}})).as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let res = loop {
        let l = lines.next_line().await.map_err(|e| e.to_string())?.ok_or("server closed")?;
        if let Ok(v) = serde_json::from_str::<Value>(&l)
            && v["id"] == 2
        {
            break v;
        }
    };
    drop(cw);
    server_task.abort();
    if let Some(e) = res.get("error") {
        let msg = e["message"].as_str().unwrap_or("").to_string();
        return Ok((true, if msg.trim_start().starts_with('{') { msg } else { error_json(&msg) }));
    }
    let r = &res["result"];
    let text: String = r["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect();
    Ok((r["isError"] == true, text))
}

/// Resolves on Ctrl+C, and on SIGTERM (Unix) or a console close, logoff or
/// shutdown (Windows), so the server can write what it holds before exit.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async { match term.as_mut() { Some(t) => { t.recv().await; } None => std::future::pending().await } } => {}
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_close, ctrl_logoff, ctrl_shutdown};
        let (mut close, mut logoff, mut shutdown) = (ctrl_close().ok(), ctrl_logoff().ok(), ctrl_shutdown().ok());
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async { match close.as_mut() { Some(s) => { s.recv().await; } None => std::future::pending().await } } => {}
            _ = async { match logoff.as_mut() { Some(s) => { s.recv().await; } None => std::future::pending().await } } => {}
            _ = async { match shutdown.as_mut() { Some(s) => { s.recv().await; } None => std::future::pending().await } } => {}
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
