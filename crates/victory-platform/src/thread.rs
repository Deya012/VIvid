//! Threads: start with a chosen stack size, join for an exit code, identify.

#[cfg(windows)]
#[path = "win32/thread.rs"]
mod imp;
#[cfg(target_os = "macos")]
#[path = "macos/thread.rs"]
mod imp;

pub use imp::*;

/// Thread-pool objects the title made (`CreateThreadpoolWork`/`Timer`) and work it submitted or
/// timers it armed, each run on a thread of its own: for the memory trace.
pub static POOL_OBJECTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static POOL_SUBMITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
