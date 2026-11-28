use super::{Core, InputCmd, InputFocus, Session};
use crate::proto::Msg;
use std::sync::atomic::Ordering;

impl Core {
    pub fn input_ready(&self) -> bool {
        self.active()
            && self.input_enabled.load(Ordering::Relaxed)
            && self.input_ok.load(Ordering::Relaxed)
    }

    pub fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }

    pub fn shutdown(&self) {
        self.stopping.store(true, Ordering::Release);
        self.sharing.store(false, Ordering::Relaxed);
        if let Some(tx) = self.input_tx.lock().unwrap().as_ref() {
            let _ = tx.send(InputCmd::Stop);
        }
        for session in self.sessions.lock().unwrap().values() {
            session.writer.shutdown();
        }
        self.storage.stop();
    }

    pub fn report_capture(&self, ready: bool) {
        self.capture_ready.store(ready, Ordering::SeqCst);
        self.refresh_readiness();
    }

    pub fn report_injector(&self, ready: bool) {
        self.injector_ready.store(ready, Ordering::SeqCst);
        self.refresh_readiness();
    }

    fn refresh_readiness(&self) {
        let ready =
            self.capture_ready.load(Ordering::SeqCst) && self.injector_ready.load(Ordering::SeqCst);
        if self.input_ok.swap(ready, Ordering::SeqCst) != ready {
            self.broadcast_input_ready();
            if !ready {
                self.stop_sharing_input();
            }
        }
    }

    pub(super) fn broadcast_input_ready(&self) {
        self.broadcast(&Msg::InputReady {
            ready: self.input_ready(),
        });
    }

    pub fn take_back(&self) {
        if let Some(tx) = self.input_tx.lock().unwrap().as_ref() {
            let _ = tx.send(InputCmd::TakeBack);
        }
    }

    pub fn reclaim_incoming(&self) {
        if let Some(owner) = self.release_incoming(None) {
            self.send(&owner, &Msg::InputRejected);
        }
    }

    pub(super) fn stop_sharing_input(&self) {
        self.reclaim_incoming();
        self.take_back();
    }

    pub fn begin_control(&self, id: &str) -> bool {
        let mut focus = self.focus.lock().unwrap();
        if !self.input_ready() || !matches!(*focus, InputFocus::Local) {
            return false;
        }
        *focus = InputFocus::Sending(id.to_owned());
        true
    }

    pub fn finish_control(&self, id: &str) {
        let mut focus = self.focus.lock().unwrap();
        if matches!(&*focus, InputFocus::Sending(peer) if peer == id) {
            *focus = InputFocus::Local;
        }
    }

    pub fn input_focus(&self) -> Option<(String, bool)> {
        match &*self.focus.lock().unwrap() {
            InputFocus::Local => None,
            InputFocus::Sending(id) => Some((id.clone(), true)),
            InputFocus::Receiving(id) => Some((id.clone(), false)),
        }
    }

    pub(super) fn release_incoming(&self, peer: Option<&str>) -> Option<String> {
        let mut focus = self.focus.lock().unwrap();
        if let InputFocus::Receiving(owner) = &*focus {
            if peer.is_none_or(|peer| peer == owner) {
                let owner = owner.clone();
                if let Some(tx) = self.inject_tx.lock().unwrap().as_ref() {
                    let _ = tx.try_send(Msg::Leave);
                }
                *focus = InputFocus::Local;
                return Some(owner);
            }
        }
        None
    }

    pub(super) fn input_message(&self, session: &Session, msg: Msg) -> std::io::Result<()> {
        let mut focus = self.focus.lock().unwrap();
        let inject = self.inject_tx.lock().unwrap();
        let Some(tx) = inject.as_ref() else {
            if matches!(msg, Msg::Enter { .. }) {
                session.writer.send(&Msg::InputRejected)?;
            }
            return Ok(());
        };
        let mine = matches!(&*focus, InputFocus::Receiving(owner) if owner == &session.id);
        // Leave must fit even when the backend falls behind. All producers use
        // this lock, so the last slot stays available to release held input.
        let room = tx.capacity().is_none_or(|capacity| tx.len() + 1 < capacity);
        match msg {
            Msg::Enter { .. } => {
                if self.input_ready()
                    && matches!(*focus, InputFocus::Local)
                    && room
                    && tx.try_send(msg).is_ok()
                {
                    *focus = InputFocus::Receiving(session.id.clone());
                } else {
                    session.writer.send(&Msg::InputRejected)?;
                }
            }
            Msg::Leave if mine => {
                let _ = tx.try_send(Msg::Leave);
                *focus = InputFocus::Local;
            }
            _ if mine && self.input_ready() => {
                let motion = matches!(msg, Msg::Move { .. });
                if (!room || tx.try_send(msg).is_err()) && !motion {
                    let _ = tx.try_send(Msg::Leave);
                    *focus = InputFocus::Local;
                    session.writer.send(&Msg::InputRejected)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub fn active(&self) -> bool {
        self.sharing.load(Ordering::Relaxed)
    }
}
