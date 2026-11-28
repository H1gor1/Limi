//! Platform input backends own their devices and workers.

#[cfg(any(target_os = "windows", target_os = "macos"))]
mod desktop;
mod geometry;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use crate::{core::Core, proto::Msg};
use crossbeam_channel::Receiver;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

const PUSH_PX: f64 = 80.0;
const PUSH_WINDOW: Duration = Duration::from_millis(400);
const CORNER_PX: f64 = 12.0;

trait InputBackend {
    fn start(core: Arc<Core>) -> Vec<JoinHandle<()>>;
    fn permission_report() -> (bool, String);
    fn grant_permissions() -> String;
}

#[cfg(target_os = "linux")]
type Platform = linux::Linux;

#[cfg(any(target_os = "windows", target_os = "macos"))]
type Platform = desktop::Desktop;

pub const fn supported() -> bool {
    cfg!(any(
        target_os = "linux",
        target_os = "windows",
        target_os = "macos"
    ))
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub fn monitors() -> Vec<crate::config::Mon> {
    desktop::monitors()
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

/// Forward input in order and collapse consecutive absolute moves to the latest position.
fn sender_loop(core: Arc<Core>, rx: Receiver<(String, Msg)>) {
    let mut batch = Vec::with_capacity(128);
    while let Ok(first) = rx.recv() {
        batch.clear();
        batch.push(first);
        batch.extend(rx.try_iter().take(127));
        for i in 0..batch.len() {
            let skip = matches!(batch[i].1, Msg::Move { .. })
                && matches!(batch.get(i + 1), Some((id2, Msg::Move { .. })) if *id2 == batch[i].0);
            if !skip {
                core.send(&batch[i].0, &batch[i].1);
            }
        }
    }
}
