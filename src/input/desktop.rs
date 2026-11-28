//! Route desktop input between peers. Each native driver owns its OS hooks and event loop.

#[cfg(target_os = "macos")]
use super::macos as platform;
#[cfg(target_os = "windows")]
use super::windows as platform;
use super::{
    geometry::{entry, step},
    InputBackend, CORNER_PX, PUSH_PX, PUSH_WINDOW,
};
use crate::{
    config::{Edge, Mon, PassMode, Settings},
    core::{bbox, normalize, Core, InputCmd, PeerView},
    proto::Msg,
};
use crossbeam_channel::{bounded, unbounded, Receiver, Sender};
use std::{
    collections::HashSet,
    sync::Arc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const REFRESH: Duration = Duration::from_millis(250);
const LOOP_DELAY: Duration = Duration::from_millis(4);

pub(super) enum Event {
    Motion { x: f64, y: f64, dx: f64, dy: f64 },
    Key { code: u16, down: bool },
    Button { code: u16, down: bool },
    Scroll { dx: i32, dy: i32 },
}

pub(super) trait Native: Sized {
    fn open() -> Result<Self, String>;
    /// Dispatch pending native events. The handler returns true to consume an event locally.
    fn pump(&mut self, emit: &mut dyn FnMut(Event) -> bool) -> Result<(), String>;
    fn position(&self) -> Option<(f64, f64)>;
    fn warp(&mut self, x: f64, y: f64) -> bool;
    fn key(&mut self, code: u16, down: bool) -> bool;
    fn button(&mut self, code: u16, down: bool) -> bool;
    fn scroll(&mut self, dx: i32, dy: i32) -> bool;
}

pub(super) struct Desktop;

impl InputBackend for Desktop {
    fn start(core: Arc<Core>) -> Vec<JoinHandle<()>> {
        let (command_tx, command_rx) = unbounded();
        let (inject_tx, inject_rx) = bounded(256);
        let (out_tx, out_rx) = bounded(128);
        *core.input_tx.lock().unwrap() = Some(command_tx);
        *core.inject_tx.lock().unwrap() = Some(inject_tx);
        let sender = {
            let core = Arc::clone(&core);
            thread::spawn(move || super::sender_loop(core, out_rx))
        };
        let desktop = thread::spawn(move || run(core, out_tx, command_rx, inject_rx));
        vec![sender, desktop]
    }

    fn permission_report() -> (bool, String) {
        platform::permission_report()
    }

    fn grant_permissions() -> String {
        platform::grant_permissions()
    }
}

pub(super) fn monitors() -> Vec<Mon> {
    let mut monitors = platform::monitors();
    monitors.retain(|m| m[2] > 0 && m[3] > 0);
    monitors.truncate(16);
    monitors
}

struct Layout {
    monitors: Vec<Mon>,
    origin: (f64, f64),
    size: (f64, f64),
}

impl Layout {
    fn new(raw: Vec<Mon>) -> Self {
        let x = raw.iter().map(|m| m[0]).min().unwrap_or(0);
        let y = raw.iter().map(|m| m[1]).min().unwrap_or(0);
        let monitors = normalize(raw);
        let (w, h) = bbox(&monitors);
        Self {
            monitors,
            origin: (f64::from(x), f64::from(y)),
            size: (f64::from(w) - 1.0, f64::from(h) - 1.0),
        }
    }

    fn normalized(&self, (x, y): (f64, f64)) -> (f32, f32) {
        (
            (x / self.size.0).clamp(0.0, 1.0) as f32,
            (y / self.size.1).clamp(0.0, 1.0) as f32,
        )
    }

    fn fraction(&self, edge: Edge, position: (f64, f64)) -> f64 {
        match edge {
            Edge::Left | Edge::Right => position.1 / self.size.1,
            Edge::Top | Edge::Bottom => position.0 / self.size.0,
        }
    }

    fn entry(&self, edge: Edge, fraction: f64) -> (f64, f64) {
        entry(
            &self.monitors,
            edge,
            fraction,
            self.size.0 + 1.0,
            self.size.1 + 1.0,
        )
    }

    fn position(&self, (x, y): (f64, f64)) -> (f64, f64) {
        (x - self.origin.0, y - self.origin.1)
    }

    fn warp(&self, driver: &mut impl Native, (x, y): (f64, f64)) {
        driver.warp(x + self.origin.0, y + self.origin.1);
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Switch {
    Key(u16),
    Button(u16),
}

impl Switch {
    fn message(self, down: bool) -> Msg {
        match self {
            Self::Key(code) => Msg::Key { code, down },
            Self::Button(button) => Msg::Button { button, down },
        }
    }

    fn inject(self, driver: &mut impl Native, down: bool) -> bool {
        match self {
            Self::Key(code) => driver.key(code, down),
            Self::Button(code) => driver.button(code, down),
        }
    }
}

#[derive(Default)]
struct Replay {
    held: HashSet<Switch>,
    active: bool,
}

impl Replay {
    fn handle(&mut self, msg: Msg, driver: &mut impl Native, layout: &Layout) {
        match msg {
            Msg::Leave => self.release(driver),
            Msg::Enter { x, y } | Msg::Move { x, y } if x.is_finite() && y.is_finite() => {
                if matches!(msg, Msg::Enter { .. }) {
                    self.release(driver);
                    self.active = true;
                }
                if self.active {
                    let nx = f64::from(x.clamp(0.0, 1.0)) * layout.size.0;
                    let ny = f64::from(y.clamp(0.0, 1.0)) * layout.size.1;
                    let old = driver
                        .position()
                        .map(|p| layout.position(p))
                        .unwrap_or((nx, ny));
                    let (pos, _) = step(&layout.monitors, old.0, old.1, nx, ny);
                    layout.warp(driver, pos);
                }
            }
            Msg::Key { code, down } if self.active && (1..0x100).contains(&code) => {
                self.change(driver, Switch::Key(code), down);
            }
            Msg::Button { button, down } if self.active && (0x110..=0x117).contains(&button) => {
                self.change(driver, Switch::Button(button), down);
            }
            Msg::Scroll { dx, dy } if self.active => {
                driver.scroll(dx.clamp(-20, 20), dy.clamp(-20, 20));
            }
            _ => {}
        }
    }

    fn change(&mut self, driver: &mut impl Native, switch: Switch, down: bool) {
        if down != self.held.contains(&switch) && switch.inject(driver, down) {
            if down {
                self.held.insert(switch);
            } else {
                self.held.remove(&switch);
            }
        }
    }

    fn release(&mut self, driver: &mut impl Native) {
        for switch in self.held.drain() {
            switch.inject(driver, false);
        }
        self.active = false;
    }
}

struct Remote {
    id: String,
    edge: Edge,
    position: (f64, f64),
    layout: Layout,
    held: HashSet<Switch>,
}

struct Capture {
    core: Arc<Core>,
    out: Sender<(String, Msg)>,
    layout: Layout,
    settings: Settings,
    peers: Vec<PeerView>,
    position: (f64, f64),
    remote: Option<Remote>,
    pressure: Option<(Edge, f64, Instant)>,
    physical: HashSet<Switch>,
    local: HashSet<Switch>,
    swallowed: HashSet<Switch>,
    warp: Option<(f64, f64)>,
    reclaim: bool,
}

impl Capture {
    fn new(core: Arc<Core>, out: Sender<(String, Msg)>) -> Self {
        let settings = core.settings();
        Self {
            core,
            out,
            settings,
            layout: Layout::new(vec![]),
            peers: vec![],
            position: (0.0, 0.0),
            remote: None,
            pressure: None,
            physical: HashSet::new(),
            local: HashSet::new(),
            swallowed: HashSet::new(),
            warp: None,
            reclaim: false,
        }
    }

    fn refresh(&mut self, driver: &impl Native) {
        self.settings = self.core.settings();
        self.peers = self.core.peers();
        let raw = monitors();
        if !raw.is_empty() && self.settings.screen_w == 0 && self.settings.screen_h == 0 {
            self.core.set_my_monitors(raw.clone());
        }
        self.layout = Layout::new(raw);
        if self.remote.is_none() {
            if let Some(position) = driver.position() {
                self.position = self.layout.position(position);
            }
        }
    }

    fn send(&self, id: &str, msg: Msg) -> bool {
        let motion = matches!(msg, Msg::Move { .. });
        let queued = self.out.try_send((id.to_owned(), msg)).is_ok();
        if !queued && !motion {
            self.core.close_session(id);
        }
        queued || motion
    }

    fn leave(&mut self, tell: bool) {
        let Some(remote) = self.remote.take() else {
            return;
        };
        for switch in remote.held {
            self.swallowed.insert(switch);
        }
        if tell {
            self.send(&remote.id, Msg::Leave);
        }
        self.core.finish_control(&remote.id);
        let fraction = remote.layout.fraction(remote.edge, remote.position);
        let (x, y) = self.layout.entry(remote.edge, fraction);
        let position = match remote.edge {
            Edge::Left => (x + 1.0, y),
            Edge::Right => (x - 1.0, y),
            Edge::Top => (x, y + 1.0),
            Edge::Bottom => (x, y - 1.0),
        };
        self.position = position;
        self.warp = Some(position);
        self.pressure = None;
    }

    fn modifiers(&self, left: u16, right: u16) -> bool {
        self.physical.contains(&Switch::Key(left)) || self.physical.contains(&Switch::Key(right))
    }

    fn switch(&mut self, switch: Switch, down: bool) -> bool {
        let changed = if down {
            self.physical.insert(switch)
        } else {
            self.physical.remove(&switch)
        };
        if switch == Switch::Key(88)
            && down
            && changed
            && self.modifiers(29, 97)
            && self.modifiers(56, 100)
            && self.core.input_focus().is_some()
        {
            self.leave(true);
            self.reclaim = true;
            self.swallowed.insert(switch);
            return true;
        }
        if self.swallowed.contains(&switch) {
            if !down {
                self.swallowed.remove(&switch);
            }
            return true;
        }
        if self.remote.is_none() || self.local.contains(&switch) || (!down && !changed) {
            if down {
                self.local.insert(switch);
            } else {
                self.local.remove(&switch);
            }
            return false;
        }
        let remote = self.remote.as_mut().unwrap();
        if changed {
            if down {
                remote.held.insert(switch);
            } else {
                remote.held.remove(&switch);
            }
            let id = remote.id.clone();
            if !self.send(&id, switch.message(down)) {
                self.leave(false);
            }
        }
        true
    }

    fn can_cross(&mut self, edge: Edge, amount: f64, along: f64, len: f64, back: bool) -> bool {
        if self.settings.corners && (along < CORNER_PX || along > len - 1.0 - CORNER_PX) {
            return false;
        }
        match self.settings.mode {
            PassMode::Touch => true,
            PassMode::Ctrl => back || self.modifiers(29, 97),
            PassMode::Push => {
                let (previous, pressure, last) =
                    self.pressure.unwrap_or((edge, 0.0, Instant::now()));
                let pressure = amount
                    + if previous == edge && last.elapsed() <= PUSH_WINDOW {
                        pressure
                    } else {
                        0.0
                    };
                self.pressure = Some((edge, pressure, Instant::now()));
                pressure >= PUSH_PX
            }
        }
    }

    fn motion(&mut self, x: f64, y: f64, dx: f64, dy: f64) -> bool {
        if ![x, y, dx, dy].iter().all(|value| value.is_finite()) {
            return false;
        }
        if let Some(remote) = &mut self.remote {
            let (x, y) = remote.position;
            let speed = f64::from(self.settings.mouse_speed.clamp(0.2, 4.0));
            let (position, hit) = step(
                &remote.layout.monitors,
                x,
                y,
                x + dx * speed,
                y + dy * speed,
            );
            remote.position = position;
            let (x, y) = remote.layout.normalized(position);
            let (id, back) = (remote.id.clone(), remote.edge.opposite());
            self.send(&id, Msg::Move { x, y });
            if let Some((edge, amount, along, len)) = hit {
                if edge == back && self.can_cross(edge, amount, along, len, true) {
                    self.leave(true);
                }
            }
            return true;
        }
        if self.warp.is_some() {
            return true;
        }
        let previous = self.position;
        let position = self.layout.position((x, y));
        self.position = position;
        if self.layout.monitors.is_empty()
            || !self.core.input_ready()
            || self
                .local
                .iter()
                .any(|key| matches!(key, Switch::Button(_)))
        {
            return false;
        }
        // Native movement can be clipped at an outer edge. Use the supplied delta
        // to measure pressure while keeping the native desktop position in sync.
        let (next, hit) = step(
            &self.layout.monitors,
            previous.0,
            previous.1,
            previous.0 + dx,
            previous.1 + dy,
        );
        let Some((edge, amount, along, len)) = hit else {
            return false;
        };
        let target = self
            .peers
            .iter()
            .find(|peer| {
                peer.connected
                    && peer.input_ready
                    && peer.screen.is_some()
                    && peer
                        .placement
                        .is_some_and(|placement| placement.edge == edge)
            })
            .map(|peer| peer.id.clone());
        let Some(id) = target else { return false };
        if !self.can_cross(edge, amount, along, len, false) {
            return false;
        }
        let layout = Layout::new(self.core.monitors_of(&id));
        if layout.monitors.is_empty() || !self.core.begin_control(&id) {
            return false;
        }
        let fraction = self.layout.fraction(edge, next);
        let position = layout.entry(edge.opposite(), fraction);
        let (x, y) = layout.normalized(position);
        if !self.send(&id, Msg::Enter { x, y }) {
            self.core.finish_control(&id);
            return false;
        }
        self.pressure = None;
        self.remote = Some(Remote {
            id,
            edge,
            position,
            layout,
            held: HashSet::new(),
        });
        true
    }

    fn handle(&mut self, event: Event) -> bool {
        if self.remote.is_some() && !self.core.input_ready() {
            self.leave(true);
        }
        match event {
            Event::Motion { x, y, dx, dy } => self.motion(x, y, dx, dy),
            Event::Key { code, down } => self.switch(Switch::Key(code), down),
            Event::Button { code, down } => self.switch(Switch::Button(code), down),
            Event::Scroll { dx, dy } => {
                let Some(remote) = &self.remote else {
                    return false;
                };
                let id = remote.id.clone();
                if !self.send(&id, Msg::Scroll { dx, dy }) {
                    self.leave(false);
                }
                true
            }
        }
    }
}

fn run(
    core: Arc<Core>,
    out: Sender<(String, Msg)>,
    commands: Receiver<InputCmd>,
    incoming: Receiver<Msg>,
) {
    let mut capture = Capture::new(Arc::clone(&core), out);
    let mut replay = Replay::default();
    let mut driver: Option<platform::Driver> = None;
    let mut next_refresh = Instant::now();
    let mut next_open = next_refresh;
    while !core.stopping() {
        for command in commands.try_iter() {
            match command {
                InputCmd::TakeBack => capture.leave(true),
                InputCmd::PeerGone(id) => {
                    if capture
                        .remote
                        .as_ref()
                        .is_some_and(|remote| remote.id == id)
                    {
                        capture.leave(false);
                    }
                }
                InputCmd::Stop => break,
            }
        }
        if driver.is_none() && Instant::now() >= next_open {
            match platform::Driver::open() {
                Ok(native) => {
                    capture.refresh(&native);
                    let (_, message) = platform::permission_report();
                    *core.input_status.lock().unwrap() = message;
                    driver = Some(native);
                    core.report_capture(true);
                    core.report_injector(true);
                }
                Err(error) => *core.input_status.lock().unwrap() = error,
            }
            next_open = Instant::now() + Duration::from_secs(2);
        }
        if let Some(native) = &mut driver {
            if Instant::now() >= next_refresh {
                capture.refresh(native);
                next_refresh = Instant::now() + REFRESH;
            }
            for message in incoming.try_iter().take(256) {
                replay.handle(message, native, &capture.layout);
            }
            if let Some(position) = capture.warp.take() {
                capture.layout.warp(native, position);
            }
            let pumped = native.pump(&mut |event| capture.handle(event));
            if let Some(position) = capture.warp.take() {
                capture.layout.warp(native, position);
            }
            if std::mem::take(&mut capture.reclaim) {
                core.reclaim_incoming();
            }
            if let Err(error) = pumped {
                capture.leave(true);
                replay.release(native);
                driver = None;
                core.report_capture(false);
                core.report_injector(false);
                *core.input_status.lock().unwrap() = error;
                capture.physical.clear();
                capture.local.clear();
                capture.swallowed.clear();
                capture.warp = None;
            }
        } else {
            for _ in incoming.try_iter().take(256) {}
        }
        thread::sleep(LOOP_DELAY);
    }
    capture.leave(true);
    if let Some(native) = &mut driver {
        replay.release(native);
    }
}
