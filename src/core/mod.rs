//! Manage LAN discovery, pairing, encrypted peer sessions, and message routing.

use crate::config::{Config, Mon, PeerRecord, Placement};
use crate::proto::{Msg, Writer};
use crossbeam_channel::Sender;
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod focus;
mod network;
mod pairing;
mod storage;
mod transfer;
pub use transfer::TransferStatus;

pub const SERVICE: &str = "_limi._tcp.local.";
pub const DEFAULT_PORT: u16 = 47821;
const PAIR_TIMEOUT: Duration = Duration::from_secs(120);

pub struct Session {
    pub id: String,
    pub name: String,
    pub writer: Writer,
    /// Device ID of the connection initiator, used to resolve duplicate sessions.
    pub initiator: String,
    input_ready: AtomicBool,
    transfer: Mutex<()>,
    transfer_status: Mutex<Option<TransferStatus>>,
}

#[derive(Clone, Debug)]
pub struct Discovered {
    pub id: String,
    pub name: String,
    pub addrs: Vec<SocketAddr>,
    pub pairing: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PairStep {
    Idle,
    Searching,
    Found { name: String, code: String },
    Waiting { name: String },
    Done { name: String },
    Failed { reason: String },
}

struct PendingPair {
    writer: Arc<Writer>,
    record: PeerRecord,
    local: Option<bool>,
    remote: Option<bool>,
}

#[derive(Clone, Debug)]
pub struct ClipInfo {
    pub kind: &'static str,
    pub summary: String,
    pub from: String,
    pub at: Instant,
}

#[derive(Clone, Debug)]
pub struct PeerView {
    pub id: String,
    pub name: String,
    pub connected: bool,
    pub screen: Option<(u32, u32)>,
    pub placement: Option<Placement>,
    pub input_ready: bool,
}

/// Commands for the local input backend.
pub enum InputCmd {
    #[cfg(target_os = "linux")]
    PeerGone(String),
    TakeBack,
    Stop,
}

pub enum ClipCmd {
    Files(Vec<PathBuf>),
    Text(String),
    Image(u32, u32, Vec<u8>),
}

#[derive(Default)]
enum InputFocus {
    #[default]
    Local,
    #[cfg(target_os = "linux")]
    Sending(String),
    Receiving(String),
}

pub struct Core {
    cfg: Mutex<Config>,
    storage: storage::Storage,
    clipboard_cache: PathBuf,
    pub my_id: String,
    pub port: Mutex<u16>,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    pub discovered: Mutex<HashMap<String, Discovered>>,
    pub pair: Mutex<PairStep>,
    pair_since: Mutex<Option<Instant>>,
    pair_tried: Mutex<HashSet<String>>,
    pending: Mutex<Option<PendingPair>>,
    connecting: Mutex<HashSet<String>>,
    screens: Mutex<HashMap<String, (u32, u32)>>,
    monitors: Mutex<HashMap<String, Vec<Mon>>>,
    pub my_screen: Mutex<(u32, u32)>,
    pub my_monitors: Mutex<Vec<Mon>>,
    focus: Mutex<InputFocus>,
    sharing: AtomicBool,
    stopping: AtomicBool,
    capture_ready: AtomicBool,
    injector_ready: AtomicBool,
    input_enabled: AtomicBool,
    pub last_clip: Mutex<Option<ClipInfo>>,
    toasts: Mutex<Vec<String>>,
    pub log: Mutex<Vec<String>>,
    pub input_tx: Mutex<Option<Sender<InputCmd>>>,
    pub inject_tx: Mutex<Option<Sender<Msg>>>,
    /// Peers listening to audio from this computer.
    pub listeners: Mutex<HashSet<String>>,
    pub audio_tx: Mutex<Option<Sender<Vec<u8>>>>,
    /// Current audio source and the time the last chunk arrived.
    pub audio_from: Mutex<Option<(String, Instant)>>,
    /// Peers currently receiving audio from this computer.
    pub audio_to: Mutex<Vec<String>>,
    /// Latest remote pointer position, normalized to the local desktop.
    #[cfg(target_os = "linux")]
    pub injected_pos: Mutex<Option<(f32, f32)>>,
    pub clip_tx: Mutex<Option<Sender<ClipCmd>>>,
    pub input_status: Mutex<String>,
    pub input_ok: AtomicBool,
    mdns: Mutex<Option<mdns_sd::ServiceDaemon>>,
}

fn now_hms() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!(
        "{:02}:{:02}:{:02}",
        (secs / 3600) % 24,
        (secs / 60) % 60,
        secs % 60
    )
}

impl Core {
    pub fn new(cfg: Config) -> Arc<Core> {
        let clipboard_cache = dirs::cache_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("limi")
            .join("area-de-transferencia");
        Self::with_clipboard_cache(cfg, clipboard_cache)
    }

    pub(crate) fn with_clipboard_cache(cfg: Config, clipboard_cache: PathBuf) -> Arc<Core> {
        let my_id = cfg.id();
        let sharing = AtomicBool::new(!cfg.settings.paused);
        let input_enabled = AtomicBool::new(cfg.settings.input);
        Arc::new(Core {
            cfg: Mutex::new(cfg),
            storage: storage::Storage::start(),
            clipboard_cache,
            my_id,
            port: Mutex::new(0),
            sessions: Mutex::new(HashMap::new()),
            discovered: Mutex::new(HashMap::new()),
            pair: Mutex::new(PairStep::Idle),
            pair_since: Mutex::new(None),
            pair_tried: Mutex::new(HashSet::new()),
            pending: Mutex::new(None),
            connecting: Mutex::new(HashSet::new()),
            screens: Mutex::new(HashMap::new()),
            monitors: Mutex::new(HashMap::new()),
            my_screen: Mutex::new((1920, 1080)),
            my_monitors: Mutex::new(vec![[0, 0, 1920, 1080]]),
            focus: Mutex::new(InputFocus::Local),
            sharing,
            stopping: AtomicBool::new(false),
            capture_ready: AtomicBool::new(false),
            injector_ready: AtomicBool::new(false),
            input_enabled,
            last_clip: Mutex::new(None),
            toasts: Mutex::new(vec![]),
            log: Mutex::new(vec![]),
            input_tx: Mutex::new(None),
            inject_tx: Mutex::new(None),
            listeners: Mutex::new(HashSet::new()),
            audio_tx: Mutex::new(None),
            audio_from: Mutex::new(None),
            audio_to: Mutex::new(vec![]),
            #[cfg(target_os = "linux")]
            injected_pos: Mutex::new(None),
            clip_tx: Mutex::new(None),
            input_status: Mutex::new(String::new()),
            input_ok: AtomicBool::new(false),
            mdns: Mutex::new(None),
        })
    }

    pub fn note(&self, text: impl Into<String>) {
        let text = text.into();
        eprintln!("[limi] {text}");
        let mut log = self.log.lock().unwrap();
        log.push(format!("{} {text}", now_hms()));
        let n = log.len();
        if n > 300 {
            log.drain(..n - 300);
        }
    }

    pub fn toast(&self, text: impl Into<String>) {
        let text = text.into();
        self.note(text.clone());
        self.toasts.lock().unwrap().push(text);
    }

    pub fn take_toasts(&self) -> Vec<String> {
        std::mem::take(&mut *self.toasts.lock().unwrap())
    }

    pub fn my_name(&self) -> String {
        self.cfg.lock().unwrap().name.clone()
    }

    pub fn settings(&self) -> crate::config::Settings {
        self.cfg.lock().unwrap().settings.clone()
    }

    pub fn update_settings(&self, f: impl FnOnce(&mut crate::config::Settings)) {
        let mut c = self.cfg.lock().unwrap();
        let readiness = self.input_ready();
        f(&mut c.settings);
        self.sharing.store(!c.settings.paused, Ordering::Relaxed);
        self.input_enabled
            .store(c.settings.input, Ordering::Relaxed);
        self.storage.submit(&c);
        drop(c);
        if readiness != self.input_ready() {
            self.broadcast_input_ready();
        }
        if !self.input_ready() {
            self.stop_sharing_input();
        }
    }

    #[cfg(target_os = "linux")]
    pub fn close_session(&self, id: &str) {
        if let Some(session) = self.sessions.lock().unwrap().get(id) {
            session.writer.shutdown();
        }
    }

    pub fn peers(&self) -> Vec<PeerView> {
        let cfg = self.cfg.lock().unwrap();
        let sessions = self.sessions.lock().unwrap();
        let screens = self.screens.lock().unwrap();
        cfg.peers
            .iter()
            .map(|p| PeerView {
                id: p.id.clone(),
                name: p.name.clone(),
                connected: sessions.contains_key(&p.id),
                screen: screens.get(&p.id).copied(),
                placement: p.placement,
                input_ready: sessions
                    .get(&p.id)
                    .is_some_and(|s| s.input_ready.load(Ordering::Relaxed)),
            })
            .collect()
    }

    pub fn connected_ids(&self) -> Vec<String> {
        self.sessions.lock().unwrap().keys().cloned().collect()
    }

    pub fn peer_name(&self, id: &str) -> String {
        self.cfg
            .lock()
            .unwrap()
            .peer(id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "the other computer".into())
    }

    #[cfg(target_os = "linux")]
    pub fn screen_of(&self, id: &str) -> Option<(u32, u32)> {
        self.screens.lock().unwrap().get(id).copied()
    }

    pub fn send(&self, id: &str, msg: &Msg) -> bool {
        let s = self.sessions.lock().unwrap().get(id).cloned();
        match s {
            Some(s) => match s.writer.send(msg) {
                Ok(()) => true,
                Err(e) => {
                    self.note(format!("Could not send to {}: {e}", s.name));
                    s.writer.shutdown();
                    false
                }
            },
            None => false,
        }
    }

    pub fn broadcast(&self, msg: &Msg) -> usize {
        let ids = self.connected_ids();
        ids.iter()
            .filter(|id| {
                !matches!(msg, Msg::ClipText { .. } | Msg::ClipImage { .. })
                    || self.peer_clipboard(id)
            })
            .filter(|id| self.send(id, msg))
            .count()
    }

    pub fn rename(&self, name: String) {
        let mut config = self.cfg.lock().unwrap();
        if config.name != name {
            config.name = name;
            self.storage.submit(&config);
            drop(config);
            self.advertise();
        }
    }

    pub fn peer_clipboard(&self, id: &str) -> bool {
        let config = self.cfg.lock().unwrap();
        config
            .settings
            .clipboard_peers
            .get(id)
            .copied()
            .unwrap_or(config.settings.clipboard)
    }

    pub fn set_peer_clipboard(&self, id: &str, on: bool) {
        self.update_settings(|s| {
            s.clipboard_peers.insert(id.to_owned(), on);
        });
    }

    pub fn peer_audio(&self, id: &str) -> bool {
        if !crate::audio::supported() {
            return false;
        }
        let config = self.cfg.lock().unwrap();
        config.settings.audio_listen
            && config
                .settings
                .audio_peer
                .as_deref()
                .is_none_or(|peer| peer == id)
    }

    pub fn set_peer_audio(&self, id: &str, on: bool) {
        self.update_settings(|s| {
            s.audio_listen = on;
            s.audio_peer = on.then(|| id.to_owned());
        });
        self.announce_audio();
    }

    pub fn set_audio_listen(&self, on: bool) {
        self.update_settings(|s| {
            s.audio_listen = on;
            s.audio_peer = None;
        });
        self.announce_audio();
    }

    fn announce_audio(&self) {
        for id in self.connected_ids() {
            self.send(
                &id,
                &Msg::AudioListen {
                    on: self.peer_audio(&id),
                },
            );
        }
        *self.audio_from.lock().unwrap() = None;
    }

    /// Connected peers listening to audio from this computer.
    pub fn audio_targets(&self) -> Vec<String> {
        let sessions = self.sessions.lock().unwrap();
        self.listeners
            .lock()
            .unwrap()
            .iter()
            .filter(|id| sessions.contains_key(*id))
            .cloned()
            .collect()
    }

    #[cfg(target_os = "linux")]
    pub fn send_audio(&self, id: &str, chunk: &[u8]) -> bool {
        let s = self.sessions.lock().unwrap().get(id).cloned();
        match s {
            Some(s) => s.writer.send_audio(chunk).is_ok(),
            None => false,
        }
    }

    pub fn screen_msg(&self) -> Msg {
        let monitors = self.my_monitors.lock().unwrap().clone();
        let (w, h) = bbox(&monitors);
        Msg::Screen { w, h, monitors }
    }

    pub fn broadcast_screen(&self) {
        let m = self.screen_msg();
        self.broadcast(&m);
    }

    pub fn set_my_screen(&self, w: u32, h: u32) {
        self.set_my_monitors(vec![[0, 0, w as i32, h as i32]]);
    }

    /// Update local monitors and the bounding rectangle that contains them.
    pub fn set_my_monitors(&self, mons: Vec<Mon>) {
        let mons = normalize(mons);
        let (w, h) = bbox(&mons);
        let changed = {
            let mut s = self.my_monitors.lock().unwrap();
            let c = *s != mons;
            *s = mons;
            *self.my_screen.lock().unwrap() = (w, h);
            c
        };
        if changed {
            self.broadcast_screen();
        }
    }

    #[cfg(target_os = "linux")]
    pub fn monitors_of(&self, id: &str) -> Vec<Mon> {
        let m = self
            .monitors
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .unwrap_or_default();
        if m.is_empty() {
            self.screen_of(id)
                .map(|(w, h)| vec![[0, 0, w as i32, h as i32]])
                .unwrap_or_default()
        } else {
            m
        }
    }

    pub fn set_placement(&self, id: &str, placement: Placement) {
        let revision = {
            let mut config = self.cfg.lock().unwrap();
            let Some(peer) = config.peers.iter_mut().find(|peer| peer.id == id) else {
                return;
            };
            if peer.placement == Some(placement) {
                return;
            }
            let millis = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_millis() as u64);
            let revision = millis.max(peer.placement_revision.saturating_add(1));
            peer.placement = Some(placement);
            peer.placement_revision = revision;
            self.storage.submit(&config);
            revision
        };
        self.send(
            id,
            &Msg::Arrange {
                side: placement.edge.opposite(),
                offset: placement.offset,
                revision,
            },
        );
    }

    pub fn forget(&self, id: &str) {
        {
            let mut cfg = self.cfg.lock().unwrap();
            cfg.peers.retain(|p| p.id != id);
            cfg.settings.clipboard_peers.remove(id);
            if cfg.settings.audio_peer.as_deref() == Some(id) {
                cfg.settings.audio_peer = None;
                cfg.settings.audio_listen = false;
            }
            self.storage.submit(&cfg);
        }
        let session = self.sessions.lock().unwrap().get(id).cloned();
        if let Some(s) = session {
            let _ = s.writer.send_confirm(&Msg::Bye);
            s.writer.shutdown();
        }
    }
}

/// Move the origin to the top-left of the layout and discard monitors without an area.
pub fn normalize(mons: Vec<Mon>) -> Vec<Mon> {
    let mons: Vec<Mon> = mons
        .into_iter()
        .filter(|m| m[2] > 0 && m[3] > 0)
        .take(16)
        .collect();
    let (Some(x0), Some(y0)) = (
        mons.iter().map(|m| m[0]).min(),
        mons.iter().map(|m| m[1]).min(),
    ) else {
        return vec![];
    };
    mons.into_iter()
        .map(|m| [m[0].saturating_sub(x0), m[1].saturating_sub(y0), m[2], m[3]])
        .collect()
}

pub fn bbox(mons: &[Mon]) -> (u32, u32) {
    let w = mons
        .iter()
        .map(|m| m[0].saturating_add(m[2]))
        .max()
        .unwrap_or(1920);
    let h = mons
        .iter()
        .map(|m| m[1].saturating_add(m[3]))
        .max()
        .unwrap_or(1080);
    (w.max(100) as u32, h.max(100) as u32)
}
