//! Process memory telemetry and working-set trimming to keep idle footprint ultra-low.

use std::mem::size_of;
use windows::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::GetCurrentProcess;

#[derive(Debug, Clone, Copy, Default)]
pub struct MemoryStats {
    pub working_set_bytes: u64,
    pub private_bytes: u64,
}

impl MemoryStats {
    pub fn working_set_mb(self) -> f64 {
        self.working_set_bytes as f64 / (1024.0 * 1024.0)
    }

    pub fn private_mb(self) -> f64 {
        self.private_bytes as f64 / (1024.0 * 1024.0)
    }
}

pub fn query_memory_stats() -> MemoryStats {
    let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        )
    };
    if ok.is_ok() {
        MemoryStats {
            working_set_bytes: pmc.WorkingSetSize as u64,
            private_bytes: pmc.PrivateUsage as u64,
        }
    } else {
        MemoryStats::default()
    }
}

/// Asks Windows to reclaim freed pages from our working set immediately after releasing large buffers.
pub fn trim_working_set() {
    unsafe {
        let _ = EmptyWorkingSet(GetCurrentProcess());
    }
}
