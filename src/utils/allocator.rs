//! Process-wide glibc tuning for the long-lived compositor.
//!
//! The compositor mixes the main event loop with renderer, readback, GPU
//! worker and D-Bus threads. Without an arena cap, glibc creates a separate
//! 64 MiB heap reservation per contending thread; once a large transient
//! buffer frees into an arena, the adaptive mmap threshold rises and freed
//! whole-output buffers stay resident in dozens of arenas (observed ~1 GiB
//! across ~33 arenas). Two arenas keep contention low; a fixed mmap threshold
//! sends large buffers straight to mmap so they return to the OS on free.

#[cfg(target_env = "gnu")]
pub const ARENA_MAX: i32 = 2;
/// Allocations from this size up get their own mapping and return to the OS
/// on free. Explicitly setting it also stops glibc's dynamic threshold from
/// rising after the first large free.
#[cfg(target_env = "gnu")]
pub const MMAP_THRESHOLD: i32 = 512 * 1024;

/// Call once at process start, before any worker thread is spawned.
pub fn configure() {
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, ARENA_MAX);
        libc::mallopt(libc::M_MMAP_THRESHOLD, MMAP_THRESHOLD);
    }
}

/// Return free heap pages in all arenas to the kernel. Called periodically
/// from the compositor fallback timer.
pub fn trim_idle() {
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::malloc_trim(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arena_limit_is_configured_and_trim_is_safe() {
        #[cfg(target_env = "gnu")]
        {
            assert_eq!(ARENA_MAX, 2);
            assert_eq!(MMAP_THRESHOLD, 512 * 1024);
        }
        configure();
        trim_idle();
    }
}
