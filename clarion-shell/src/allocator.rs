//! Process-wide glibc tuning for the long-lived shell process.
//!
//! The shell is dominated by a handful of threads doing UI, services and
//! occasional decode work. Two arenas keep cross-thread allocation contention
//! low without multiplying per-thread arenas across the worker set.

#[cfg(target_env = "gnu")]
pub(crate) const ARENA_MAX: i32 = 2;
/// Allocations from this size up get their own mapping and return to the OS
/// on free. Setting it also stops glibc from raising its dynamic mmap
/// threshold after the first large free, which otherwise leaves freed
/// wallpaper/icon buffers stuck in a malloc arena.
#[cfg(target_env = "gnu")]
pub(crate) const MMAP_THRESHOLD: i32 = 512 * 1024;

/// Caps glibc arenas and fixes the mmap threshold. Call once at process
/// start, before any worker thread.
pub(crate) fn configure() {
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, ARENA_MAX);
        libc::mallopt(libc::M_MMAP_THRESHOLD, MMAP_THRESHOLD);
    }
}

/// Returns free heap pages to the kernel. Called once after the shell has been
/// idle for a while, so large one-off decode buffers do not keep RSS high.
pub(crate) fn trim_idle() {
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::malloc_trim(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arena_limit_stays_small_and_trim_is_safe() {
        #[cfg(target_env = "gnu")]
        {
            assert_eq!(ARENA_MAX, 2);
            assert_eq!(MMAP_THRESHOLD, 512 * 1024);
        }
        #[cfg(not(target_env = "gnu"))]
        let _ = ARENA_MAX;
        configure();
        trim_idle();
    }
}
