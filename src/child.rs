//! Run a program (git, mostly) with a time limit, and end all of it there.
//!
//! What seogo starts is often not what does the work: the `git` on the PATH of
//! Git for Windows is a small program that starts the real one, and git starts
//! hooks. Ending only the first leaves the others at work, and a `git commit`
//! that goes on after seogo gave up still makes its commit. So all of them are
//! ended: on Windows they are in one job object, elsewhere they are found by
//! their parents (one whose parent has ended before is not found).
//!
//! On Windows they also end when seogo itself is ended, from the moment they
//! exist: a program that is only half started would stay for ever, and with it
//! whoever reads the output of seogo to its end.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// How the error of a program that was stopped starts.
pub(crate) const STOPPED: &str = "stopped after ";
/// Said when some of its processes may go on.
pub(crate) const STILL_RUNS: &str = "and a process it started may still run";

/// How long ended processes are waited for: a read or write that is under way
/// is finished first.
const ENDING: Duration = Duration::from_secs(30);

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
/// so a chatty command never blocks on a full pipe.
/// Errors: the program could not start (`io::ErrorKind::NotFound` when it is not
/// installed) or it was stopped (`TimedOut`, [`STOPPED`]).
pub fn run(mut cmd: Command, timeout: Duration, input: Option<Vec<u8>>) -> std::io::Result<CmdOutput> {
    use std::io::Read as _;
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let (mut child, tree) = os::start(cmd)?;
    if let (Some(data), Some(mut si)) = (input, child.stdin.take()) {
        std::thread::spawn(move || {
            use std::io::Write as _;
            let _ = si.write_all(&data);
        });
    }
    let mut so = child.stdout.take().expect("piped stdout");
    let mut se = child.stderr.take().expect("piped stderr");
    let out_t = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = so.read_to_end(&mut b);
        b
    });
    let err_t = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = se.read_to_end(&mut b);
        b
    });
    let start = Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if start.elapsed() > timeout {
            let left = if tree.end(&mut child) { String::new() } else { format!(", {STILL_RUNS}") };
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, format!("{STOPPED}{}s{left}", timeout.as_secs())));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Ok(CmdOutput { code: status.code(), stdout: out_t.join().unwrap_or_default(), stderr: err_t.join().unwrap_or_default() })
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

#[cfg(windows)]
mod os {
    use super::*;
    use std::os::windows::io::AsRawHandle as _;
    use std::os::windows::process::CommandExt as _;
    use std::sync::{Mutex, OnceLock, PoisonError};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, NTSTATUS, SetHandleInformation};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation, QueryInformationJobObject,
        SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{CREATE_SUSPENDED, GetCurrentProcess};

    // std does not give the handle of the first thread, which ResumeThread needs
    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        fn NtResumeProcess(process: HANDLE) -> NTSTATUS;
    }

    /// A job object with the program and everything it starts. Closing it ends
    /// nothing: what git leaves running on purpose goes on.
    pub struct Tree {
        job: Option<Job>,
        _with_seogo: EndsWithSeogo,
    }

    struct Job(HANDLE);

    // SAFETY: a job handle may be used from any thread
    unsafe impl Send for Job {}
    // SAFETY: as above
    unsafe impl Sync for Job {}

    /// While one of these is there, all that seogo has started ends when seogo ends,
    /// however that happens. seogo is itself in a job, so what it starts is
    /// in it from the first moment. Only seogo has the handle.
    struct EndsWithSeogo;

    /// How many [`EndsWithSeogo`] there are.
    static HELD: Mutex<usize> = Mutex::new(0);

    impl EndsWithSeogo {
        fn new() -> EndsWithSeogo {
            let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
            *held += 1;
            if *held == 1 {
                Self::set(true);
            }
            EndsWithSeogo
        }

        fn set(on: bool) {
            // tests of a debug build: git goes on, as with seogo 0.3.1 and older
            #[cfg(debug_assertions)]
            if std::env::var_os("SEOGO_TEST_CHILD_GOES_ON").is_some() {
                return;
            }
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
            info.BasicLimitInformation.LimitFlags = if on { JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE } else { 0 };
            let size = std::mem::size_of_val(&info) as u32;
            // SAFETY: a valid job handle and a buffer of the given size
            unsafe { SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&raw const info).cast(), size) };
        }
    }

    impl Drop for EndsWithSeogo {
        fn drop(&mut self) {
            let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
            *held -= 1;
            if *held == 0 {
                Self::set(false);
            }
        }
    }

    /// Whoever started seogo may have given it handles that every program it starts
    /// gets too: one that outlives seogo would keep the output of seogo open.
    /// (A child that shall have them gets a copy from std.)
    fn keep_own_output() {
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
        let with_seogo = EndsWithSeogo::new();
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
        Ok((child, Tree { job, _with_seogo: with_seogo }))
    }

    impl Tree {
        /// End them all. False when some may still run.
        pub fn end(&self, child: &mut Child) -> bool {
            let Some(job) = &self.job else {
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
            let own = [std::io::stdout().as_raw_handle() as HANDLE, std::io::stderr().as_raw_handle() as HANDLE];
            // SAFETY: plain Win32 calls with the handles of this process
            let given = own.map(|h| unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } != 0);
            assert!(given.contains(&true), "no output to look at");
            let mut c = Command::new("cmd");
            c.args(["/c", "exit 3"]);
            assert_eq!(run(c, Duration::from_secs(60), None).unwrap().code, Some(3));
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
