//! `seogow`: runs `seogo` (the program next to this one) with the same
//! arguments, without a console window.
//!
//! Windows gives a console program such as `seogo.exe` a new console window
//! when it starts without one, for example from a Task Scheduler task at
//! logon. This program is a Windows (GUI subsystem) program with no window
//! of its own and starts seogo with none, so the autostart and daily commit
//! tasks that `seogo setup` and `seogo service install` register run
//! unseen. seogo's output is discarded; its exit code is passed on. Run
//! `seogo` itself in a terminal to see what it prints.
//!
//! seogo runs in a job object that ends every process in it when seogow
//! ends, so stopping the task (`Stop-ScheduledTask`, which ends only the
//! program the task started) also stops the server.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::{Command, Stdio};

fn main() {
    // a task starts this program at low priority; seogo inherits what is set
    // here, so it runs at normal priority from its first instruction
    seogo::priority::restore_normal();
    let name = if cfg!(windows) { "seogo.exe" } else { "seogo" };
    let Some(exe) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(name))) else {
        std::process::exit(2);
    };
    let mut cmd = Command::new(exe);
    cmd.args(std::env::args_os().skip(1)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    let job = {
        use std::os::windows::process::CommandExt as _;
        // CREATE_NO_WINDOW: the child gets no console window either
        cmd.creation_flags(0x0800_0000);
        let job = job::kill_on_close();
        // seogow itself joins the job before seogo starts, so seogo and
        // everything it starts are in it from their first instruction
        let joined = job.as_ref().is_some_and(|j| j.add_current());
        (job, joined)
    };
    let Ok(mut child) = cmd.spawn() else { std::process::exit(2) };
    #[cfg(windows)]
    if let (Some(j), false) = &job {
        // could not join (an older Windows without nested jobs): at least seogo
        use std::os::windows::io::AsRawHandle as _;
        j.add(child.as_raw_handle());
    }
    let code = child.wait().map(|s| s.code().unwrap_or(1)).unwrap_or(2);
    std::process::exit(code);
}

#[cfg(windows)]
mod job {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    /// A job whose processes all end when its last handle closes. The
    /// handle is not inheritable: only seogow holds it, so it closes when
    /// seogow ends, however it ends.
    pub struct Job(HANDLE);

    pub fn kill_on_close() -> Option<Job> {
        // SAFETY: plain Win32 calls; the handle is checked and owned by Job
        unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() {
                return None;
            }
            let job = Job(h);
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            (ok != 0).then_some(job)
        }
    }

    impl Job {
        pub fn add_current(&self) -> bool {
            // SAFETY: valid job handle; GetCurrentProcess is a pseudo handle
            unsafe { AssignProcessToJobObject(self.0, GetCurrentProcess()) != 0 }
        }
        pub fn add(&self, process: std::os::windows::io::RawHandle) -> bool {
            // SAFETY: valid job handle; `process` is the live child's handle
            unsafe { AssignProcessToJobObject(self.0, process as HANDLE) != 0 }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is owned by this Job
            unsafe { CloseHandle(self.0) };
        }
    }
}
