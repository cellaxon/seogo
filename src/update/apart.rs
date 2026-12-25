//! A process that goes on when the window or the agent that started it ends.
use serde_json::json;
use std::io::Write as _;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// Start `c` apart from this process: without its output, its console and its
/// session, and (Windows) outside the job of this process if that lets it.
pub fn spawn(mut c: Command) -> std::io::Result<Child> {
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    os::spawn(c)
}

/// How long a seogo that only starts another one, or looks, may take.
const SHORT: Duration = Duration::from_secs(120);

/// Wait for a [`spawn`]ed process that has little to do. None: it did not end in
/// time, and was ended.
pub fn wait(child: &mut Child) -> std::io::Result<Option<ExitStatus>> {
    let until = Instant::now() + SHORT;
    loop {
        if let Some(s) = child.try_wait()? {
            return Ok(Some(s));
        }
        if Instant::now() >= until {
            let _ = child.kill();
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The argument of the seogo between: the one it starts does the work.
pub const BETWEEN: &str = "--between";

/// What [`between`] ends with when the work began and its number is not in the log.
pub const UNSEEN: i32 = 3;

/// Start this program again with the same arguments, write its number into `log`,
/// and end. What does the work then has no parent any more: `taskkill /T` and others
/// that end a program with all it started find those by their parent.
pub fn between(log: &Path) -> Result<i32, String> {
    let mut c = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    c.args(std::env::args_os().skip(1).filter(|a| a != BETWEEN));
    let mut f = std::fs::OpenOptions::new().append(true).open(log).map_err(|e| e.to_string())?;
    let child = spawn(c).map_err(|e| e.to_string())?;
    // (a full disk: the work goes on all the same)
    let lost = crate::txn::fault::number("SEOGO_TEST_UPDATE_NO_NUMBER").is_some();
    let noted = !lost && f.write_all(format!("{}\n", json!({"pid": child.id()})).as_bytes()).is_ok();
    Ok(if noted { 0 } else { UNSEEN })
}

/// Whether what this process starts can end with the window: it runs in a job
/// that does not let it go.
pub fn bound() -> bool {
    crate::txn::fault::number("SEOGO_TEST_UPDATE_BOUND").is_some() || os::bound()
}

/// For [`bound`]: whether this process is in a job.
pub fn in_job() -> bool {
    os::in_job()
}

/// The argument of the seogo that [`bound`] starts to look.
pub const LOOK: &str = "--in-job";

#[cfg(windows)]
mod os {
    use super::*;
    use std::os::windows::process::CommandExt as _;
    use windows_sys::Win32::System::JobObjects::IsProcessInJob;
    use windows_sys::Win32::System::Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, GetCurrentProcess};

    pub fn spawn(mut c: Command) -> std::io::Result<Child> {
        crate::child::keep_own_output();
        // (a console of its own that nobody sees: what it starts opens none)
        c.creation_flags(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB).spawn().or_else(|_| c.creation_flags(CREATE_NO_WINDOW).spawn())
    }

    pub fn bound() -> bool {
        let Ok(exe) = std::env::current_exe() else { return true };
        let mut c = Command::new(exe);
        c.args(["update", LOOK]);
        super::spawn(c).and_then(|mut p| wait(&mut p)).map_or(true, |s| s.is_none_or(|s| !s.success()))
    }

    pub fn in_job() -> bool {
        let mut yes = 0;
        // SAFETY: a plain Win32 call with a pseudo handle and a valid pointer
        unsafe { IsProcessInJob(GetCurrentProcess(), std::ptr::null_mut(), &mut yes) == 0 || yes != 0 }
    }
}

#[cfg(unix)]
mod os {
    use super::*;
    use std::os::unix::process::CommandExt as _;

    unsafe extern "C" {
        fn setsid() -> i32;
    }

    pub fn spawn(mut c: Command) -> std::io::Result<Child> {
        // SAFETY: `setsid` may be called between fork and exec
        unsafe {
            c.pre_exec(|| {
                setsid();
                Ok(())
            })
        }
        .spawn()
    }

    pub fn bound() -> bool {
        false
    }

    pub fn in_job() -> bool {
        false
    }
}
