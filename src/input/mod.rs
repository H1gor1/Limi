//! Platform input backends own their devices and workers.

#[cfg(target_os = "linux")]
mod geometry;
#[cfg(target_os = "linux")]
mod linux;

use crate::core::Core;
use std::sync::Arc;
use std::thread::JoinHandle;

trait InputBackend {
    fn start(core: Arc<Core>) -> Vec<JoinHandle<()>>;
    fn permission_report() -> (bool, String);
    fn grant_permissions() -> String;
}

#[cfg(target_os = "linux")]
type Platform = linux::Linux;

#[cfg(not(target_os = "linux"))]
struct Platform;

#[cfg(not(target_os = "linux"))]
impl InputBackend for Platform {
    fn start(_core: Arc<Core>) -> Vec<JoinHandle<()>> {
        Vec::new()
    }
    fn permission_report() -> (bool, String) {
        (
            false,
            "Mouse and keyboard sharing is available on Linux.".into(),
        )
    }
    fn grant_permissions() -> String {
        "Mouse and keyboard sharing is available on Linux.".into()
    }
}

pub const fn supported() -> bool {
    cfg!(target_os = "linux")
}

pub fn start(core: Arc<Core>) -> Vec<JoinHandle<()>> {
    Platform::start(core)
}

pub fn permission_report() -> (bool, String) {
    Platform::permission_report()
}

pub fn grant_permissions() -> String {
    Platform::grant_permissions()
}
