use crate::config::Config;
use crossbeam_channel::{bounded, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

pub(super) struct Storage {
    pending: Arc<Mutex<Option<Config>>>,
    wake: Mutex<Option<Sender<()>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Storage {
    pub(super) fn start() -> Self {
        let (wake, events) = bounded(1);
        let pending = Arc::new(Mutex::new(None::<Config>));
        let queue = Arc::clone(&pending);
        let worker = thread::spawn(move || {
            while events.recv().is_ok() {
                let snapshot = queue.lock().unwrap().take();
                if let Some(snapshot) = snapshot {
                    snapshot.save();
                }
            }
        });
        Self {
            pending,
            wake: Mutex::new(Some(wake)),
            worker: Mutex::new(Some(worker)),
        }
    }

    // Call with the live configuration locked to preserve the order of changes.
    pub(super) fn submit(&self, config: &Config) {
        if let Some(wake) = self.wake.lock().unwrap().as_ref() {
            *self.pending.lock().unwrap() = Some(config.clone());
            let _ = wake.try_send(());
        }
    }

    pub(super) fn stop(&self) {
        self.wake.lock().unwrap().take();
        if let Some(worker) = self.worker.lock().unwrap().take() {
            let _ = worker.join();
        }
    }
}
