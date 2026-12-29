//! The memory of this process, in bytes.

#[derive(Clone, Copy)]
pub struct Memory {
    /// Physical memory now: `VmRSS` on Linux, the working set on Windows.
    pub resident: usize,
    /// The largest `resident` since the process started.
    pub peak: usize,
    pub private: usize,
}

#[cfg(target_os = "linux")]
pub fn memory() -> Memory {
    let status = std::fs::read_to_string("/proc/self/status").expect("/proc/self/status opens");
    let field = |name: &str| {
        let line = status.lines().find_map(|l| l.strip_prefix(name));
        let kib = line.and_then(|l| l.trim().strip_suffix("kB")?.trim().parse::<usize>().ok());
        kib.expect("the kernel lists the field in kB") * 1024
    };
    Memory {
        resident: field("VmRSS:"),
        peak: field("VmHWM:"),
        private: field("RssAnon:"),
    }
}

#[cfg(windows)]
pub fn memory() -> Memory {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: the handle is this process's own, and `size` is the size of `counters`.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
    Memory {
        resident: counters.WorkingSetSize,
        peak: counters.PeakWorkingSetSize,
        private: counters.PagefileUsage,
    }
}

/// `bytes` in MiB with one decimal.
pub fn mib(bytes: usize) -> String {
    format!("{:.1} MiB", bytes as f64 / f64::from(1 << 20))
}
