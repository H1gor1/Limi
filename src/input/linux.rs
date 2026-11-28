//! Capture Linux input through /dev/input on Wayland or X11. Crossing a configured edge
//! routes mouse and keyboard events to the other computer, where /dev/uinput replays them.
//!
//! Wayland lacks a global pointer position API for clients. While a peer is in the screen
//! layout, the backend grabs the physical mouse (EVIOCGRAB) and replays events through
//! a virtual absolute pointer so it can track the position.

use super::{
    geometry::{entry, step},
    CORNER_PX, PUSH_PX, PUSH_WINDOW,
};
use crate::config::{Edge, Mon, PassMode, Settings};
use crate::core::{Core, InputCmd, PeerView};
use crate::proto::Msg;
use crossbeam_channel::{Receiver, Sender};
use evdev::uinput::VirtualDevice;
use evdev::{
    AbsInfo, AbsoluteAxisCode, AttributeSet, InputEvent, KeyCode, RelativeAxisCode, UinputAbsSetup,
};
use std::collections::HashSet;
use std::ffi::CString;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
const SYN_REPORT: u16 = 0;
const REL_X: u16 = 0;
const REL_Y: u16 = 1;
const REL_HWHEEL: u16 = 6;
const REL_WHEEL: u16 = 8;
const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
const BTN_TASK: u16 = 0x117;
const BTN_TOUCH: u16 = 0x14a;
const BTN_TOOL_FINGER: u16 = 0x145;
const BTN_TOOL_DOUBLETAP: u16 = 0x14d;
const BTN_TOOL_TRIPLETAP: u16 = 0x14e;
const KEY_LEFTCTRL: u16 = 29;
const KEY_RIGHTCTRL: u16 = 97;
const KEY_LEFTALT: u16 = 56;
const KEY_RIGHTALT: u16 = 100;
const KEY_F12: u16 = 88;
const KEY_A: u16 = 30;

pub const ABS_MAX: i32 = 65535;
pub const VIRTUAL_NAME: &str = "Limi virtual";

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Mouse,
    Keyboard,
    Touchpad,
}

struct Dev {
    path: PathBuf,
    dev: evdev::Device,
    kind: Kind,
    grabbed: bool,
    // Accumulate until SYN.
    dx: i32,
    dy: i32,
    wheel: i32,
    hwheel: i32,
    // Timestamp of this device's previous mouse motion report.
    last_motion: Option<SystemTime>,
    // touchpad
    res_x: f64,
    res_y: f64,
    tx: Option<i32>,
    ty: Option<i32>,
    last_tx: Option<i32>,
    last_ty: Option<i32>,
    fingers: u8,
    touching: bool,
    touch_start: Option<Instant>,
    touch_moved: f64,
    scroll_acc: f64,
}

impl Drop for Dev {
    fn drop(&mut self) {
        if self.grabbed {
            let _ = self.dev.ungrab();
        }
    }
}

#[derive(Default)]
enum Focus {
    #[default]
    Local,
    Remote(Remote),
}

impl Focus {
    fn remote(&self) -> Option<&Remote> {
        match self {
            Self::Local => None,
            Self::Remote(remote) => Some(remote),
        }
    }
}

#[derive(Clone, Debug)]
struct Remote {
    id: String,
    /// Edge of the local screen where the other computer is placed.
    edge: Edge,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    mons: Vec<Mon>,
}

struct Engine {
    core: Arc<Core>,
    devs: Vec<Dev>,
    pointer: Option<VirtualDevice>,
    x: f64,
    y: f64,
    focus: Focus,
    monitors: Vec<Mon>,
    bounds: (f64, f64),
    local_buttons: HashSet<u16>,
    push_amt: f64,
    push_edge: Option<Edge>,
    push_last: Instant,
    ctrl: u8,
    alt: u8,
    sent_keys: HashSet<u16>,
    want_mouse_grab: bool,
    last_scan: Instant,
    last_perm: Instant,
    /// Refresh settings and devices every 300 ms to avoid locking on each pointer event.
    s: Settings,
    peers: Vec<PeerView>,
    out_tx: Sender<(String, Msg)>,
    /// Remember ignored devices to avoid opening them on each scan.
    skipped: HashSet<PathBuf>,
}

fn classify(dev: &evdev::Device) -> Option<Kind> {
    let name = dev.name().unwrap_or("");
    if name.starts_with(VIRTUAL_NAME) {
        return None;
    }
    let keys = dev.supported_keys();
    let rel = dev.supported_relative_axes();
    let abs = dev.supported_absolute_axes();
    let has_rel_xy = rel
        .map(|r| r.contains(RelativeAxisCode(REL_X)) && r.contains(RelativeAxisCode(REL_Y)))
        .unwrap_or(false);
    let has_btn_left = keys.map(|k| k.contains(KeyCode(BTN_LEFT))).unwrap_or(false);
    if has_rel_xy && has_btn_left {
        return Some(Kind::Mouse);
    }
    let finger = keys
        .map(|k| k.contains(KeyCode(BTN_TOOL_FINGER)))
        .unwrap_or(false);
    let has_abs_xy = abs
        .map(|a| a.contains(AbsoluteAxisCode(ABS_X)) && a.contains(AbsoluteAxisCode(ABS_Y)))
        .unwrap_or(false);
    if finger && has_abs_xy {
        return Some(Kind::Touchpad);
    }
    if keys
        .map(|k| k.contains(KeyCode(KEY_A)) && k.contains(KeyCode(KEY_F12)))
        .unwrap_or(false)
    {
        return Some(Kind::Keyboard);
    }
    None
}

/// Milliseconds between two mouse reports, bounded for the first report and clock changes.
fn report_interval_ms(previous: Option<SystemTime>, at: SystemTime) -> f64 {
    previous
        .and_then(|previous| at.duration_since(previous).ok())
        .map_or(25.0, |dt| dt.as_secs_f64() * 1000.0)
        .clamp(0.5, 25.0)
}

/// Pointer gain from counts per millisecond, which accounts for different polling rates.
fn mouse_gain(speed: f32, dx: i32, dy: i32, dt_ms: f64) -> f64 {
    let speed = f64::from(speed.clamp(0.2, 4.0));
    let v = f64::from(dx).hypot(f64::from(dy)) / dt_ms;
    speed * (0.8 + 0.35 * v.min(6.0))
}

fn open_dev(path: PathBuf) -> Option<Dev> {
    let dev = evdev::Device::open(&path).ok()?;
    let kind = classify(&dev)?;
    dev.set_nonblocking(true).ok()?;
    let (mut res_x, mut res_y) = (10.0, 10.0);
    if kind == Kind::Touchpad {
        if let Ok(st) = dev.get_abs_state() {
            let ax = st[ABS_X as usize];
            let ay = st[ABS_Y as usize];
            res_x = if ax.resolution > 0 {
                ax.resolution as f64
            } else {
                ((ax.maximum - ax.minimum) as f64 / 100.0).max(1.0)
            };
            res_y = if ay.resolution > 0 {
                ay.resolution as f64
            } else {
                ((ay.maximum - ay.minimum) as f64 / 70.0).max(1.0)
            };
        }
    }
    Some(Dev {
        path,
        dev,
        kind,
        grabbed: false,
        dx: 0,
        dy: 0,
        wheel: 0,
        hwheel: 0,
        last_motion: None,
        res_x,
        res_y,
        tx: None,
        ty: None,
        last_tx: None,
        last_ty: None,
        fingers: 0,
        touching: false,
        touch_start: None,
        touch_moved: 0.0,
        scroll_acc: 0.0,
    })
}

fn make_pointer() -> std::io::Result<VirtualDevice> {
    let mut keys = AttributeSet::<KeyCode>::new();
    for code in BTN_LEFT..=BTN_TASK {
        keys.insert(KeyCode(code));
    }
    let mut rel = AttributeSet::<RelativeAxisCode>::new();
    rel.insert(RelativeAxisCode(REL_WHEEL));
    rel.insert(RelativeAxisCode(REL_HWHEEL));
    let info = AbsInfo::new(0, 0, ABS_MAX, 0, 0, 0);
    VirtualDevice::builder()?
        .name("Limi virtual pointer")
        .with_keys(&keys)?
        .with_relative_axes(&rel)?
        .with_absolute_axis(&UinputAbsSetup::new(AbsoluteAxisCode(ABS_X), info))?
        .with_absolute_axis(&UinputAbsSetup::new(AbsoluteAxisCode(ABS_Y), info))?
        .build()
}

fn make_keyboard() -> std::io::Result<VirtualDevice> {
    let mut keys = AttributeSet::<KeyCode>::new();
    for code in 1..0x100u16 {
        keys.insert(KeyCode(code));
    }
    VirtualDevice::builder()?
        .name("Limi virtual keyboard")
        .with_keys(&keys)?
        .build()
}

/// Check whether the session can read input devices and write to /dev/uinput.
pub(super) struct Linux;

impl super::InputBackend for Linux {
    fn start(core: Arc<Core>) -> Vec<std::thread::JoinHandle<()>> {
        start(core)
    }
    fn permission_report() -> (bool, String) {
        permission_report()
    }
    fn grant_permissions() -> String {
        grant_permissions()
    }
}

/// Check permissions without creating an evdev descriptor. Closing a descriptor
/// can wait in the kernel and stall the capture loop.
fn can_access(path: &Path, mode: libc::c_int) -> bool {
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe { libc::access(path.as_ptr(), mode) == 0 }
}

/// Count `event*` nodes in `dir` and how many of them this user can read.
fn readable_event_nodes(dir: &Path) -> (usize, usize) {
    let mut readable = 0;
    let mut total = 0;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with("event") {
                total += 1;
                if can_access(&e.path(), libc::R_OK) {
                    readable += 1;
                }
            }
        }
    }
    (readable, total)
}

fn permission_report() -> (bool, String) {
    let uinput = can_access(Path::new("/dev/uinput"), libc::W_OK);
    let (readable, total) = readable_event_nodes(Path::new("/dev/input"));
    let ok = uinput && readable > 0;
    let msg = if ok {
        "Input access granted. You can share the mouse and keyboard.".to_string()
    } else if total == 0 {
        "No input devices found in /dev/input.".to_string()
    } else {
        let mut parts = vec![];
        if readable == 0 {
            parts.push("read the mouse and keyboard (input group)");
        }
        if !uinput {
            parts.push("create virtual mouse and keyboard devices (/dev/uinput)");
        }
        format!(
            "Permission required to {}. Clipboard and file sharing remain available.",
            parts.join(" and ")
        )
    };
    (ok, msg)
}

fn grant_permissions() -> String {
    let uid = unsafe { libc::getuid() }.to_string();
    let script = r#"
set -eu
printf '%s\n' 'SUBSYSTEM=="misc", KERNEL=="uinput", TAG+="uaccess", OPTIONS+="static_node=uinput"' 'SUBSYSTEM=="input", KERNEL=="event*", TAG+="uaccess"' > /etc/udev/rules.d/60-limi.rules
printf '%s\n' uinput > /etc/modules-load.d/limi.conf
modprobe uinput
udevadm control --reload-rules
udevadm trigger --subsystem-match=misc --sysname-match=uinput
udevadm trigger --subsystem-match=input
udevadm settle
if command -v setfacl >/dev/null; then
    setfacl -m "u:$1:rw" /dev/uinput
    setfacl -m "u:$1:r" /dev/input/event*
fi
"#;
    match std::process::Command::new("pkexec")
        .args(["/bin/sh", "-c", script, "limi-permissions", &uid])
        .status()
    {
        Ok(status) if status.success() => {
            "Permissions updated. Limi will check for input devices.".into()
        }
        Ok(_) => "Authorization was canceled or failed. Check your Linux permissions.".into(),
        Err(error) => format!("Could not request authorization: {error}"),
    }
}

fn start(core: Arc<Core>) -> Vec<std::thread::JoinHandle<()>> {
    let (tx, rx) = crossbeam_channel::unbounded::<InputCmd>();
    *core.input_tx.lock().unwrap() = Some(tx);
    // Replay incoming input on a dedicated thread.
    let (itx, irx) = crossbeam_channel::bounded::<Msg>(256);
    *core.inject_tx.lock().unwrap() = Some(itx);
    let injector = {
        let core = core.clone();
        std::thread::spawn(move || Injector::new(core).run(irx))
    };
    // Send input on a dedicated thread so network delays cannot stall the local pointer.
    let (otx, orx) = crossbeam_channel::bounded::<(String, Msg)>(128);
    let sender = {
        let core = core.clone();
        std::thread::spawn(move || super::sender_loop(core, orx))
    };
    let capture = std::thread::spawn(move || {
        let (ok, msg) = permission_report();
        *core.input_status.lock().unwrap() = msg;
        let pointer = make_pointer()
            .map_err(|e| core.note(format!("Could not create the virtual pointer: {e}")))
            .ok();
        core.report_capture(ok && pointer.is_some());
        if pointer.is_some() {
            core.note("Mouse and keyboard capture started");
        }
        let (w, h) = *core.my_screen.lock().unwrap();
        let monitors = core.my_monitors.lock().unwrap().clone();
        let s = core.settings();
        let peers = core.peers();
        let mut eng = Engine {
            core,
            devs: vec![],
            pointer,
            x: w as f64 / 2.0,
            y: h as f64 / 2.0,
            focus: Focus::Local,
            monitors,
            bounds: (f64::from(w), f64::from(h)),
            local_buttons: HashSet::new(),
            push_amt: 0.0,
            push_edge: None,
            push_last: Instant::now(),
            ctrl: 0,
            alt: 0,
            sent_keys: HashSet::new(),
            want_mouse_grab: false,
            last_scan: Instant::now() - Duration::from_secs(10),
            last_perm: Instant::now(),
            s,
            peers,
            out_tx: otx,
            skipped: HashSet::new(),
        };
        eng.run(rx);
    });
    vec![capture, injector, sender]
}

/// Replay input from the computer that currently controls this one.
struct Injector {
    core: Arc<Core>,
    pointer: Option<VirtualDevice>,
    keyboard: Option<VirtualDevice>,
    injected: HashSet<u16>,
    last_try: Instant,
}

impl Injector {
    fn new(core: Arc<Core>) -> Injector {
        Injector {
            core,
            pointer: None,
            keyboard: None,
            injected: HashSet::new(),
            last_try: Instant::now() - Duration::from_secs(10),
        }
    }

    fn ensure(&mut self) {
        if (self.pointer.is_some() && self.keyboard.is_some())
            || self.last_try.elapsed() < Duration::from_secs(2)
        {
            return;
        }
        self.last_try = Instant::now();
        if self.pointer.is_none() {
            self.pointer = make_pointer().ok();
        }
        if self.keyboard.is_none() {
            self.keyboard = make_keyboard().ok();
        }
        let ready = self.pointer.is_some() && self.keyboard.is_some();
        self.core.report_injector(ready);
    }

    fn run(mut self, rx: Receiver<Msg>) {
        self.ensure();
        while !self.core.stopping() {
            let first = match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(msg) => msg,
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    self.ensure();
                    continue;
                }
                Err(_) => break,
            };
            self.ensure();
            let mut batch = vec![first];
            while let Ok(m) = rx.try_recv() {
                batch.push(m);
            }
            let mut batch = batch.into_iter().peekable();
            while let Some(m) = batch.next() {
                if matches!(m, Msg::Move { .. }) && matches!(batch.peek(), Some(Msg::Move { .. })) {
                    continue;
                }
                self.inject(m);
            }
        }
    }

    fn inject(&mut self, msg: Msg) {
        if !matches!(msg, Msg::Leave) && !self.core.input_ready() {
            self.inject(Msg::Leave);
            return;
        }
        match msg {
            Msg::Enter { x, y } | Msg::Move { x, y } => {
                let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
                *self.core.injected_pos.lock().unwrap() = Some((x, y));
                if let Some(p) = self.pointer.as_mut() {
                    let ax = (x as f64 * ABS_MAX as f64) as i32;
                    let ay = (y as f64 * ABS_MAX as f64) as i32;
                    let _ = p.emit(&[
                        InputEvent::new(EV_ABS, ABS_X, ax),
                        InputEvent::new(EV_ABS, ABS_Y, ay),
                    ]);
                }
            }
            Msg::Button { button, down } => {
                if (BTN_LEFT..=BTN_TASK).contains(&button) {
                    if let Some(p) = self.pointer.as_mut() {
                        let _ = p.emit(&[InputEvent::new(EV_KEY, button, down as i32)]);
                    }
                    if down {
                        self.injected.insert(button);
                    } else {
                        self.injected.remove(&button);
                    }
                }
            }
            Msg::Scroll { dx, dy } => {
                if let Some(p) = self.pointer.as_mut() {
                    let mut evs = vec![];
                    if dy != 0 {
                        evs.push(InputEvent::new(EV_REL, REL_WHEEL, dy.clamp(-20, 20)));
                    }
                    if dx != 0 {
                        evs.push(InputEvent::new(EV_REL, REL_HWHEEL, dx.clamp(-20, 20)));
                    }
                    let _ = p.emit(&evs);
                }
            }
            Msg::Key { code, down } => {
                if code > 0 && code < 0x100 {
                    if let Some(k) = self.keyboard.as_mut() {
                        let _ = k.emit(&[InputEvent::new(EV_KEY, code, down as i32)]);
                    }
                    if down {
                        self.injected.insert(code);
                    } else {
                        self.injected.remove(&code);
                    }
                }
            }
            Msg::Leave => {
                for code in std::mem::take(&mut self.injected) {
                    let dev = if code >= BTN_LEFT {
                        self.pointer.as_mut()
                    } else {
                        self.keyboard.as_mut()
                    };
                    if let Some(d) = dev {
                        let _ = d.emit(&[InputEvent::new(EV_KEY, code, 0)]);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Drop for Injector {
    fn drop(&mut self) {
        self.inject(Msg::Leave);
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.release_local_buttons();
    }
}

impl Engine {
    fn screen(&self) -> (f64, f64) {
        self.bounds
    }

    /// Retry while running because the user can grant permission during the session.
    fn retry_permissions(&mut self) {
        let (ok, msg) = permission_report();
        let was_ready = self.core.input_ok.load(Ordering::Relaxed);
        *self.core.input_status.lock().unwrap() = msg;
        if self.pointer.is_none() {
            if let Ok(p) = make_pointer() {
                self.pointer = Some(p);
                self.core.note("Virtual pointer created");
            }
        }
        self.core.report_capture(ok && self.pointer.is_some());
        if ok && !was_ready && self.core.input_ok.load(Ordering::Relaxed) {
            self.core.toast("Mouse and keyboard permissions granted");
            self.skipped.clear();
            self.last_scan = Instant::now() - Duration::from_secs(10);
        }
    }

    fn rescan(&mut self) {
        self.last_scan = Instant::now();
        self.devs.retain(|d| d.path.exists());
        self.skipped.retain(|p| p.exists());
        let known: HashSet<PathBuf> = self
            .devs
            .iter()
            .map(|d| d.path.clone())
            .chain(self.skipped.iter().cloned())
            .collect();
        if let Ok(rd) = std::fs::read_dir("/dev/input") {
            for e in rd.flatten() {
                let p = e.path();
                if !p
                    .file_name()
                    .map(|n| n.to_string_lossy().starts_with("event"))
                    .unwrap_or(false)
                    || known.contains(&p)
                {
                    continue;
                }
                match open_dev(p.clone()) {
                    Some(d) => {
                        self.core.note(format!(
                            "Input device: {} ({:?})",
                            d.dev.name().unwrap_or("?"),
                            d.kind
                        ));
                        self.devs.push(d);
                    }
                    None => {
                        // Retry permission denials and skip devices that failed for other reasons.
                        if self.core.input_ok.load(Ordering::SeqCst) {
                            self.skipped.insert(p);
                        }
                    }
                }
            }
        }
    }

    fn enabled(&self) -> bool {
        self.core.input_ready() && self.pointer.is_some()
    }

    fn out(&self, id: &str, m: Msg) -> bool {
        let motion = matches!(m, Msg::Move { .. });
        match self.out_tx.try_send((id.to_string(), m)) {
            Ok(()) => true,
            Err(_) if motion => false,
            Err(_) => {
                self.core.close_session(id);
                false
            }
        }
    }

    /// Grab the physical mouse only when a connected computer is in the layout.
    fn update_grabs(&mut self) {
        let mouse = self.enabled()
            && self.peers.iter().any(|p| {
                p.connected && p.input_ready && p.placement.is_some() && p.screen.is_some()
            });
        if mouse && !self.want_mouse_grab {
            // The current position is unknown. Move the pointer to the center in this case.
            let (w, h) = self.screen();
            self.x = w / 2.0;
            self.y = h / 2.0;
            self.emit_abs();
        }
        if self.want_mouse_grab && !mouse {
            self.release_local_buttons();
        }
        self.want_mouse_grab = mouse;
        let remote = self.focus.remote().is_some();
        for d in self.devs.iter_mut() {
            let want = match d.kind {
                Kind::Mouse => mouse,
                Kind::Keyboard | Kind::Touchpad => remote,
            };
            if want != d.grabbed {
                let r = if want { d.dev.grab() } else { d.dev.ungrab() };
                if r.is_ok() {
                    d.grabbed = want;
                }
            }
        }
    }

    fn release_local_buttons(&mut self) {
        if let Some(pointer) = self.pointer.as_mut() {
            let releases: Vec<_> = self
                .local_buttons
                .drain()
                .map(|code| InputEvent::new(EV_KEY, code, 0))
                .collect();
            if !releases.is_empty() {
                let _ = pointer.emit(&releases);
            }
        }
    }

    fn emit_abs(&mut self) {
        let (w, h) = self.screen();
        let ax = ((self.x / (w - 1.0)).clamp(0.0, 1.0) * ABS_MAX as f64) as i32;
        let ay = ((self.y / (h - 1.0)).clamp(0.0, 1.0) * ABS_MAX as f64) as i32;
        if let Some(p) = self.pointer.as_mut() {
            let _ = p.emit(&[
                InputEvent::new(EV_ABS, ABS_X, ax),
                InputEvent::new(EV_ABS, ABS_Y, ay),
            ]);
        }
    }

    fn run(&mut self, rx: Receiver<InputCmd>) {
        let mut last_grab_check = Instant::now() - Duration::from_secs(5);
        let mut fds = Vec::new();
        let mut events = Vec::new();
        let mut dead = Vec::new();
        loop {
            // Permissions and devices can change during the session.
            if self.last_perm.elapsed() > Duration::from_secs(2) {
                self.last_perm = Instant::now();
                self.retry_permissions();
            }
            if self.last_scan.elapsed() > Duration::from_secs(3) {
                self.rescan();
            }
            if last_grab_check.elapsed() > Duration::from_millis(300) {
                last_grab_check = Instant::now();
                self.s = self.core.settings();
                self.peers = self.core.peers();
                self.monitors = self.core.my_monitors.lock().unwrap().clone();
                let (w, h) = crate::core::bbox(&self.monitors);
                self.bounds = (f64::from(w), f64::from(h));
                if self.focus.remote().is_some_and(|remote| {
                    !self.enabled()
                        || !self
                            .peers
                            .iter()
                            .any(|peer| peer.id == remote.id && peer.connected && peer.input_ready)
                }) {
                    self.go_home(true);
                }
                self.update_grabs();
            }
            while let Ok(cmd) = rx.try_recv() {
                if matches!(cmd, InputCmd::Stop) {
                    self.go_home(true);
                    return;
                }
                self.command(cmd);
            }
            // Wait up to 8 ms for an event from any device.
            fds.clear();
            fds.extend(self.devs.iter().map(|dev| libc::pollfd {
                fd: dev.dev.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            }));
            if fds.is_empty() {
                std::thread::sleep(Duration::from_millis(8));
                continue;
            }
            let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 8) };
            if n <= 0 {
                continue;
            }
            for (i, fd) in fds.iter().enumerate() {
                if fd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                    dead.push(i);
                    continue;
                }
                if fd.revents & libc::POLLIN == 0 {
                    continue;
                }
                match self.devs[i].dev.fetch_events() {
                    Ok(items) => events.extend(items),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
                    Err(_) => {
                        dead.push(i);
                        continue;
                    }
                };
                for ev in events.drain(..) {
                    self.handle(i, ev);
                }
            }
            for i in dead.drain(..).rev() {
                self.devs.remove(i);
            }
        }
    }

    fn command(&mut self, cmd: InputCmd) {
        match cmd {
            InputCmd::TakeBack => self.go_home(true),
            InputCmd::Stop => {}
            InputCmd::PeerGone(id) => {
                if self.focus.remote().map(|r| r.id == id).unwrap_or(false) {
                    self.go_home(false);
                }
            }
        }
    }

    // Local device events.

    fn handle(&mut self, i: usize, ev: InputEvent) {
        let (t, code, value) = (ev.event_type().0, ev.code(), ev.value());
        let kind = self.devs[i].kind;
        match (kind, t) {
            (Kind::Mouse, EV_REL) => {
                let d = &mut self.devs[i];
                match code {
                    REL_X => d.dx += value,
                    REL_Y => d.dy += value,
                    REL_WHEEL => d.wheel += value,
                    REL_HWHEEL => d.hwheel += value,
                    _ => {} // Handle scrolling through standard wheel events.
                }
            }
            (Kind::Mouse, EV_KEY) | (Kind::Touchpad, EV_KEY)
                if (BTN_LEFT..=BTN_TASK).contains(&code) =>
            {
                if kind == Kind::Touchpad && self.focus.remote().is_none() {
                    return; // The desktop handles the local touchpad.
                }
                self.button(code, value != 0, self.devs[i].grabbed);
            }
            (Kind::Mouse, EV_SYN) if code == SYN_REPORT => {
                let d = &mut self.devs[i];
                let (dx, dy, wh, hw) = (d.dx, d.dy, d.wheel, d.hwheel);
                d.dx = 0;
                d.dy = 0;
                d.wheel = 0;
                d.hwheel = 0;
                let grabbed = d.grabbed;
                if dx != 0 || dy != 0 {
                    // Use the kernel report time so a backlog read in one batch keeps its speed.
                    let at = ev.timestamp();
                    let dt = report_interval_ms(d.last_motion.replace(at), at);
                    let g = mouse_gain(self.s.mouse_speed, dx, dy, dt);
                    self.motion(dx as f64 * g, dy as f64 * g, grabbed);
                }
                if wh != 0 || hw != 0 {
                    self.scroll(hw, wh, grabbed);
                }
            }
            (Kind::Keyboard, EV_KEY) => self.key(code, value),
            (Kind::Touchpad, _) => self.touchpad(i, t, code, value),
            _ => {}
        }
    }

    fn key(&mut self, code: u16, value: i32) {
        let down = value != 0;
        if value != 2 {
            match code {
                KEY_LEFTCTRL | KEY_RIGHTCTRL => {
                    self.ctrl = if down {
                        self.ctrl.saturating_add(1)
                    } else {
                        self.ctrl.saturating_sub(1)
                    }
                }
                KEY_LEFTALT | KEY_RIGHTALT => {
                    self.alt = if down {
                        self.alt.saturating_add(1)
                    } else {
                        self.alt.saturating_sub(1)
                    }
                }
                _ => {}
            }
        }
        if code == KEY_F12 && value == 1 && self.ctrl > 0 && self.alt > 0 {
            self.go_home(true);
            self.core.reclaim_incoming();
            return;
        }
        if self.focus.remote().is_none() {
            return;
        }
        if value == 2 {
            return; // The remote computer handles key repeat.
        }
        let id = self.focus.remote().unwrap().id.clone();
        if down {
            self.sent_keys.insert(code);
        } else {
            self.sent_keys.remove(&code);
        }
        self.out(&id, Msg::Key { code, down });
    }

    fn button(&mut self, code: u16, down: bool, grabbed: bool) {
        if let Some(r) = self.focus.remote() {
            let id = r.id.clone();
            if down {
                self.sent_keys.insert(code);
            } else {
                self.sent_keys.remove(&code);
            }
            self.out(&id, Msg::Button { button: code, down });
        } else if grabbed {
            if let Some(p) = self.pointer.as_mut() {
                if down {
                    self.local_buttons.insert(code);
                } else {
                    self.local_buttons.remove(&code);
                }
                let _ = p.emit(&[InputEvent::new(EV_KEY, code, down as i32)]);
            }
        }
    }

    fn scroll(&mut self, dx: i32, dy: i32, grabbed: bool) {
        if let Some(r) = self.focus.remote() {
            let id = r.id.clone();
            self.out(&id, Msg::Scroll { dx, dy });
        } else if grabbed {
            if let Some(p) = self.pointer.as_mut() {
                let mut evs = vec![];
                if dy != 0 {
                    evs.push(InputEvent::new(EV_REL, REL_WHEEL, dy));
                }
                if dx != 0 {
                    evs.push(InputEvent::new(EV_REL, REL_HWHEEL, dx));
                }
                let _ = p.emit(&evs);
            }
        }
    }

    fn touchpad(&mut self, i: usize, t: u16, code: u16, value: i32) {
        let remote = self.focus.remote().is_some();
        let d = &mut self.devs[i];
        match (t, code) {
            (EV_ABS, ABS_X) => d.tx = Some(value),
            (EV_ABS, ABS_Y) => d.ty = Some(value),
            (EV_KEY, BTN_TOUCH) => {
                d.touching = value != 0;
                d.last_tx = None;
                d.last_ty = None;
                if d.touching {
                    d.touch_start = Some(Instant::now());
                    d.touch_moved = 0.0;
                } else {
                    // Treat a quick tap as a click only during remote control.
                    let quick = d
                        .touch_start
                        .map(|s| s.elapsed() < Duration::from_millis(180))
                        .unwrap_or(false);
                    let fingers = d.fingers.max(1);
                    let moved = d.touch_moved;
                    if remote && quick && moved < 2.0 {
                        let btn = if fingers >= 2 { BTN_RIGHT } else { BTN_LEFT };
                        self.button(btn, true, false);
                        self.button(btn, false, false);
                    }
                }
            }
            (EV_KEY, BTN_TOOL_FINGER) if value != 0 => d.fingers = 1,
            (EV_KEY, BTN_TOOL_DOUBLETAP) if value != 0 => d.fingers = 2,
            (EV_KEY, BTN_TOOL_TRIPLETAP) if value != 0 => d.fingers = 3,
            (EV_SYN, _) => {
                if !d.touching {
                    return;
                }
                let (Some(x), Some(y)) = (d.tx, d.ty) else {
                    return;
                };
                let (lx, ly) = (d.last_tx, d.last_ty);
                d.last_tx = Some(x);
                d.last_ty = Some(y);
                let (Some(lx), Some(ly)) = (lx, ly) else {
                    return;
                };
                // Approximate touchpad motion at four pixels per millimeter.
                let mx = (x - lx) as f64 / d.res_x * 4.0;
                let my = (y - ly) as f64 / d.res_y * 4.0;
                d.touch_moved += (mx * mx + my * my).sqrt();
                if d.fingers >= 2 {
                    if remote {
                        d.scroll_acc += my;
                        let steps = (d.scroll_acc / 15.0).trunc();
                        if steps != 0.0 {
                            d.scroll_acc -= steps * 15.0;
                            // Natural scrolling moves the page down when fingers move up.
                            self.scroll(0, steps as i32, false);
                        }
                    }
                    return;
                }
                let speed = self.s.mouse_speed.clamp(0.2, 4.0) as f64;
                let v = (mx * mx + my * my).sqrt();
                let g = speed * (1.0 + v.min(30.0) / 15.0);
                // The touchpad moves the local pointer directly. Track the estimated position.
                self.motion(mx * g, my * g, false);
            }
            _ => {}
        }
    }

    /// Move in pixels. `emit` indicates the motion came from a grabbed mouse.
    fn motion(&mut self, mx: f64, my: f64, emit: bool) {
        if self.focus.remote().is_some() {
            self.remote_motion(mx, my);
            return;
        }
        if let Some((fx, fy)) = self.core.injected_pos.lock().unwrap().take() {
            // Continue from the position where the remote computer left the pointer.
            let (w, h) = self.screen();
            self.x = fx as f64 * (w - 1.0);
            self.y = fy as f64 * (h - 1.0);
        }
        let ((x, y), pressed) = step(&self.monitors, self.x, self.y, self.x + mx, self.y + my);
        self.x = x;
        self.y = y;
        if emit {
            self.emit_abs();
        }
        match pressed {
            Some((edge, amount, along, len)) => {
                if let Some(id) = self.should_cross(edge, amount, along, len, false) {
                    self.cross(id, edge);
                }
            }
            None => {
                if self.push_last.elapsed() > PUSH_WINDOW {
                    self.push_amt = 0.0;
                }
            }
        }
    }

    /// Decide whether to switch screens based on mode, corner protection, and Ctrl state.
    /// `along` is the position along the current edge of length `len`.
    fn should_cross(
        &mut self,
        edge: Edge,
        amount: f64,
        along: f64,
        len: f64,
        returning: bool,
    ) -> Option<String> {
        let s = self.s.clone();
        if !self.enabled() {
            return None;
        }
        if s.corners && (along < CORNER_PX || along > len - 1.0 - CORNER_PX) {
            return None;
        }
        let target = if returning {
            self.focus.remote().map(|r| r.id.clone())
        } else {
            self.peers
                .iter()
                .find(|p| {
                    p.connected
                        && p.input_ready
                        && p.screen.is_some()
                        && p.placement.map(|pl| pl.edge) == Some(edge)
                })
                .map(|p| p.id.clone())
        }?;
        match s.mode {
            PassMode::Touch => Some(target),
            PassMode::Ctrl if !returning => (self.ctrl > 0).then_some(target),
            PassMode::Ctrl => Some(target),
            PassMode::Push => {
                if self.push_edge != Some(edge) || self.push_last.elapsed() > PUSH_WINDOW {
                    self.push_amt = 0.0;
                }
                self.push_edge = Some(edge);
                self.push_last = Instant::now();
                self.push_amt += amount;
                (self.push_amt >= PUSH_PX).then_some(target)
            }
        }
    }

    fn cross(&mut self, id: String, edge: Edge) {
        if !self.local_buttons.is_empty() {
            return;
        }
        let rmons = self.core.monitors_of(&id);
        if rmons.is_empty() {
            return;
        }
        let (rw, rh) = crate::core::bbox(&rmons);
        let (rw, rh) = (rw as f64, rh as f64);
        let (w, h) = self.screen();
        let frac = match edge {
            Edge::Left | Edge::Right => self.y / (h - 1.0),
            _ => self.x / (w - 1.0),
        };
        let (rx, ry) = entry(&rmons, edge.opposite(), frac, rw, rh);
        self.push_amt = 0.0;
        self.push_edge = None;
        if !self.core.begin_control(&id) {
            return;
        }
        let ok = self.out(
            &id,
            Msg::Enter {
                x: (rx / (rw - 1.0)) as f32,
                y: (ry / (rh - 1.0)) as f32,
            },
        );
        if !ok {
            self.core.finish_control(&id);
            return;
        }
        self.focus = Focus::Remote(Remote {
            id: id.clone(),
            edge,
            x: rx,
            y: ry,
            w: rw,
            h: rh,
            mons: rmons,
        });
        self.core.note(format!(
            "Mouse and keyboard are controlling {}",
            self.core.peer_name(&id)
        ));
        self.update_grabs();
        if self.devs.iter().any(|device| !device.grabbed) {
            self.go_home(true);
            self.core.toast("Linux could not grant access to an input device. Close other sharing apps and try again.");
        }
    }

    fn remote_motion(&mut self, mx: f64, my: f64) {
        let Focus::Remote(r) = &mut self.focus else {
            return;
        };
        let ((x, y), pressed) = step(&r.mons, r.x, r.y, r.x + mx, r.y + my);
        r.x = x;
        r.y = y;
        // The edge of the remote screen that borders this screen.
        let back = r.edge.opposite();
        let (fx, fy, id) = (
            (r.x / (r.w - 1.0)) as f32,
            (r.y / (r.h - 1.0)) as f32,
            r.id.clone(),
        );
        self.out(&id, Msg::Move { x: fx, y: fy });
        if let Some((edge, amount, along, len)) = pressed {
            if edge == back && self.should_cross(back, amount, along, len, true).is_some() {
                self.go_home(true);
            }
        }
    }

    /// Return mouse and keyboard control to this computer.
    fn go_home(&mut self, tell: bool) {
        let Focus::Remote(r) = std::mem::take(&mut self.focus) else {
            return;
        };
        if tell {
            for code in std::mem::take(&mut self.sent_keys) {
                if code >= BTN_LEFT {
                    self.out(
                        &r.id,
                        Msg::Button {
                            button: code,
                            down: false,
                        },
                    );
                } else {
                    self.out(&r.id, Msg::Key { code, down: false });
                }
            }
            self.out(&r.id, Msg::Leave);
        }
        self.sent_keys.clear();
        let (w, h) = self.screen();
        let frac = match r.edge {
            Edge::Left | Edge::Right => r.y / (r.h - 1.0),
            _ => r.x / (r.w - 1.0),
        };
        let (x, y) = entry(&self.monitors, r.edge, frac, w, h);
        // Move one pixel inward to avoid switching back immediately.
        let (x, y) = match r.edge {
            Edge::Left => (x + 1.0, y),
            Edge::Right => (x - 1.0, y),
            Edge::Top => (x, y + 1.0),
            Edge::Bottom => (x, y - 1.0),
        };
        self.x = x;
        self.y = y;
        self.push_amt = 0.0;
        self.push_edge = None;
        self.emit_abs();
        self.core.finish_control(&r.id);
        self.core.note(format!(
            "Mouse and keyboard control returned from {}",
            self.core.peer_name(&r.id)
        ));
        self.update_grabs();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn permission_probe_never_opens_device_nodes() {
        let dir = tempfile::tempdir().unwrap();
        // Opening a FIFO for reading blocks until a writer appears, so an open-based probe hangs.
        let fifo = CString::new(dir.path().join("event0").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        std::fs::write(dir.path().join("event1"), b"").unwrap();
        std::fs::write(dir.path().join("mouse0"), b"").unwrap();
        let locked = dir.path().join("event2");
        std::fs::write(&locked, b"").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

        let path = dir.path().to_path_buf();
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send(readable_event_nodes(&path));
        });
        let (readable, total) = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the permission probe opened a device node");
        assert_eq!(total, 3);
        // Root bypasses file modes, so the locked node is readable there.
        let root = unsafe { libc::getuid() } == 0;
        assert_eq!(readable, if root { 3 } else { 2 });
    }

    #[test]
    fn backlog_keeps_the_speed_of_its_reports() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let mut previous = Some(start);
        // A 1000 Hz mouse reports 3 counts every millisecond. After a stall, the loop reads
        // these reports in one batch, but their kernel timestamps remain 1 ms apart.
        for n in 1..=20 {
            let at = start + Duration::from_millis(n);
            let dt = report_interval_ms(previous, at);
            previous = Some(at);
            assert_eq!(dt, 1.0);
            assert_eq!(mouse_gain(1.0, 3, 0, dt), mouse_gain(1.0, 3, 0, 1.0));
        }
        // Measuring time at processing would have treated the batch as near-instant reports.
        assert!(mouse_gain(1.0, 3, 0, 0.5) > mouse_gain(1.0, 3, 0, 1.0));
    }

    #[test]
    fn report_interval_is_bounded() {
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        assert_eq!(report_interval_ms(None, at), 25.0);
        assert_eq!(report_interval_ms(Some(at), at), 0.5);
        assert_eq!(
            report_interval_ms(Some(at), at + Duration::from_secs(3)),
            25.0
        );
        // A wall-clock step backwards behaves like the first report.
        assert_eq!(
            report_interval_ms(Some(at + Duration::from_secs(1)), at),
            25.0
        );
    }

    #[test]
    fn mouse_gain_matches_the_previous_curve() {
        assert!((mouse_gain(1.0, 0, 0, 1.0) - 0.8).abs() < 1e-9);
        assert!((mouse_gain(1.0, 3, 4, 1.0) - (0.8 + 0.35 * 5.0)).abs() < 1e-9);
        assert!((mouse_gain(1.0, 300, 0, 1.0) - (0.8 + 0.35 * 6.0)).abs() < 1e-9);
        assert!((mouse_gain(10.0, 0, 0, 1.0) - 4.0 * 0.8).abs() < 1e-9);
    }
}
