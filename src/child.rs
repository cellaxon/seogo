//! Run a program (git, mostly) with a time limit, and end all of it there.
//!
//! What seogo starts is often not what does the work: the `git` on the PATH of
//! Git for Windows is a small program that starts the real one, and git starts
//! hooks. Ending only the first leaves the others at work, and a `git commit`
//! that goes on after seogo gave up still makes its commit. So all of them are
//! ended: on Windows they are in one job object, elsewhere they are found by
//! their parents (one whose parent has ended before is not found).
//!
//! When seogo itself is ended, nothing ends them: a rebase left in the middle is
//! worse. Only a program that seogo has not let run yet ends with it (Windows):
//! it would stay for ever.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// How the error of a program that was stopped starts.
const STOPPED: &str = "stopped after ";
/// Said when some of its processes may go on.
const STILL_RUNS: &str = "and a process it started may still run";

/// The error of a program that was ended because its time was over.
#[derive(Debug)]
struct Ended {
    secs: u64,
    /// Something it started may still run.
    left: bool,
}

impl std::fmt::Display for Ended {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{STOPPED}{}s", self.secs)?;
        if self.left { write!(f, ", {STILL_RUNS}") } else { Ok(()) }
    }
}

impl std::error::Error for Ended {}

/// Of an error of [`run`]: whether the program was ended, and then whether something it
/// started may still run.
pub(crate) fn ended(e: &std::io::Error) -> Option<bool> {
    e.get_ref()?.downcast_ref::<Ended>().map(|e| e.left)
}

/// How long ended processes are waited for: a read or write that is under way
/// is finished first.
const ENDING: Duration = Duration::from_secs(30);

/// Once a program has ended, what it wrote is read until nothing came for this
/// long, and at most for [`ENDING`]: a process it left running may have its output
/// open for as long as it likes.
const QUIET: Duration = Duration::from_secs(5);

/// Outcome of [`run`].
pub struct CmdOutput {
    /// Exit code (None when ended by a signal).
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Run a command with a time limit, with `input` on its standard input (written by
/// a thread, so a command that writes before it reads never blocks; without
/// it standard input is empty). Both output pipes are drained by reader threads,
/// so a chatty command never blocks on a full pipe. What the command leaves
/// running is not waited for ([`QUIET`]).
/// Errors: the program could not start (`io::ErrorKind::NotFound` when it is not
/// installed) or it was stopped (`TimedOut`, [`STOPPED`]). Without any time it
/// always is, however fast it was: nobody has to be quicker than the program.
pub fn run(mut cmd: Command, timeout: Duration, input: Option<Vec<u8>>) -> std::io::Result<CmdOutput> {
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let (mut child, tree) = os::start(cmd)?;
    if let (Some(data), Some(mut si)) = (input, child.stdin.take()) {
        std::thread::spawn(move || {
            use std::io::Write as _;
            let _ = si.write_all(&data);
        });
    }
    let out = Reader::start(child.stdout.take().expect("piped stdout"));
    let err = Reader::start(child.stderr.take().expect("piped stderr"));
    let start = Instant::now();
    let status = loop {
        if !timeout.is_zero()
            && let Some(st) = child.try_wait()?
        {
            break st;
        }
        if start.elapsed() >= timeout {
            let left = !tree.end(&mut child);
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, Ended { secs: timeout.as_secs(), left }));
        }
        // most git commands take some milliseconds, and one call of seogo may run a hundred
        std::thread::sleep((start.elapsed() / 16).clamp(Duration::from_millis(1), Duration::from_millis(20)));
    };
    Ok(CmdOutput { code: status.code(), stdout: out.rest(), stderr: err.rest() })
}

/// Reads an output in a thread of its own. The thread goes on until the output
/// ends, also when nobody wants it any more: a process that writes to an output
/// nobody reads is ended by it.
struct Reader(std::sync::mpsc::Receiver<Vec<u8>>);

impl Reader {
    fn start(mut from: impl std::io::Read + Send + 'static) -> Reader {
        let (to, parts) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut part = vec![0; 64 * 1024];
            loop {
                match from.read(&mut part) {
                    Ok(n) if n > 0 => {
                        let _ = to.send(part[..n].to_vec());
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    _ => break,
                }
            }
        });
        Reader(parts)
    }

    /// What came, once the program has ended (see [`QUIET`]).
    fn rest(self) -> Vec<u8> {
        let ended = Instant::now();
        let mut all = Vec::new();
        while let Ok(part) = self.0.recv_timeout(QUIET) {
            all.extend(part);
            if ended.elapsed() > ENDING {
                break;
            }
        }
        all
    }
}

/// Whoever started seogo may have given it handles that every program it starts
/// gets too (Windows): one that outlives seogo would keep the output of seogo
/// open. (A child that shall have them gets a copy from std.)
pub(crate) fn keep_own_output() {
    #[cfg(windows)]
    os::keep_own_output();
}

/// From now on this process may have this much memory (Windows and Linux): it breaks when it asks for more.
pub(crate) fn at_most(bytes: u64) {
    #[cfg(windows)]
    os::at_most(bytes);
    #[cfg(target_os = "linux")]
    {
        use rustix::process::{Resource, Rlimit, setrlimit};
        let _ = setrlimit(Resource::Data, Rlimit { current: Some(bytes), maximum: Some(bytes) });
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = bytes;
}

/// Wait at most [`ENDING`] until `ended`.
fn wait_until(mut ended: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while !ended() {
        if start.elapsed() > ENDING {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests of a git that does not answer stand on this: a busy PC must not decide.
    #[test]
    fn without_any_time_a_program_is_always_stopped() {
        for _ in 0..5 {
            let mut c = Command::new(if cfg!(windows) { "cmd" } else { "sh" });
            c.args([if cfg!(windows) { "/c" } else { "-c" }, "exit 0"]);
            let e = run(c, Duration::ZERO, None).err().expect("stopped");
            assert!(e.kind() == std::io::ErrorKind::TimedOut && e.to_string().starts_with(STOPPED), "{e}");
            // whatever a program says, only one that was ended is known as that
            assert!(ended(&e).is_some() && ended(&std::io::Error::other(e.to_string())).is_none());
        }
    }
}

#[cfg(windows)]
mod os {
    use super::*;
    use std::os::windows::io::AsRawHandle as _;
    use std::os::windows::process::CommandExt as _;
    use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, NTSTATUS, SetHandleInformation};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
        QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{CREATE_SUSPENDED, GetCurrentProcess};

    // std does not give the handle of the first thread, which ResumeThread needs
    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        fn NtResumeProcess(process: HANDLE) -> NTSTATUS;
    }

    /// A job object with the program and everything it starts. Closing it ends
    /// nothing: what git leaves running on purpose goes on.
    pub struct Tree(Option<Job>);

    struct Job(HANDLE);

    // SAFETY: a job handle may be used from any thread
    unsafe impl Send for Job {}
    // SAFETY: as above
    unsafe impl Sync for Job {}

    /// While a program is being started, it ends when seogo ends, however that
    /// happens. seogo is itself in a job (only seogo has the handle), so the
    /// program is in it from the first moment, also before std knows of it.
    ///
    /// The job holds all that seogo has started. So a git that another thread
    /// runs ends too when seogo is ended in just this moment: about 3 ms, the time
    /// it takes to make a process (0.1 s was the longest of 7000 in the
    /// tests). That git cannot be left out: a process never leaves its job.
    struct Starting {
        _one_at_a_time: MutexGuard<'static, ()>,
    }

    impl Starting {
        fn new() -> Starting {
            static STARTING: Mutex<()> = Mutex::new(());
            let one = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
            Self::all_end_with_seogo(true);
            Starting { _one_at_a_time: one }
        }

        fn all_end_with_seogo(on: bool) {
            static OWN: OnceLock<Option<Job>> = OnceLock::new();
            let own = OWN.get_or_init(|| {
                // SAFETY: plain Win32 calls; the handle is checked and owned by Job
                unsafe {
                    let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                    (!h.is_null()).then(|| Job(h)).filter(|j| AssignProcessToJobObject(j.0, GetCurrentProcess()) != 0)
                }
            });
            let Some(job) = own else { return };
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            // what `seogo update` leaves running is to outlive every job
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_BREAKAWAY_OK | if on { JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE } else { 0 };
            let size = std::mem::size_of_val(&info) as u32;
            // SAFETY: a valid job handle and a buffer of the given size
            unsafe { SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&raw const info).cast(), size) };
        }
    }

    impl Drop for Starting {
        fn drop(&mut self) {
            Self::all_end_with_seogo(false);
        }
    }

    /// See [`super::at_most`]. The handle stays open, and ends with the process.
    pub(super) fn at_most(bytes: u64) {
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        info.ProcessMemoryLimit = bytes as usize;
        let size = std::mem::size_of_val(&info) as u32;
        // SAFETY: plain Win32 calls with a buffer of the given size; without a handle they only fail
        unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            SetInformationJobObject(h, JobObjectExtendedLimitInformation, (&raw const info).cast(), size);
            AssignProcessToJobObject(h, GetCurrentProcess());
        }
    }

    /// See [`super::keep_own_output`].
    pub(super) fn keep_own_output() {
        for h in [std::io::stdin().as_raw_handle(), std::io::stdout().as_raw_handle(), std::io::stderr().as_raw_handle()] {
            // SAFETY: a plain Win32 call; it only fails when there is no such handle
            unsafe { SetHandleInformation(h as HANDLE, HANDLE_FLAG_INHERIT, 0) };
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is owned by this Job
            unsafe { CloseHandle(self.0) };
        }
    }

    impl Job {
        /// How many of its processes run; None when that is not known.
        fn running(&self) -> Option<u32> {
            let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            let size = std::mem::size_of_val(&info) as u32;
            // SAFETY: a valid job handle and a buffer of the given size
            let ok = unsafe { QueryInformationJobObject(self.0, JobObjectBasicAccountingInformation, (&raw mut info).cast(), size, std::ptr::null_mut()) };
            (ok != 0).then_some(info.ActiveProcesses)
        }
    }

    /// Start it in a job of its own, before it can start anything itself.
    pub fn start(mut cmd: Command) -> std::io::Result<(Child, Tree)> {
        keep_own_output();
        let _starting = Starting::new();
        let mut child = cmd.creation_flags(CREATE_SUSPENDED).spawn()?;
        // tests of a debug build end seogo here: it says so in this file
        #[cfg(debug_assertions)]
        if let Some(f) = std::env::var_os("SEOGO_TEST_CHILD_STARTING") {
            let _ = std::fs::write(f, format!("{} ", child.id()));
            std::thread::sleep(Duration::from_secs(120));
        }
        let process = child.as_raw_handle() as HANDLE;
        // SAFETY: plain Win32 calls; the job handle is checked and owned by Job,
        // `process` is the handle of the live child
        let (job, resumed) = unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            let job = (!h.is_null()).then(|| Job(h)).filter(|j| AssignProcessToJobObject(j.0, process) != 0);
            (job, NtResumeProcess(process))
        };
        if resumed < 0 {
            let _ = child.kill();
            return Err(std::io::Error::other(format!("the program could not be started (status {resumed:#x})")));
        }
        Ok((child, Tree(job)))
    }

    impl Tree {
        /// End them all. False when some may still run.
        pub fn end(&self, child: &mut Child) -> bool {
            let Some(job) = &self.0 else {
                let _ = child.kill();
                return false;
            };
            // SAFETY: a valid job handle
            unsafe { TerminateJobObject(job.0, 1) };
            wait_until(|| job.running() == Some(0) && matches!(child.try_wait(), Ok(Some(_))))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows_sys::Win32::Foundation::GetHandleInformation;

        #[test]
        fn a_program_does_not_get_the_output_of_seogo() {
            let git: fn() = || {
                let mut c = Command::new("cmd");
                c.args(["/c", "exit 3"]);
                assert_eq!(run(c, Duration::from_secs(60), None).unwrap().code, Some(3));
            };
            let hook: fn() = || {
                let argv = ["cmd", "/c", "exit 3"].map(String::from);
                assert_eq!(crate::schedule::run_hook(std::path::Path::new("."), &argv, "SEOGO_X", "x"), Ok(3));
            };
            for start in [git, hook] {
                not_given(start);
            }
        }

        fn not_given(start: fn()) {
            let own = [std::io::stdout().as_raw_handle() as HANDLE, std::io::stderr().as_raw_handle() as HANDLE];
            // SAFETY: plain Win32 calls with the handles of this process
            let given = own.map(|h| unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } != 0);
            assert!(given.contains(&true), "no output to look at");
            start();
            for h in own.into_iter().zip(given).filter_map(|(h, given)| given.then_some(h)) {
                let mut flags = 0;
                // SAFETY: as above
                assert!(unsafe { GetHandleInformation(h, &mut flags) } != 0);
                assert_eq!(flags & HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

#[cfg(unix)]
mod os {
    use super::*;
    use std::collections::BTreeMap;

    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    const SIGKILL: i32 = 9;
    const SIGTERM: i32 = 15;

    /// Every running process: number -> (its parent, when it started). A number
    /// is used again.
    type Processes = BTreeMap<i32, (i32, String)>;

    fn processes() -> Processes {
        if std::path::Path::new("/proc/self/stat").exists() { from_proc() } else { from_ps() }
    }

    fn from_proc() -> Processes {
        let ids = std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok());
        ids.filter_map(|id| {
            let stat = String::from_utf8_lossy(&std::fs::read(format!("/proc/{id}/stat")).ok()?).into_owned();
            // after the name, which can hold anything: state, parent, ..., start (19)
            let f: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
            let runs = !matches!(*f.first()?, "Z" | "X");
            runs.then_some((id, (f.get(1)?.parse().ok()?, f.get(19)?.to_string())))
        })
        .collect()
    }

    fn from_ps() -> Processes {
        let out = Command::new("ps").args(["-A", "-o", "pid=,ppid=,stat=,lstart="]).stdin(Stdio::null()).output();
        let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        text.lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                let runs = !f.get(2)?.starts_with('Z');
                runs.then_some((f[0].parse().ok()?, (f[1].parse().ok()?, f.get(3..)?.join(" "))))
            })
            .collect()
    }

    pub struct Tree;

    pub fn start(mut cmd: Command) -> std::io::Result<(Child, Tree)> {
        Ok((cmd.spawn()?, Tree))
    }

    impl Tree {
        /// End the program and what it started. False when some may still run.
        pub fn end(&self, child: &mut Child) -> bool {
            let first = child.id() as i32;
            // seen so far: number -> start
            let mut known: BTreeMap<i32, String> = processes().remove(&first).map(|(_, start)| (first, start)).into_iter().collect();
            let mut left = |child: &mut Child| -> Vec<i32> {
                let _ = child.try_wait();
                let all = processes();
                known.retain(|id, start| all.get(id).is_some_and(|(_, s)| s == start));
                loop {
                    let new = all.iter().find(|(id, (parent, _))| !known.contains_key(id) && known.contains_key(parent));
                    let Some((id, (_, start))) = new else { break };
                    known.insert(*id, start.clone());
                }
                known.keys().copied().collect()
            };
            // asked to end, git removes its lock files
            for (signal, wait) in [(SIGTERM, Duration::from_secs(5)), (SIGKILL, ENDING)] {
                let start = Instant::now();
                let mut told = std::collections::BTreeSet::new();
                loop {
                    let ids = left(child);
                    if ids.is_empty() || start.elapsed() > wait {
                        break;
                    }
                    // also one that was started meanwhile
                    for id in ids.into_iter().filter(|id| told.insert(*id)) {
                        // SAFETY: a plain system call; the process was running just now
                        unsafe { kill(id, signal) };
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            // (should seogo not see the processes of the system: at least this one)
            let _ = child.kill();
            wait_until(|| matches!(child.try_wait(), Ok(Some(_)))) && left(child).is_empty()
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn a_process_is_found_with_its_parent() {
            let mut c = super::Command::new("sleep").arg("60").spawn().unwrap();
            let id = c.id() as i32;
            for (all, there) in [(super::from_proc(), cfg!(target_os = "linux")), (super::from_ps(), super::Command::new("ps").output().is_ok())] {
                if there {
                    assert_eq!(all[&id].0, std::process::id() as i32);
                    assert!(!all[&id].1.is_empty());
                }
            }
            c.kill().unwrap();
            c.wait().unwrap();
        }
    }
}
