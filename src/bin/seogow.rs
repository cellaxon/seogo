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
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::{Command, Stdio};

fn main() {
    let name = if cfg!(windows) { "seogo.exe" } else { "seogo" };
    let Some(exe) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(name))) else {
        std::process::exit(2);
    };
    let mut cmd = Command::new(exe);
    cmd.args(std::env::args_os().skip(1)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // CREATE_NO_WINDOW: the child gets no console window either
        cmd.creation_flags(0x0800_0000);
    }
    let code = cmd.status().map(|s| s.code().unwrap_or(1)).unwrap_or(2);
    std::process::exit(code);
}
