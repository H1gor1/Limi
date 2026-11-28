//! System audio over an encrypted peer session.

#[cfg(target_os = "linux")]
#[path = "audio/linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "audio/macos.rs"]
mod platform;
#[cfg(target_os = "windows")]
#[path = "audio/windows.rs"]
mod platform;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[path = "audio/stream.rs"]
mod stream;

#[cfg(any(target_os = "macos", target_os = "windows", test))]
#[path = "audio/pcm.rs"]
mod pcm;

pub const RATE: u32 = 48_000;
pub const CHANNELS: u16 = 2;
pub const CHUNK_BYTES: usize = RATE as usize * CHANNELS as usize * 2 * 20 / 1000;
type Chunk = [u8; CHUNK_BYTES];

// At most 120 ms of audio can wait in each application queue.
const MAX_BACKLOG: usize = 6;

pub const fn supported() -> bool {
    cfg!(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows"
    ))
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub use stream::start;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub fn start(_core: std::sync::Arc<crate::core::Core>) -> Vec<std::thread::JoinHandle<()>> {
    Vec::new()
}
