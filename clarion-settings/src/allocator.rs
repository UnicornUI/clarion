//! Process-wide glibc tuning for the long-lived settings process.
//!
//! Two arenas keep cross-thread allocation contention low without
//! multiplying per-thread arenas, and a fixed mmap threshold stops glibc
//! from leaving large one-off buffers in an arena after they are freed.

#[cfg(target_env = "gnu")]
pub(crate) const ARENA_MAX: i32 = 2;
/// Allocations from this size up get their own mapping and return to the OS
/// on free. Setting it also stops glibc from raising its dynamic mmap
/// threshold after the first large free.
#[cfg(target_env = "gnu")]
pub(crate) const MMAP_THRESHOLD: i32 = 512 * 1024;

/// Call once at process start, before any worker thread.
pub(crate) fn configure() {
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, ARENA_MAX);
        libc::mallopt(libc::M_MMAP_THRESHOLD, MMAP_THRESHOLD);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arena_limit_and_mmap_threshold_stay_small() {
        #[cfg(target_env = "gnu")]
        {
            assert_eq!(ARENA_MAX, 2);
            assert_eq!(MMAP_THRESHOLD, 512 * 1024);
        }
        configure();
    }
}
