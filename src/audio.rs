//! System audio sharing is currently implemented on Linux.

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
pub use linux::{start, CHUNK_BYTES};

#[cfg(not(target_os = "linux"))]
pub const CHUNK_BYTES: usize = 48_000 * 2 * 2 * 20 / 1000;

pub const fn supported() -> bool {
    cfg!(target_os = "linux")
}

#[cfg(not(target_os = "linux"))]
pub fn start(_core: std::sync::Arc<crate::core::Core>) -> Vec<std::thread::JoinHandle<()>> {
    Vec::new()
}
