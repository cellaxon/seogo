//! `seogo update`: copies of one build stand for several versions, and a folder
//! for the tasks of a PC (`SEOGO_TEST_MANAGER`).
mod common;
#[path = "common/running.rs"]
mod running;
use running::EXE;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const NAME: &str = if cfg!(windows) { "seogo.exe" } else { "seogo" };
const OLD: &str = "0.4.0";
const NEW: &str = "0.5.0";
/// No command takes so long.
const LIMIT: Duration = Duration::from_secs(420);

/// This build as another version, with the ways it misbehaves.
fn program(to: &Path, says: &Value) {
    static SMALL: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    // without what is only for a debugger: that is most of it on Linux
    let from = SMALL.get_or_init(|| {
        let small = common::isolate_state().join("small");
        let done = cfg!(target_os = "linux") && Command::new("strip").arg("-o").arg(&small).arg(EXE).status().is_ok_and(|s| s.success());
        if done { small } else { EXE.into() }
    });
    std::fs::copy(from, to).unwrap();
    let mut f = std::fs::OpenOptions::new().append(true).open(to).unwrap();
    std::io::Write::write_all(&mut f, format!("{}{says}", seogo::txn::fault::PROGRAM).as_bytes()).unwrap();
}

/// A folder with the archive of a release, `SHA256SUMS` and the program unpacked.
fn release(says: Value) -> PathBuf {
    static MADE: Mutex<Vec<(String, PathBuf)>> = Mutex::new(Vec::new());
    let key = says.to_string();
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, d)) = made.iter().find(|(s, _)| *s == key) {
        return d.clone();
    }
    let d = common::isolate_state().join(format!("release-{}", made.len()));
    let archive = seogo::update::get::archive().unwrap();
    let folder = archive.trim_end_matches(".zip").trim_end_matches(".tar.gz");
    std::fs::create_dir_all(d.join(folder)).unwrap();
    program(&d.join(folder).join(NAME), &says);
    // not compressed: these are big
    let mut c = Command::new(match std::env::var_os("SystemRoot") {
        Some(r) if cfg!(windows) => PathBuf::from(r).join("System32/tar.exe"),
        _ => "tar".into(),
    });
    c.args(if cfg!(windows) { &["--format=zip", "--options", "zip:compression=store"][..] } else { &[] });
    assert!(c.arg("-cf").arg(d.join(&archive)).arg("-C").arg(&d).arg(folder).status().unwrap().success());
    let (sum, _) = seogo::txn::sha256_file(&d.join(&archive), u64::MAX).unwrap();
    std::fs::write(d.join("SHA256SUMS"), format!("{sum}  {archive}\n")).unwrap();
    made.push((key, d.clone()));
    d
}

/// Linux: a program that was just written cannot run while another thread, which
/// starts one too, has a copy of the handle it was written with.
fn spawn(c: &mut Command) -> std::process::Child {
    loop {
        match c.spawn() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => std::thread::sleep(Duration::from_millis(20)),
            r => return r.unwrap(),
        }
    }
}

fn unpacked(release: &Path) -> PathBuf {
    let archive = seogo::update::get::archive().unwrap();
    release.join(archive.trim_end_matches(".zip").trim_end_matches(".tar.gz")).join(NAME)
}

/// End a process, and wait until it has ended: on a busy PC it is there for a moment.
#[cfg(windows)]
fn kill(pid: u32) {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject};
    // SAFETY: plain Win32 calls; the handle is checked and closed
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid);
        if !h.is_null() {
            TerminateProcess(h, 1);
            let ended = WaitForSingleObject(h, 60_000);
            CloseHandle(h);
            assert_eq!(ended, WAIT_OBJECT_0, "{pid} does not end");
        }
    }
}

#[cfg(unix)]
fn kill(pid: u32) {
    let pid = pid.to_string();
    let _ = Command::new("kill").args(["-9", &pid]).stderr(Stdio::null()).status();
    let until = Instant::now() + Duration::from_secs(60);
    // (one that nobody has asked for yet has ended too: Z)
    let there = || {
        let o = Command::new("ps").args(["-o", "stat=", "-p", &pid]).output().unwrap();
        let state = String::from_utf8_lossy(&o.stdout).trim().to_string();
        !state.is_empty() && !state.starts_with('Z')
    };
    while there() {
        assert!(Instant::now() < until, "{pid} does not end");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// End a process with all it started, as a program does whose time is up: by the
/// parents, and on Linux by the group (`p` has one of its own) too.
fn kill_all(p: &std::process::Child) {
    let pid = p.id().to_string();
    if cfg!(windows) {
        let o = Command::new("taskkill").args(["/F", "/T", "/PID", &pid]).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        return;
    }
    let ps = Command::new("ps").args(["-eo", "pid=,ppid="]).output().unwrap();
    let all = String::from_utf8_lossy(&ps.stdout).into_owned();
    let all: Vec<(&str, &str)> = all.lines().filter_map(|l| l.trim().split_once(' ')).map(|(a, b)| (a, b.trim())).collect();
    let mut tree = vec![pid.as_str()];
    let mut at = 0;
    while at < tree.len() {
        let up = tree[at];
        tree.extend(all.iter().filter(|(_, parent)| *parent == up).map(|(p, _)| *p));
        at += 1;
    }
    let group = format!("-{pid}");
    let s = Command::new("kill").args(["-9", "--"]).args(&tree).arg(&group).stderr(Stdio::null()).status().unwrap();
    assert!(s.success());
}

/// A port no other test gets: those the system gives away are above these.
fn port() -> u16 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    loop {
        let n = std::process::id().wrapping_mul(97).wrapping_add(NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
        let port = 20_000 + u16::try_from(n % 12_000).unwrap();
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

/// A PC: an install folder, and workspaces with a server that starts at login.
struct Pc {
    /// (before the folder they are in)
    all: Vec<(common::Fx, PathBuf)>,
    dir: tempfile::TempDir,
}

impl Drop for Pc {
    fn drop(&mut self) {
        for (_, root) in &self.all {
            self.pid(root).into_iter().for_each(kill);
        }
    }
}

impl Pc {
    fn new(names: &[&str]) -> Pc {
        let mut pc = Pc { all: Vec::new(), dir: tempfile::tempdir().unwrap() };
        for d in ["bin", "manager", "state"] {
            std::fs::create_dir(pc.dir.path().join(d)).unwrap();
        }
        program(&pc.exe(), &json!({"version": OLD}));
        for n in names {
            let root = pc.folder(n);
            let env: String = pc.env().iter().map(|(k, v)| format!("{k} = {:?}\n", v.to_string_lossy())).collect();
            let task = format!("exe = {:?}\nworkspace = {:?}\n[env]\n{env}", pc.exe().to_string_lossy(), root.to_string_lossy());
            std::fs::write(pc.dir.path().join(format!("manager/{n}.toml")), task).unwrap();
            pc.start(&root);
        }
        for n in names {
            // another program may have taken the port first: then this server ended
            let ended = |v: &Value| v["last_start"]["state"] == "failed" && v["last_start"]["error"].to_string().contains("127.0.0.1:");
            let until = Instant::now() + Duration::from_secs(60);
            while Instant::now() < until {
                let (_, v, _) = pc.seogo(n, &["status"]);
                if v["pid"].is_u64() {
                    break;
                }
                if ended(&v) {
                    pc.new_port(&pc.root(n));
                    pc.start(&pc.root(n));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            assert_eq!(pc.answers(n).0, OLD);
        }
        pc
    }

    fn folder(&mut self, name: &str) -> PathBuf {
        let fx = common::fixture();
        let root = self.dir.path().join(name);
        common::copy_dir(fx.root(), &root);
        self.new_port(&root);
        self.all.push((fx, root.clone()));
        root
    }

    fn port(&self, root: &Path) -> u16 {
        let cfg = std::fs::read_to_string(root.join("seogo.toml")).unwrap();
        cfg.lines().find_map(|l| l.strip_prefix("port = ")).unwrap().parse().unwrap()
    }

    fn new_port(&self, root: &Path) {
        let cfg = std::fs::read_to_string(root.join("seogo.toml")).unwrap();
        let old = format!("\nport = {}\n", self.port(root));
        std::fs::write(root.join("seogo.toml"), cfg.replace(&old, &format!("\nport = {}\n", port()))).unwrap();
    }

    fn exe(&self) -> PathBuf {
        self.dir.path().join("bin").join(NAME)
    }

    fn root(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn env(&self) -> Vec<(&'static str, PathBuf)> {
        [("SEOGO_CONFIG_DIR", "config"), ("SEOGO_STATE_DIR", "state"), ("SEOGO_LOG_DIR", "logs")].map(|(k, d)| (k, self.dir.path().join(d))).to_vec()
    }

    fn command(&self, exe: &Path) -> Command {
        let mut c = Command::new(exe);
        c.envs(self.env()).env("SEOGO_TEST_MANAGER", self.dir.path().join("manager")).env("SEOGO_LANG", "en");
        c.env("SEOGO_TEST_ENDS_WITH", std::process::id().to_string());
        // instead of half an hour: a server that hangs is said before `LIMIT`
        c.env("SEOGO_TEST_UPDATE_READ", "120");
        c.env_remove("SEOGO_BASE_URL").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    }

    fn pid_file(&self, root: &Path) -> PathBuf {
        self.dir.path().join(format!("manager/{}.pid", root.file_name().unwrap().to_string_lossy()))
    }

    fn pid(&self, root: &Path) -> Option<u32> {
        seogo::update::servers::test::noted(&self.pid_file(root))
    }

    fn start(&self, root: &Path) {
        let mut c = self.command(&self.exe());
        c.arg("--workspace").arg(root).args(["serve", "--http"]).stdout(Stdio::null()).stderr(Stdio::null());
        std::fs::write(self.pid_file(root), spawn(&mut c).id().to_string()).unwrap();
    }

    /// What takes too long fails, and shows what the update wrote.
    fn run(&self, mut c: Command) -> (i32, Value, String) {
        let begun = Instant::now();
        let mut p = spawn(&mut c);
        fn read(mut from: impl std::io::Read + Send + 'static) -> std::sync::mpsc::Receiver<String> {
            let (to, all) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut b = Vec::new();
                let _ = from.read_to_end(&mut b);
                let _ = to.send(String::from_utf8_lossy(&b).into_owned());
            });
            all
        }
        let (out, err) = (read(p.stdout.take().unwrap()), read(p.stderr.take().unwrap()));
        let status = loop {
            if let Some(s) = p.try_wait().unwrap() {
                break s;
            }
            if begun.elapsed() > LIMIT {
                let _ = p.kill();
                panic!("{c:?} does not end: {}\n{}", err.recv_timeout(Duration::from_secs(5)).unwrap_or_default(), self.written());
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        // (a process that it left running would keep the output open)
        let end = |r: std::sync::mpsc::Receiver<String>| {
            r.recv_timeout(Duration::from_secs(60)).unwrap_or_else(|_| panic!("{c:?} ended, and its output stays open\n{}", self.written()))
        };
        let (out, err) = (end(out), end(err));
        (status.code().unwrap_or(-1), serde_json::from_str(&out).unwrap_or(Value::String(out)), err)
    }

    /// The notes and logs of the update, and what the servers said about their start.
    fn written(&self) -> String {
        let mut t = String::new();
        for d in ["bin/.seogo-update", "manager", "state"] {
            for e in std::fs::read_dir(self.dir.path().join(d)).into_iter().flatten().flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if [".json", ".jsonl", ".pid"].iter().any(|x| name.ends_with(x)) {
                    t += &format!("--- {d}/{name}\n{}\n", std::fs::read_to_string(e.path()).unwrap_or_default());
                }
            }
        }
        t
    }

    fn seogo(&self, name: &str, args: &[&str]) -> (i32, Value, String) {
        let mut c = self.command(&self.exe());
        c.arg("--workspace").arg(self.root(name)).args(args);
        self.run(c)
    }

    /// The version and the process of a server, once it answers.
    fn answers(&self, name: &str) -> (String, u64) {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            let (_, v, e) = self.seogo(name, &["status"]);
            if let Some(pid) = v["pid"].as_u64() {
                return (v["version"].as_str().unwrap().into(), pid);
            }
            assert!(Instant::now() < until, "{name}: {v} {e}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// `seogo update` of the release in `from`, as an installer calls it.
    fn install(&self, from: &Path, more: &[&str]) -> Command {
        let mut c = self.command(&unpacked(from));
        c.arg("update").arg("--from").arg(from).arg("--into").arg(self.dir.path().join("bin")).args(more);
        c
    }

    fn update(&self, args: &[&str]) -> (i32, Value, String) {
        let mut c = self.command(&self.exe());
        c.arg("update").args(args);
        self.run(c)
    }

    fn version(&self) -> String {
        let (_, v, _) = self.run({
            let mut c = self.command(&self.exe());
            c.arg("--version");
            c
        });
        v.as_str().unwrap().trim().trim_start_matches("seogo ").to_string()
    }

    /// The program and every server have this version.
    fn all_on(&self, version: &str, names: &[&str]) {
        assert_eq!(self.version(), version);
        for n in names {
            assert_eq!(self.answers(n).0, version, "{n}");
        }
    }

    /// Wait until no update works here.
    fn quiet(&self) {
        drop(seogo::txn::lock_file(&self.dir.path().join("bin/.seogo-update/lock"), Duration::from_secs(120)).unwrap());
    }
}

fn new() -> PathBuf {
    release(json!({"version": NEW}))
}

/// The plan changes nothing, its code runs exactly it, and only servers that a task
/// runs are restarted.
#[test]
fn a_plan_is_shown_and_then_carried_out() {
    let mut pc = Pc::new(&["first", "second", "off"]);
    kill(pc.pid(&pc.root("off")).unwrap());
    // one that a person started in a window
    let hand = pc.folder("hand");
    let mut c = pc.command(&pc.exe());
    let c = c.arg("--workspace").arg(&hand).args(["serve", "--http"]).stdout(Stdio::null()).stderr(Stdio::null());
    let hand_server = running::Server(spawn(c));
    let by_hand = pc.answers("hand");
    assert_eq!(by_hand.1, u64::from(hand_server.0.id()));
    let before = (pc.answers("first"), pc.answers("second"));

    let (code, v, e) = pc.run(pc.install(&new(), &[]));
    assert_eq!((code, &v["ok"], &v["applied"], &v["from"], &v["to"]), (3, &json!(true), &json!(false), &json!(OLD), &json!(NEW)), "{v} {e}");
    let restarts = |v: &Value| {
        v["servers"].as_array().unwrap().iter().filter(|s| s["restart"] == true).map(|s| s["name"].as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    let mut names = restarts(&v);
    names.sort();
    assert_eq!(names, ["first", "second"], "{v}");
    // (other tests and the developer have servers too, of other programs)
    let alone: Vec<_> = v["left_alone"].as_array().unwrap().iter().filter(|o| o["elsewhere"].is_null()).map(|o| o["pid"].as_u64().unwrap()).collect();
    assert_eq!(alone, [by_hand.1], "{v}");
    assert!(v["origin"].as_str().unwrap().starts_with("not checked: the files are from "), "{v}");
    let plan = v["plan"].as_str().unwrap().to_string();
    assert!(v["next"].as_str().unwrap().contains(&plan), "{v}");
    assert_eq!((pc.version().as_str(), pc.answers("first"), pc.answers("second")), (OLD, before.0.clone(), before.1.clone()));

    // what takes long is said while it goes on, beside the plan
    let mut slow = pc.install(&new(), &[]);
    slow.env("SEOGO_TEST_UPDATE_SAID", "0");
    let (_, w, e) = pc.run(slow);
    assert!(w["plan"] == json!(plan) && e.contains("still looking which servers") && e.contains("folder 3 of 3"), "{w} {e}");

    let (code, v, e) = pc.run(pc.install(&new(), &["--plan", "0123456789"]));
    assert!(code == 1 && v["ok"] == false && v["plan"] == json!(plan), "{v} {e}");
    // another server is another plan
    pc.start(&pc.root("off"));
    pc.answers("off");
    let (code, v, _) = pc.run(pc.install(&new(), &["--plan", &plan]));
    assert!(code == 1 && v["plan"] != json!(plan) && pc.version() == OLD, "{v}");
    let why = v["error"].as_str().unwrap();
    let (was, now) = why.split_once("the servers to restart were: ").and_then(|(_, w)| w.split_once("; now: ")).unwrap();
    assert!(!was.contains("off") && now.contains("off") && !why.contains("installed files"), "{why}");
    kill(pc.pid(&pc.root("off")).unwrap());
    // and one of a person is not
    drop(hand_server);
    let (code, v, e) = pc.run(pc.install(&new(), &["--plan", &plan]));
    assert_eq!((code, &v["ok"], &v["applied"]), (0, &json!(true), &json!(true)), "{v} {e}");
    pc.all_on(NEW, &["first", "second"]);
    assert_ne!((pc.answers("first").1, pc.answers("second").1), (before.0.1, before.1.1));
    assert!(pc.seogo("off", &["status"]).1["pid"].is_null(), "it did not run before");
    assert!(v["for_the_rooms"].as_str().unwrap().contains(NEW), "{v}");

    // the command that goes on with it has nothing to do
    let (code, v, e) = pc.run({
        let mut c = pc.command(&unpacked(&new()));
        c.arg("update").arg("--into").arg(pc.dir.path().join("bin"));
        c
    });
    assert!(code == 0 && v["ok"] == true && v["note"].as_str().unwrap().contains("ended already"), "{v} {e}");
    // a second time there is nothing to do
    let (code, v, _) = pc.run(pc.install(&new(), &[]));
    assert!(code == 0 && v["applied"] == false, "{v}");
    // and back, by the program that is installed now
    let (code, v, e) = pc.update(&["--back"]);
    assert_eq!((code, &v["from"], &v["to"]), (3, &json!(NEW), &json!(OLD)), "{v} {e}");
    assert!(v["origin"].as_str().unwrap().starts_with("not known"), "{v}");
    let (code, v, e) = pc.update(&["--back", "--plan", v["plan"].as_str().unwrap()]);
    assert_eq!(code, 0, "{v} {e}");
    pc.all_on(OLD, &["first", "second"]);
}

/// `--back` does not begin when the version before cannot read a folder.
#[test]
fn going_back_needs_a_folder_that_can_be_read() {
    let pc = Pc::new(&["first"]);
    assert_eq!(pc.run(pc.install(&new(), &["--yes"])).0, 0);
    let file = pc.root("first").join("seogo.toml");
    let cfg = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{cfg}\n[from_the_future]\nx = 1\n")).unwrap();
    let before = pc.pid(&pc.root("first"));
    let (code, v, _) = pc.update(&["--back", "--yes"]);
    assert!(code == 1 && v["problems"].to_string().contains("from_the_future") && v["problems"].to_string().contains("neither"), "{v}");
    std::fs::write(&file, cfg).unwrap();
    assert_eq!((pc.version().as_str(), pc.pid(&pc.root("first"))), (NEW, before));
    assert_eq!(pc.answers("first"), (NEW.into(), before.unwrap().into()));
}

/// Where the work ends with the window, everybody who may say yes is told: also an
/// agent, that gets the plan as JSON.
#[test]
fn a_plan_says_when_it_ends_with_the_window() {
    let pc = Pc::new(&["first"]);
    let run = |more: &[&str], bound: bool| {
        let mut c = pc.install(&new(), more);
        if bound {
            c.env("SEOGO_TEST_UPDATE_BOUND", "1");
        }
        pc.run(c)
    };
    let (code, v, e) = run(&[], true);
    assert!(code == 3 && v["notes"].to_string().contains("a server may then stay off"), "{v} {e}");
    let (code, v, e) = run(&["--yes"], true);
    assert!(code == 0 && e.contains("a server may then stay off"), "{v} {e}");
}

/// What is not the archive of the list, or not there, is not installed.
#[test]
fn a_broken_download_changes_nothing() {
    let pc = Pc::new(&[]);
    let d = tempfile::tempdir().unwrap();
    let archive = seogo::update::get::archive().unwrap();
    let from = |to: &str| {
        let to = d.path().join(to);
        std::fs::create_dir(&to).unwrap();
        for f in [archive.as_str(), "SHA256SUMS"] {
            std::fs::copy(new().join(f), to.join(f)).unwrap();
        }
        to
    };
    // it was cut off
    let cut = from("cut");
    let n = cut.join(&archive).metadata().unwrap().len();
    std::fs::OpenOptions::new().write(true).open(cut.join(&archive)).unwrap().set_len(n / 2).unwrap();
    let none = from("none");
    std::fs::remove_file(none.join("SHA256SUMS")).unwrap();
    for (at, says) in [(&cut, "checksum mismatch"), (&none, "SHA256SUMS")] {
        let mut c = pc.command(&unpacked(&new()));
        c.arg("update").arg("--from").arg(at).arg("--into").arg(pc.dir.path().join("bin")).arg("--yes");
        let (code, v, e) = pc.run(c);
        assert!(code != 0 && e.contains(says), "{v} {e}");
        assert_eq!(pc.version(), OLD);
    }
}

/// Writes go on while the servers are restarted: each one that was answered is there
/// once, and so is each one that was sent again with its number.
#[test]
fn no_write_is_lost_or_made_twice() {
    for asynchronous in [false, true] {
        let pc = Pc::new(&["first"]);
        let root = pc.root("first");
        if asynchronous {
            let file = local_config(&pc, &root);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "[accept]\nmode = \"async\"\n").unwrap();
            kill(pc.pid(&root).unwrap());
            pc.start(&root);
            pc.answers("first");
        }
        let token = seogo::perms::issue_room_token(&pc.all[0].0.ws.config().unwrap(), "HR").unwrap();
        let done = std::sync::atomic::AtomicBool::new(false);
        let (r, sent) = std::thread::scope(|s| {
            let writer = s.spawn(|| {
                let mut n = 0;
                let mut after = 0;
                while after < 3 {
                    after += i32::from(done.load(std::sync::atomic::Ordering::SeqCst));
                    let args = json!({"title": format!("page{n}"), "text": "Some words.\n", "room": "HR", "room_token": token, "actor": "t"}).to_string();
                    let number = format!("0123456789abcdef-{n}");
                    let until = Instant::now() + Duration::from_secs(60);
                    // as a client does: again with the same number until there is an answer
                    loop {
                        let mut c = pc.command(EXE.as_ref());
                        c.arg("--workspace").arg(&root).args(["call", "wiki_page_create", "--json", &args, "--request-id", &number, "--wait", "10"]);
                        let (code, v, e) = pc.run(c);
                        if code == 0 {
                            break;
                        }
                        assert!(Instant::now() < until, "{v} {e}");
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    n += 1;
                }
                n
            });
            let r = pc.run(pc.install(&new(), &["--yes"]));
            done.store(true, std::sync::atomic::Ordering::SeqCst);
            (r, writer.join().unwrap())
        });
        assert_eq!(r.0, 0, "{} {}", r.1, r.2);
        pc.all_on(NEW, &["first"]);
        if asynchronous {
            let (code, v, e) = pc.seogo("first", &["flush"]);
            assert_eq!(code, 0, "{v} {e}");
        }
        let index = std::fs::read_to_string(root.join("wiki/index.md")).unwrap();
        for n in 0..sent {
            let t = format!("page{n}");
            assert!(root.join(format!("wiki/pages/{t}.md")).is_file(), "{t} of {sent}, async {asynchronous}");
            assert_eq!(index.lines().filter(|l| l.split(|c: char| !c.is_alphanumeric()).any(|w| w == t)).count(), 1, "{t} in\n{index}");
        }
    }
}

/// Answers wait in the log when the update begins. They are saved before the server is ended; when
/// that cannot be, it runs on with all of them; and those of a server that was killed are saved by the
/// new version.
#[test]
fn what_waits_in_the_log_is_there_after_an_update() {
    let pc = Pc::new(&["saved", "held", "killed"]);
    let git = |root: &Path| {
        let o = Command::new("git").args(["init", "-q"]).current_dir(root).stdin(Stdio::null()).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        root.join(".git/MERGE_HEAD")
    };
    let page = |name: &str, n: usize| pc.root(name).join(format!("wiki/pages/page{n}.md"));
    for (name, (fx, root)) in ["saved", "held", "killed"].iter().zip(&pc.all) {
        let file = local_config(&pc, root);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "[accept]\nmode = \"async\"\n").unwrap();
        kill(pc.pid(root).unwrap());
        pc.start(root);
        pc.answers(name);
        let token = seogo::perms::issue_room_token(&fx.ws.config().unwrap(), "HR").unwrap();
        for n in 0..3 {
            let args = json!({"title": format!("page{n}"), "text": "Some words.\n", "room": "HR", "room_token": token, "actor": "t"}).to_string();
            let (code, v, e) = pc.seogo(name, &["call", "wiki_page_create", "--json", &args, "--request-id", &format!("0123456789abcdef-{n}")]);
            assert!(code == 0 && v["status"] == "accepted", "{v} {e}");
        }
        assert!((0..3).all(|n| !page(name, n).exists()), "{name}");
    }
    let merge = git(&pc.root("held"));
    std::fs::write(&merge, "0000000000000000000000000000000000000000\n").unwrap();
    kill(pc.pid(&pc.root("killed")).unwrap());

    let before = pc.answers("held");
    let (code, v, e) = pc.run(pc.install(&new(), &["--yes"]));
    assert!(code == 1 && v["error"].as_str().unwrap().contains("a merge is in progress"), "{v} {e}");
    assert_eq!(pc.answers("held"), before);
    assert!((0..3).all(|n| !page("held", n).exists()));
    std::fs::remove_file(merge).unwrap();
    let (code, v, e) = pc.update(&["--yes"]);
    assert_eq!(code, 0, "{v} {e}");
    if pc.seogo("killed", &["status"]).1["pid"].is_null() {
        pc.start(&pc.root("killed"));
    }
    pc.all_on(NEW, &["saved", "held", "killed"]);
    for name in ["saved", "held", "killed"] {
        let (code, v, e) = pc.seogo(name, &["flush"]);
        assert_eq!(code, 0, "{v} {e}");
        let index = std::fs::read_to_string(pc.root(name).join("wiki/index.md")).unwrap();
        for n in 0..3 {
            assert!(
                page(name, n).is_file() && index.matches(&format!("page{n}.md")).count() <= 1 && index.contains(&format!("page{n}")),
                "{name} {n}: {index}"
            );
        }
        let audit = std::fs::read_to_string(pc.root(name).join(".seogo/local/audit.jsonl")).unwrap();
        let saved = running::stayed(&audit).iter().filter(|e| e["tool"] == "wiki_page_create" && e["op"].is_string()).count();
        assert_eq!(saved, 3, "{name}: {audit}");
    }
}

fn local_config(pc: &Pc, root: &Path) -> PathBuf {
    let (_, v, e) = pc.seogo(&root.file_name().unwrap().to_string_lossy(), &["check"]);
    PathBuf::from(v["local_config"].as_str().unwrap_or_else(|| panic!("{v} {e}")))
}

/// A server is not ended while something writes, and is left as it is when that takes
/// too long. The next run goes on.
#[test]
fn a_server_is_not_ended_while_something_writes() {
    let pc = Pc::new(&["first"]);
    let before = pc.answers("first");
    let held = seogo::writer::hold(&pc.root("first").canonicalize().unwrap(), Duration::from_secs(5)).unwrap();
    let mut c = pc.install(&new(), &["--yes"]);
    c.env("SEOGO_TEST_UPDATE_WAIT", "1");
    let (code, v, e) = pc.run(c);
    assert!(code == 1 && v["error"].as_str().unwrap().contains("still runs with the version it had"), "{v} {e}");
    assert_eq!((pc.answers("first"), pc.version().as_str()), (before, NEW));
    drop(held);
    let (code, v, e) = pc.update(&["--yes"]);
    assert_eq!(code, 0, "{v} {e}");
    pc.all_on(NEW, &["first"]);
}

impl Pc {
    /// Say more about a server to the folder that stands for the tasks.
    fn task(&self, name: &str, more: &str) {
        let file = self.dir.path().join(format!("manager/{name}.toml"));
        let text = std::fs::read_to_string(&file).unwrap();
        let text = text
            .lines()
            .filter(|l| !l.starts_with("ends_after_ms") && !l.starts_with("asks_fail") && !l.starts_with("disabled"))
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(file, format!("{more}\n{text}\n")).unwrap();
    }
}

/// A server that was told to end is never left off, and never said to run on: it is
/// waited for, also when the question whether it runs fails.
#[test]
fn a_server_that_ends_late_is_started_again() {
    let pc = Pc::new(&["first", "second"]);
    pc.task("first", "ends_after_ms = 3000\nasks_fail = 2");
    let (code, v, e) = pc.run(pc.install(&new(), &["--yes"]));
    assert_eq!((code, &v["ok"]), (0, &json!(true)), "{v} {e}");
    pc.all_on(NEW, &["first", "second"]);
}

/// It ends after the update has given up on it: the last look starts it.
#[test]
fn a_server_that_ends_after_the_limit_is_started_again() {
    let pc = Pc::new(&["first"]);
    let before = pc.answers("first");
    pc.task("first", "ends_after_ms = 5000");
    let mut c = pc.install(&new(), &["--yes"]);
    c.env("SEOGO_TEST_UPDATE_END", "1");
    let (code, v, e) = pc.run(c);
    let error = v["error"].as_str().unwrap();
    assert!(code == 1 && error.contains("told to end") && !error.contains("still runs") && v["may_be_off"].is_null(), "{v} {e}");
    assert!(e.contains("does not answer, starting it"), "{e}");
    assert!(pc.seogo("first", &["status"]).1["pid"].as_u64().is_some_and(|p| p != before.1), "it answers, and is another process");
    pc.task("first", "");
    let (code, v, e) = pc.update(&["--yes"]);
    assert_eq!(code, 0, "{v} {e}");
    pc.all_on(NEW, &["first"]);
}

/// The port of the one before is still taken when the last look starts it: it tries
/// again as long as it has time.
#[test]
fn the_last_look_tries_more_than_once() {
    let pc = Pc::new(&["first"]);
    pc.task("first", "ends_after_ms = 4000");
    let port = pc.port(&pc.root("first"));
    let done = std::sync::atomic::AtomicBool::new(false);
    let ended = || done.load(std::sync::atomic::Ordering::SeqCst);
    let process = || std::fs::read_to_string(pc.dir.path().join("manager/first.pid")).unwrap_or_default();
    std::thread::scope(|s| {
        s.spawn(|| {
            while !ended() {
                if let Ok(_held) = std::net::TcpListener::bind(("127.0.0.1", port)) {
                    // until it was started twice in vain, however long that takes here
                    let mut seen = vec![process()];
                    while !ended() && seen.len() < 3 {
                        std::thread::sleep(Duration::from_millis(20));
                        let now = process();
                        if !now.is_empty() && !seen.contains(&now) {
                            seen.push(now);
                        }
                    }
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let mut c = pc.install(&new(), &["--yes"]);
        c.env("SEOGO_TEST_UPDATE_END", "1");
        let (code, v, e) = pc.run(c);
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(code == 1 && v["may_be_off"].is_null(), "{v} {e}");
        assert!(e.matches("does not answer, starting it").count() > 1, "{e}");
    });
    pc.answers("first");
}

/// A task that somebody turned off is not touched, whether its server runs or not,
/// and the others get the new version.
#[test]
fn a_task_that_is_turned_off_stops_nobody() {
    let pc = Pc::new(&["first", "second"]);
    let mut c = pc.install(&new(), &["--yes"]);
    c.env("SEOGO_TEST_DIE", "update:stopped@0");
    let (code, _, e) = pc.run(c);
    assert_eq!(code, 1, "{e}");
    // one of them is off now, and somebody turns it off for good
    let off = ["first", "second"].into_iter().find(|n| pc.seogo(n, &["status"]).1["pid"].is_null()).unwrap();
    let other = if off == "first" { "second" } else { "first" };
    pc.task(off, "disabled = true");
    let (code, v, e) = pc.run(pc.install(&new(), &["--yes"]));
    assert_eq!(code, 0, "{v} {e}");
    pc.all_on(NEW, &[other]);
    assert!(pc.seogo(off, &["status"]).1["pid"].is_null());
    let (code, v, _) = pc.run(pc.install(&new(), &[]));
    assert!(code == 0 && v["notes"].to_string().contains("turned off: it is not started"), "{v}");
    // one that still runs could not be started again
    pc.task(other, "disabled = true");
    let before = pc.answers(other);
    let (code, v, e) = pc.run(pc.install(&release(json!({"version": "0.5.1"})), &["--yes"]));
    assert_eq!(code, 0, "{v} {e}");
    assert_eq!((pc.version().as_str(), pc.answers(other)), ("0.5.1", before));
}

/// It never ends: that it may be off is said, with the command that starts it.
#[test]
fn a_server_that_may_be_off_is_named() {
    let pc = Pc::new(&["first", "second"]);
    for n in ["first", "second"] {
        pc.task(n, "ends_after_ms = 600000");
    }
    let mut c = pc.install(&new(), &["--yes"]);
    c.env("SEOGO_TEST_UPDATE_END", "1").env("SEOGO_TEST_UPDATE_READ", "2");
    let (code, v, e) = pc.run(c);
    let off = v["may_be_off"].as_array().unwrap();
    assert!(code == 1 && v["ok"] == false && off.len() == 1, "{v} {e}");
    let off = off[0].as_str().unwrap();
    assert!(off.contains("may be off") && off.contains("restart"), "{off}");
    assert!(!v["error"].as_str().unwrap().contains("still runs"), "{v}");
}

/// When one server does not start with the new version, all go back.
#[test]
fn a_server_that_does_not_start_takes_all_back() {
    let pc = Pc::new(&["first", "second"]);
    for bad in ["first", "second"] {
        let (code, v, e) = pc.run(pc.install(&release(json!({"version": NEW, "fails_in": bad})), &["--yes"]));
        assert_eq!((code, &v["ok"], &v["went_back"]), (1, &json!(false), &json!(true)), "{v} {e}");
        assert!(v["error"].as_str().unwrap().contains("does not start here"), "{v}");
        pc.all_on(OLD, &["first", "second"]);
        // nothing is left to go on with, and the other version is not taken for the one before
        let (code, _, e) = pc.run({
            let mut c = pc.command(&unpacked(&new()));
            c.arg("update").arg("--into").arg(pc.dir.path().join("bin")).arg("--back");
            c
        });
        assert!(code == 1 && e.contains("has gone back"), "{e}");
        let (code, v, e) = pc.run({
            let mut c = pc.command(&unpacked(&new()));
            c.arg("update").arg("--into").arg(pc.dir.path().join("bin"));
            c
        });
        assert!(code == 0 && v["note"].as_str().unwrap().contains("it went back to seogo 0.4.0"), "{v} {e}");
    }
    // the next version is not held up by it
    let (code, v, e) = pc.run(pc.install(&new(), &["--yes"]));
    assert_eq!(code, 0, "{v} {e}");
    pc.all_on(NEW, &["first", "second"]);
}

/// The program before cannot be put back: the servers are started with the one that
/// is there, and the next call goes on with going back.
#[test]
fn a_program_that_cannot_be_put_back_leaves_no_server_off() {
    let pc = Pc::new(&["first", "second"]);
    let mut c = pc.install(&release(json!({"version": NEW, "fails_in": "second", "fails_once": true})), &["--yes"]);
    c.env("SEOGO_TEST_UPDATE_PLACES", "1");
    let (code, v, e) = pc.run(c);
    assert_eq!((code, &v["went_back"], &v["may_be_off"]), (1, &json!(false), &Value::Null), "{v} {e}");
    assert!(v["not_right"].to_string().contains("seogo 0.5.0 was kept"), "{v}");
    // (the quicker folder comes first: `first` may not have had its turn)
    pc.answers("first");
    pc.all_on(NEW, &["second"]);
    let (code, v, e) = pc.update(&["--yes"]);
    assert_eq!(code, 0, "{v} {e}");
    pc.all_on(OLD, &["first", "second"]);
}

/// How far it is cannot be written down: what is said about the program is what is
/// in the folder, and no server was touched.
#[test]
fn it_says_which_program_is_there() {
    let pc = Pc::new(&["first"]);
    let before = pc.answers("first");
    for (places, says, version) in [("9", "seogo 0.4.0 was kept", OLD), ("1", "seogo 0.5.0 is installed, but no server was restarted", NEW)] {
        let mut c = pc.install(&new(), &["--yes"]);
        c.env("SEOGO_TEST_UPDATE_RUNS", "1").env("SEOGO_TEST_UPDATE_PLACES", places);
        let (code, v, e) = pc.run(c);
        assert!(code == 1 && v["error"].as_str().unwrap().contains(says), "{v} {e}");
        assert_eq!((pc.version().as_str(), pc.answers("first")), (version, before.clone()));
    }
    let (code, v, e) = pc.update(&["--yes"]);
    assert_eq!(code, 0, "{v} {e}");
    pc.all_on(NEW, &["first"]);
}

/// Neither version starts: it says which server is off, and what to do.
#[test]
fn when_going_back_fails_it_says_what_is_left() {
    let pc = Pc::new(&["first", "second"]);
    // the version that is there cannot start `second` a second time either
    let before = pc.pid(&pc.root("second")).unwrap();
    program_over(&pc, &json!({"version": OLD, "fails_in": "second"}));
    let (code, v, e) = pc.run(pc.install(&release(json!({"version": NEW, "fails_in": "second"})), &["--yes"]));
    assert_eq!((code, &v["went_back"]), (1, &json!(false)), "{v} {e}");
    assert!(v["not_right"].to_string().contains("second") && v["next"].as_str().unwrap().contains("update"), "{v}");
    assert_eq!((pc.version().as_str(), pc.answers("first").0.as_str()), (OLD, OLD));
    assert!(pc.pid(&pc.root("second")) != Some(before) && pc.seogo("second", &["status"]).1["pid"].is_null());
    // a version that works goes on from there
    let (code, v, e) = pc.run(pc.install(&new(), &["--yes"]));
    assert_eq!(code, 0, "{v} {e}");
    pc.all_on(NEW, &["first", "second"]);
}

/// Put another program into the install folder while its servers run.
fn program_over(pc: &Pc, says: &Value) {
    std::fs::rename(pc.exe(), pc.exe().with_extension("old-test")).unwrap();
    program(&pc.exe(), says);
}

/// Another program has the installed file open for a moment: that is waited for. For
/// longer: nothing is put over what cannot be kept.
#[cfg(windows)]
#[test]
fn an_installed_file_that_cannot_be_read_is_no_missing_one() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let pc = Pc::new(&["first"]);
    // (the program ran just now, so the PC may still have its file open, e.g. to look for a virus)
    let hold = || {
        let until = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            match std::fs::File::options().read(true).share_mode(0).open(pc.exe()) {
                Err(e) if e.raw_os_error() == Some(32) && std::time::Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
                r => return r.unwrap(),
            }
        }
    };
    let held = hold();
    let before = pc.pid(&pc.root("first"));
    let (code, v, e) = pc.run(pc.install(&new(), &["--yes"]));
    assert!(code != 0 && format!("{v} {e}").contains("is there but cannot be read"), "{v} {e}");
    drop(held);
    assert_eq!((pc.version().as_str(), pc.pid(&pc.root("first"))), (OLD, before));
    std::thread::scope(|s| {
        let held = hold();
        s.spawn(move || {
            std::thread::sleep(Duration::from_secs(4));
            drop(held);
        });
        let (code, v, e) = pc.run(pc.install(&new(), &["--yes"]));
        assert_eq!((code, &v["from"]), (0, &json!(OLD)), "{v} {e}");
    });
    pc.all_on(NEW, &["first"]);
}

/// One that does not run cannot be kept, and `--yes` says so.
#[test]
fn no_way_back_is_said_without_a_question_too() {
    let pc = Pc::new(&[]);
    std::fs::write(pc.exe(), "not a program").unwrap();
    let (code, v, e) = pc.run(pc.install(&new(), &["--yes"]));
    assert!(code == 0 && e.contains("so there is no going back: "), "{v} {e}");
    assert_eq!(pc.version(), NEW);
}

/// A server that reads for long is no failure, and past the limit nothing goes back.
#[test]
fn a_slow_server_is_waited_for() {
    let pc = Pc::new(&["first"]);
    let slow = release(json!({"version": NEW, "slow_start_ms": 6000}));
    let mut c = pc.install(&slow, &["--yes"]);
    c.env("SEOGO_TEST_UPDATE_READ", "1");
    let (code, v, e) = pc.run(c);
    assert!(code == 1 && v["error"].as_str().unwrap().contains("still reads"), "{v} {e}");
    assert_eq!(pc.version(), NEW);
    let reading = pc.pid(&pc.root("first"));
    let (code, v, e) = pc.update(&["--yes"]);
    assert_eq!(code, 0, "{v} {e}");
    pc.all_on(NEW, &["first"]);
    assert_eq!(pc.pid(&pc.root("first")), reading, "it was not started again");
}

/// Cut off at any step and called again, everything is on one version.
#[test]
fn an_update_that_is_cut_off_goes_on() {
    let steps = ["begun", "before-replace", "between-files", "placed", "locked", "stopped", "started", "one-done"];
    std::thread::scope(|s| {
        for part in steps.chunks(2) {
            s.spawn(move || {
                for step in part {
                    let pc = Pc::new(&["first", "second"]);
                    let mut c = pc.install(&new(), &["--yes"]);
                    c.env("SEOGO_TEST_DIE", format!("update:{step}@0"));
                    let (code, v, e) = pc.run(c);
                    assert!(code == 1 && e.contains("stopped before its end"), "{step}: {v} {e}");
                    let (code, v, e) = pc.run({
                        let mut c = pc.command(&unpacked(&new()));
                        c.arg("update").arg("--into").arg(pc.dir.path().join("bin")).arg("--yes");
                        c
                    });
                    assert_eq!(code, 0, "{step}: {v} {e}");
                    pc.all_on(NEW, &["first", "second"]);
                }
            });
        }
    });
}

/// The same while it goes back: called again, it does not try the bad version again.
#[test]
fn going_back_that_is_cut_off_goes_on() {
    std::thread::scope(|s| {
        for step in ["gives-up", "back-placed"] {
            s.spawn(move || {
                let pc = Pc::new(&["first", "second"]);
                let bad = release(json!({"version": NEW, "fails_in": "second"}));
                let mut c = pc.install(&bad, &["--yes"]);
                c.env("SEOGO_TEST_DIE", format!("update:{step}@0"));
                let (code, v, e) = pc.run(c);
                assert!(code == 1 && e.contains("stopped before its end"), "{step}: {v} {e}");
                let mut c = pc.command(&unpacked(&bad));
                c.arg("update").arg("--into").arg(pc.dir.path().join("bin")).arg("--yes");
                let (code, v, e) = pc.run(c);
                assert_eq!(code, 0, "{step}: {v} {e}");
                pc.all_on(OLD, &["first", "second"]);
            });
        }
    });
}

/// The window is closed in the middle: the servers are not left off, also when the
/// new version does not start.
#[test]
fn it_goes_on_when_the_window_is_closed() {
    for (says, end) in [(json!({"version": NEW}), NEW), (json!({"version": NEW, "fails_in": "second"}), OLD)] {
        let pc = Pc::new(&["first", "second"]);
        let mut c = pc.install(&release(says), &["--yes"]);
        let mut p = spawn(c.stdout(Stdio::null()));
        let mut lines = std::io::BufRead::lines(std::io::BufReader::new(p.stderr.take().unwrap()));
        assert!(lines.any(|l| l.unwrap().contains(": stopping")));
        p.kill().unwrap();
        p.wait().unwrap();
        pc.quiet();
        pc.all_on(end, &["first", "second"]);
    }
}

/// A process that works and is stuck: who waits for it is told, and how it goes on.
#[test]
fn an_update_that_hangs_is_said() {
    let pc = Pc::new(&["first"]);
    let mut c = pc.install(&new(), &["--yes"]);
    c.env("SEOGO_TEST_UPDATE_HANGS", "1").env("SEOGO_TEST_UPDATE_SILENCE", "10");
    let (code, v, e) = pc.run(c);
    // (on a busy PC it may not even have begun)
    let until = Instant::now() + Duration::from_secs(60);
    let now = loop {
        let now = std::fs::read_to_string(pc.dir.path().join("bin/.seogo-update/now.json")).ok();
        if let Some(now) = now.and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            break now;
        }
        assert!(Instant::now() < until, "{v} {e}\n{}", pc.written());
        std::thread::sleep(Duration::from_millis(100));
    };
    let pid = now["pid"].as_u64().unwrap();
    let said = |e: &str| e.contains(&format!("the update hangs: process {pid} ")) && e.contains(&format!(" {pid}), and go on with: "));
    assert!(code == 1 && said(&e), "{v} {e}");
    // and the next one that looks
    let mut c = pc.install(&new(), &["--yes"]);
    c.env("SEOGO_TEST_UPDATE_SILENCE", "10");
    let (code, v, e) = pc.run(c);
    assert!(code == 1 && e.contains("Another update runs") && said(&e), "{v} {e}");
    kill(u32::try_from(pid).unwrap());
    let (code, v, e) = pc.run(pc.install(&new(), &["--yes"]));
    assert_eq!(code, 0, "{v} {e}");
    pc.all_on(NEW, &["first"]);
}

/// The program that called it ends it with everything it started, as when a time
/// limit is over: the work goes on, and the same command shows how it ends.
#[test]
fn it_goes_on_when_all_the_caller_started_is_ended() {
    let pc = Pc::new(&["first", "second"]);
    let slow = release(json!({"version": NEW, "slow_start_ms": 6000}));
    let mut c = pc.install(&slow, &["--yes"]);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    let mut p = spawn(c.stdout(Stdio::null()));
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(p.stderr.take().unwrap()));
    let said: Vec<String> = lines.by_ref().map(Result::unwrap).take_while(|l| !l.contains(": starting")).collect();
    assert!(said.iter().any(|l| l.contains("can take some minutes")) && said.iter().any(|l| l.starts_with("Who built seogo 0.5.0: not checked")), "{said:?}");
    kill_all(&p);
    p.wait().unwrap();
    let (code, v, e) = pc.update(&[]);
    assert!(code == 0 && e.contains("Another update runs") && v["to"] == NEW, "{v} {e}");
    pc.all_on(NEW, &["first", "second"]);
}

/// Two at a time: one works, the other shows it, whatever state folder it has.
#[test]
fn only_one_update_works_at_a_time() {
    let pc = Pc::new(&["first"]);
    let slow = release(json!({"version": NEW, "slow_start_ms": 6000}));
    let mut p = spawn(&mut pc.install(&slow, &["--yes"]));
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(p.stderr.take().unwrap()));
    assert!(lines.any(|l| l.unwrap().contains(": starting")));
    let mut c = pc.install(&new(), &["--yes"]);
    c.env("SEOGO_STATE_DIR", pc.dir.path().join("other-state"));
    let (code, v, e) = pc.run(c);
    assert!(code == 0 && e.contains("Another update runs") && v["to"] == NEW, "{v} {e}");
    lines.for_each(drop);
    assert!(p.wait().unwrap().success());
    pc.all_on(NEW, &["first"]);
}

/// The installed program gets the version itself, and refuses another one than asked for.
#[test]
fn the_installed_seogo_gets_a_version() {
    let pc = Pc::new(&["first"]);
    let later = "0.5.1";
    let from = release(json!({"version": later}));
    let update = |args: &[&str]| {
        let mut c = pc.command(&pc.exe());
        c.arg("update").args(args).env("SEOGO_BASE_URL", &from);
        pc.run(c)
    };
    let (code, v, e) = update(&["--to", "0.5.2"]);
    assert!(code == 1 && e.contains("is seogo 0.5.1 and not 0.5.2"), "{v} {e}");
    let (code, v, e) = update(&["--to", "latest"]);
    assert!(code == 1 && e.contains("not a version"), "{v} {e}");
    let (code, v, e) = update(&[]);
    assert!(code == 3 && v["to"] == later && e.contains("checksum ok") && v["origin"].as_str().unwrap().starts_with("not checked: it is from "), "{v} {e}");
    // an installer says what it has seen, and that stays with the files
    let checked = "checked: by the installer";
    for said in [checked, "not checked: later"] {
        let mut c = pc.install(&from, &[]);
        c.env("SEOGO_UPDATE_ORIGIN", said);
        let (code, v, e) = pc.run(c);
        assert_eq!((code, &v["origin"]), (3, &json!(checked)), "{v} {e}");
    }
    let (code, v, e) = update(&["--plan", v["plan"].as_str().unwrap()]);
    assert!(code == 0 && !e.contains("Downloading"), "{v} {e}");
    pc.all_on(later, &["first"]);
}

/// A command that a server runs would end with the server.
#[test]
fn an_update_from_a_hook_is_refused() {
    let pc = Pc::new(&["first"]);
    let (root, said) = (pc.root("first"), pc.dir.path().join("said.txt"));
    let path = |p: &Path| p.to_string_lossy().into_owned();
    let line = format!("{} update --yes --from {} --into {} 2>{}", path(&unpacked(&new())), path(&new()), path(&pc.dir.path().join("bin")), path(&said));
    let line = if cfg!(windows) { json!(["cmd", "/c", line.replace('/', "\\").replace("\\c ", "/c ")]) } else { json!(["sh", "-c", line]) };
    let file = local_config(&pc, &root);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, format!("[hooks]\non_change = {line}\n")).unwrap();
    kill(pc.pid(&root).unwrap());
    pc.start(&root);
    let before = pc.answers("first");
    let token = seogo::perms::issue_room_token(&pc.all[0].0.ws.config().unwrap(), "HR").unwrap();
    let args = json!({"title": "a page", "text": "Some words.\n", "room": "HR", "room_token": token, "actor": "t"}).to_string();
    let (code, v, e) = pc.seogo("first", &["call", "wiki_page_create", "--json", &args]);
    assert_eq!(code, 0, "{v} {e}");
    let until = Instant::now() + Duration::from_secs(180);
    loop {
        let text = std::fs::read_to_string(&said).unwrap_or_default();
        if text.contains("inside a seogo server") {
            break;
        }
        assert!(Instant::now() < until, "{text}");
        std::thread::sleep(Duration::from_millis(100));
    }
    // the same when the hook was stopped meanwhile, because it took too long: nothing but what it
    // told its command says where that runs. A process that is no server is not one, whatever it says
    let from_hook = |of: u64| {
        let mut c = pc.install(&new(), &[]);
        c.env(seogo::schedule::HOOK_OF, of.to_string());
        pc.run(c)
    };
    let (code, v, e) = from_hook(before.1);
    assert!(code == 1 && format!("{v} {e}").contains("inside a seogo server"), "{v} {e}");
    let (code, v, e) = from_hook(std::process::id().into());
    assert!(code == 3 && v["plan"].is_string(), "{v} {e}");
    assert_eq!((pc.answers("first"), pc.version().as_str()), (before, OLD));
}

/// At a terminal the person sees the plan as text and is asked.
#[cfg(target_os = "linux")]
#[test]
fn a_person_is_asked() {
    let pc = Pc::new(&["first"]);
    let line = format!("{} update --from {} --into {}", unpacked(&new()).display(), new().display(), pc.dir.path().join("bin").display());
    for (answer, code, version) in [("n\n", 3, OLD), ("y\n", 0, NEW)] {
        let mut c = pc.command("script".as_ref());
        c.args(["-qec", &line, "/dev/null"]).stdin(Stdio::piped());
        let mut p = spawn(&mut c);
        std::io::Write::write_all(p.stdin.as_mut().unwrap(), answer.as_bytes()).unwrap();
        let o = p.wait_with_output().unwrap();
        let out = String::from_utf8_lossy(&o.stdout).into_owned();
        assert_eq!(o.status.code(), Some(code), "{out}");
        assert!(
            out.contains("seogo 0.4.0 -> 0.5.0")
                && out.contains("who built it    not checked: the files are from")
                && out.contains("1. first")
                && out.contains("by itself when a server does not start")
                && out.contains("Go on?"),
            "{out}"
        );
        assert_eq!(out.contains("For every room that uses it"), code == 0, "{out}");
        pc.all_on(version, &["first"]);
    }
}

/// The work began, and its number could not be written: nobody says that nothing was
/// changed, and the work comes to its end.
#[test]
fn an_update_that_cannot_be_followed_is_not_said_to_have_failed() {
    let pc = Pc::new(&["first"]);
    let mut c = pc.install(&new(), &["--yes"]);
    c.env("SEOGO_TEST_UPDATE_NO_NUMBER", "1");
    let (code, v, e) = pc.run(c);
    assert!(code != 0 && e.contains("has begun and goes on") && !e.contains("nothing was changed"), "{v} {e}");
    // called again it shows the work that runs, or that there is nothing to do
    let until = Instant::now() + Duration::from_secs(100);
    loop {
        let (code, v, e) = pc.run(pc.install(&new(), &["--yes"]));
        if code == 0 {
            break;
        }
        assert!(Instant::now() < until, "{v} {e}");
        std::thread::sleep(Duration::from_millis(500));
    }
    pc.all_on(NEW, &["first"]);
}
