//! The scheduling priority of a server process.
//!
//! The Windows Task Scheduler starts tasks at its priority 7 unless told
//! otherwise: a below-normal CPU class, low I/O priority and low memory
//! priority, all inherited by the programs a task starts. For a server that
//! people and agents wait on that is wrong: while other programs keep the
//! CPU busy (a build), a reload that takes a second takes minutes, its disk
//! reads may be held back too, and its memory is the first to be paged out. A
//! server therefore puts itself back to normal, the priority it has when it
//! is started by hand. It never goes above normal and leaves a value that is
//! normal or higher alone. `SEOGO_PRIORITY=inherit` keeps what it was
//! started with. Other systems do not lower services this way; nothing is
//! done there.

use serde_json::Value;

/// Raise a lowered priority of this process to normal (unless
/// `SEOGO_PRIORITY=inherit`). Failures are ignored: the server works, only
/// slower, and [`status`] shows it.
pub fn restore_normal() {
    if std::env::var("SEOGO_PRIORITY").is_ok_and(|v| v.eq_ignore_ascii_case("inherit")) {
        return;
    }
    #[cfg(windows)]
    win::restore_normal();
}

/// `{"cpu", "io", "memory"}`, each `"normal"` (or higher) or `"low"`; None
/// where seogo does not look (every system but Windows) or cannot tell.
pub fn status() -> Option<Value> {
    #[cfg(windows)]
    {
        let word = |low: bool| if low { "low" } else { "normal" };
        let (cpu, io, memory) = win::lowered()?;
        Some(serde_json::json!({"cpu": word(cpu), "io": word(io), "memory": word(memory)}))
    }
    #[cfg(not(windows))]
    None
}

/// Lower this process as the Task Scheduler does (tests).
#[cfg(all(windows, feature = "fault-injection"))]
pub fn lower_like_a_task() {
    win::set(windows_sys::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS, 1, 2);
}

#[cfg(windows)]
mod win {
    use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, PROCESSINFOCLASS, ProcessIoPriority};
    use windows_sys::Win32::Foundation::{HANDLE, NTSTATUS};
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetPriorityClass, GetProcessInformation, IDLE_PRIORITY_CLASS, MEMORY_PRIORITY_INFORMATION,
        MEMORY_PRIORITY_NORMAL, NORMAL_PRIORITY_CLASS, ProcessMemoryPriority, SetPriorityClass, SetProcessInformation,
    };

    // windows-sys has only the query; Win32 has no call that sets the I/O
    // priority of a whole process
    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        fn NtSetInformationProcess(process: HANDLE, class: PROCESSINFOCLASS, info: *const core::ffi::c_void, len: u32) -> NTSTATUS;
    }

    /// IO_PRIORITY_HINT IoPriorityNormal (0 very low, 1 low, 2 normal).
    const IO_NORMAL: u32 = 2;
    const SIZE: u32 = std::mem::size_of::<u32>() as u32;

    /// Which of (CPU class, I/O, memory) are below normal.
    pub fn lowered() -> Option<(bool, bool, bool)> {
        let mut io = 0u32;
        let mut len = 0u32;
        let mut mem = MEMORY_PRIORITY_INFORMATION { MemoryPriority: 0 };
        // SAFETY: the pseudo handle of this process and buffers of the given sizes
        unsafe {
            let p = GetCurrentProcess();
            let class = GetPriorityClass(p);
            if class == 0
                || NtQueryInformationProcess(p, ProcessIoPriority, (&mut io as *mut u32).cast(), SIZE, &mut len) != 0
                || GetProcessInformation(p, ProcessMemoryPriority, (&mut mem as *mut MEMORY_PRIORITY_INFORMATION).cast(), SIZE) == 0
            {
                return None;
            }
            Some((class == BELOW_NORMAL_PRIORITY_CLASS || class == IDLE_PRIORITY_CLASS, io < IO_NORMAL, mem.MemoryPriority < MEMORY_PRIORITY_NORMAL))
        }
    }

    pub fn restore_normal() {
        let Some((cpu, io, memory)) = lowered() else { return };
        set(if cpu { NORMAL_PRIORITY_CLASS } else { 0 }, if io { IO_NORMAL } else { u32::MAX }, if memory { MEMORY_PRIORITY_NORMAL } else { u32::MAX });
    }

    /// Set the CPU class (0: leave), I/O and memory priority (MAX: leave).
    pub fn set(class: u32, io: u32, memory: u32) {
        let mem = MEMORY_PRIORITY_INFORMATION { MemoryPriority: memory };
        // SAFETY: as in `lowered`; up to normal needs no privilege
        unsafe {
            let p = GetCurrentProcess();
            if class != 0 {
                SetPriorityClass(p, class);
            }
            if io != u32::MAX {
                NtSetInformationProcess(p, ProcessIoPriority, (&io as *const u32).cast(), SIZE);
            }
            if memory != u32::MAX {
                SetProcessInformation(p, ProcessMemoryPriority, (&mem as *const MEMORY_PRIORITY_INFORMATION).cast(), SIZE);
            }
        }
    }
}
