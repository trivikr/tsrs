//! tsrs-only: the cores the process may run on, a core with two hardware threads (SMT) counted once.
//!
//! `--fast` sizes its checker pool from this rather than from `available_parallelism`. Two checkers on the two
//! hardware threads of one core share its caches and execution units. On an 8-core, 16-thread Ryzen, 8 checkers
//! instead of 16 took 22-61% less CPU and 4-35% less peak RSS; wall time went from -28% (t3code) to +14% (vscode)
//! and +33% (next-packages-next) (notes/perf-fast-physical-cores.md).
//! The machines the default was measured on (Apple Silicon, Graviton, the Depot EPYC 9R45 runners) run one thread
//! per core, and there this is `available_parallelism`.

use std::num::NonZero;
use std::sync::OnceLock;

/// `count_available_cores`, read once per process.
pub fn available_cores() -> usize {
    static CORES: OnceLock<usize> = OnceLock::new();
    *CORES.get_or_init(count_available_cores)
}

/// The calling thread's available parallelism (CPU affinity and quota) with each core counted once. Where the
/// topology cannot be read, `available_parallelism`.
pub fn count_available_cores() -> usize {
    let logical = std::thread::available_parallelism().map_or(1, NonZero::get);
    physical_cores(logical).map_or(logical, |cores| cores.clamp(1, logical))
}

// Linux: the distinct cores (`core_cpus_list`, the hardware threads of one core) among the CPUs this thread may run
// on. A CPU quota below that count still lowers the result through `available_parallelism`.
#[cfg(target_os = "linux")]
fn physical_cores(_logical: usize) -> Option<usize> {
    let status = std::fs::read_to_string("/proc/thread-self/status")
        .or_else(|_| std::fs::read_to_string("/proc/self/status"))
        .ok()?;
    let allowed = status.lines().find_map(|line| line.strip_prefix("Cpus_allowed_list:"))?;
    let mut cores = rustc_hash::FxHashSet::default();
    for cpu in parse_cpu_list(allowed.trim())? {
        let topology = format!("/sys/devices/system/cpu/cpu{cpu}/topology");
        let siblings = std::fs::read_to_string(format!("{topology}/core_cpus_list"))
            .or_else(|_| std::fs::read_to_string(format!("{topology}/thread_siblings_list")))
            .ok()?;
        cores.insert(siblings.trim().to_owned());
    }
    (!cores.is_empty()).then_some(cores.len())
}

// "0-3,8,10-11" -> 0, 1, 2, 3, 8, 10, 11.
#[cfg(target_os = "linux")]
fn parse_cpu_list(list: &str) -> Option<Vec<usize>> {
    let mut cpus = Vec::new();
    for part in list.split(',').filter(|part| !part.is_empty()) {
        if let Some((first, last)) = part.split_once('-') {
            cpus.extend(first.parse::<usize>().ok()?..=last.parse::<usize>().ok()?);
        } else {
            cpus.push(part.parse().ok()?);
        }
    }
    Some(cpus)
}

// macOS: affinity cannot be restricted, so scale the available parallelism by the machine's cores per hardware
// thread (one on Apple Silicon, a half on Intel Macs with Hyper-Threading).
#[cfg(target_os = "macos")]
fn physical_cores(logical: usize) -> Option<usize> {
    let physical = sysctl_count(c"hw.physicalcpu")?;
    let threads = sysctl_count(c"hw.logicalcpu")?;
    (physical > 0 && threads >= physical).then(|| logical * physical / threads)
}

#[cfg(target_os = "macos")]
fn sysctl_count(name: &std::ffi::CStr) -> Option<usize> {
    let mut value: libc::c_int = 0;
    let mut size = size_of::<libc::c_int>();
    // SAFETY: `name` is NUL-terminated, and `value` and `size` describe a writable `c_int`.
    let status = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&raw mut value).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (status == 0 && size == size_of::<libc::c_int>()).then(|| usize::try_from(value).ok()).flatten()
}

// Elsewhere (Windows): not read; every hardware thread counts.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn physical_cores(_logical: usize) -> Option<usize> {
    None
}
