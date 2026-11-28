use super::{Core, Discovered, PairStep, PendingPair, DEFAULT_PORT};
use crate::config::PeerRecord;
use crate::proto::{self, Incoming, Msg, Writer};
use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

impl Core {
    pub fn pair_start(self: &Arc<Self>) {
        *self.pair.lock().unwrap() = PairStep::Searching;
        *self.pair_since.lock().unwrap() = Some(Instant::now());
        self.pair_tried.lock().unwrap().clear();
        self.advertise();
    }

    pub fn pair_cancel(&self) {
        let mut pending = self.pending.lock().unwrap();
        *self.pair.lock().unwrap() = PairStep::Idle;
        *self.pair_since.lock().unwrap() = None;
        if let Some(pair) = pending.take() {
            std::thread::spawn(move || {
                let _ = pair.writer.send_confirm(&Msg::PairConfirm { ok: false });
                pair.writer.shutdown();
            });
        }
        drop(pending);
        self.advertise();
    }

    pub fn pairing_open(&self) -> bool {
        matches!(
            *self.pair.lock().unwrap(),
            PairStep::Searching | PairStep::Found { .. } | PairStep::Waiting { .. }
        )
    }

    /// Show the waiting state immediately and let the connection worker send confirmation.
    pub fn pair_answer(self: &Arc<Self>, yes: bool) {
        let mut pending = self.pending.lock().unwrap();
        let Some(pair) = pending.as_ref() else { return };
        let mut step = self.pair.lock().unwrap();
        if !matches!(*step, PairStep::Found { .. }) {
            return;
        }
        let writer = Arc::clone(&pair.writer);
        if yes {
            *step = PairStep::Waiting {
                name: pair.record.name.clone(),
            };
        } else {
            pending.take();
            *step = PairStep::Failed {
                reason: "Pairing declined on this computer.".into(),
            };
        }
        drop(step);
        drop(pending);
        let core = Arc::clone(self);
        std::thread::spawn(move || {
            let sent = writer.send_confirm(&Msg::PairConfirm { ok: yes });
            if let Err(error) = sent {
                let mut pending = core.pending.lock().unwrap();
                if pending
                    .as_ref()
                    .is_some_and(|p| Arc::ptr_eq(&p.writer, &writer))
                {
                    pending.take();
                    *core.pair.lock().unwrap() = PairStep::Failed {
                        reason: format!("Could not send confirmation: {error}"),
                    };
                }
                writer.shutdown();
                return;
            }
            if !yes {
                writer.shutdown();
                return;
            }
            if let Some(pair) = core
                .pending
                .lock()
                .unwrap()
                .as_mut()
                .filter(|p| Arc::ptr_eq(&p.writer, &writer))
            {
                pair.local = Some(true);
            }
            core.pair_check();
        });
    }

    fn pair_check(self: &Arc<Self>) {
        let mut pending = self.pending.lock().unwrap();
        let Some(p) = pending.as_ref() else { return };
        match (p.local, p.remote) {
            (Some(true), Some(true)) => {
                let rec = p.record.clone();
                p.writer.shutdown();
                *pending = None;
                {
                    let mut cfg = self.cfg.lock().unwrap();
                    cfg.peers.retain(|x| x.id != rec.id);
                    cfg.peers.push(rec.clone());
                    self.storage.submit(&cfg);
                }
                *self.pair.lock().unwrap() = PairStep::Done {
                    name: rec.name.clone(),
                };
                drop(pending);
                self.toast(format!("Connected to {}", rec.name));
                self.advertise();
            }
            (_, Some(false)) => {
                p.writer.shutdown();
                *pending = None;
                *self.pair.lock().unwrap() = PairStep::Failed {
                    reason: "The other computer declined pairing".into(),
                };
            }
            _ => {}
        }
    }

    /// Connect directly to an address when automatic discovery is unavailable.
    pub fn dial_address(self: &Arc<Self>, text: &str) {
        let text = text.trim();
        let addr: Option<SocketAddr> = text.parse::<SocketAddr>().ok().or_else(|| {
            text.parse::<IpAddr>()
                .ok()
                .map(|ip| SocketAddr::new(ip, DEFAULT_PORT))
        });
        let Some(addr) = addr else {
            self.toast(format!("Invalid address: {text}"));
            return;
        };
        if !self.pairing_open() {
            self.pair_start();
        }
        let core = self.clone();
        std::thread::spawn(move || {
            if let Err(e) = core.clone().dial(addr, None, "pair") {
                core.note(format!("Could not connect to {addr}: {e}"));
                let mut p = core.pair.lock().unwrap();
                if *p == PairStep::Searching {
                    *p = PairStep::Failed {
                        reason: format!("Could not connect to {addr}: {e}"),
                    };
                }
            }
        });
    }

    pub(super) fn connect_pairing(self: &Arc<Self>) {
        if *self.pair.lock().unwrap() != PairStep::Searching {
            return;
        }
        let paired: HashSet<String> = self
            .cfg
            .lock()
            .unwrap()
            .peers
            .iter()
            .map(|p| p.id.clone())
            .collect();
        let cands: Vec<Discovered> = self
            .discovered
            .lock()
            .unwrap()
            .values()
            .filter(|d| d.pairing && !paired.contains(&d.id))
            .cloned()
            .collect();
        for d in cands {
            // Let the lower device ID initiate to avoid simultaneous connections.
            if self.my_id.as_str() > d.id.as_str()
                || !self.pair_tried.lock().unwrap().insert(d.id.clone())
            {
                continue;
            }
            let core = self.clone();
            std::thread::spawn(move || {
                for a in d.addrs {
                    if core.clone().dial(a, Some(d.id.clone()), "pair").is_ok() {
                        break;
                    }
                }
            });
        }
    }

    pub(super) fn run_pairing(
        self: Arc<Self>,
        writer: Arc<Writer>,
        mut reader: proto::Reader,
        record: PeerRecord,
        code: String,
    ) -> std::io::Result<()> {
        let mut pending = self.pending.lock().unwrap();
        if !self.pairing_open() || pending.is_some() {
            drop(pending);
            let _ = writer.send_confirm(&Msg::PairConfirm { ok: false });
            return Err(std::io::Error::other(
                "Pairing request received outside pairing mode",
            ));
        }
        let name = record.name.clone();
        *pending = Some(PendingPair {
            writer: writer.clone(),
            record,
            local: None,
            remote: None,
        });
        *self.pair.lock().unwrap() = PairStep::Found { name, code };
        drop(pending);
        reader.set_timeout(Some(Duration::from_secs(120)));
        loop {
            match reader.recv() {
                Ok(Incoming::Msg(Msg::PairConfirm { ok })) => {
                    if let Some(p) = self
                        .pending
                        .lock()
                        .unwrap()
                        .as_mut()
                        .filter(|p| Arc::ptr_eq(&p.writer, &writer))
                    {
                        p.remote = Some(ok);
                    }
                    self.pair_check();
                    if !ok {
                        return Ok(());
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    let mut pending = self.pending.lock().unwrap();
                    let mut step = self.pair.lock().unwrap();
                    let failed = pending.as_ref().is_some_and(|p| {
                        let confirming = p.remote == Some(true)
                            && p.local.is_none()
                            && matches!(*step, PairStep::Waiting { .. });
                        Arc::ptr_eq(&p.writer, &writer) && !confirming
                    });
                    if failed {
                        pending.take();
                        *step = PairStep::Failed {
                            reason: format!("Connection lost: {e}"),
                        };
                    }
                    return Ok(());
                }
            }
        }
    }
}
