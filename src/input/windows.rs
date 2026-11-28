//! Win32 low-level hooks and tagged input injection on the desktop worker.

use std::cell::{Cell, RefCell};
use std::io;
use std::mem::size_of;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::null_mut;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::desktop::{Event, Native};
use crate::config::Mon;

const INPUT_TAG: usize = 0x4c49_4d49;
const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
const BTN_MIDDLE: u16 = 0x112;
const BTN_SIDE: u16 = 0x113;
const BTN_EXTRA: u16 = 0x114;
const BTN_FORWARD: u16 = 0x115;
const BTN_BACK: u16 = 0x116;

pub(super) struct Driver {
    _keyboard: Hook,
    _mouse: Hook,
    _dpi: ThreadDpi,
    monitors: Vec<Mon>,
    last_monitor_check: Instant,
    mouse: MouseState,
    repeat: Option<(u16, Instant)>,
    repeat_delay: Duration,
    repeat_interval: Duration,
}

#[derive(Default)]
struct MouseState {
    wheel: [i32; 2],
    edge: Option<EdgePressure>,
    pinned: bool,
    pending_pin: Option<POINT>,
}

struct EdgePressure {
    at: (i32, i32),
    delta: (f64, f64),
}

struct HookContext<'a> {
    emit: &'a mut dyn FnMut(Event) -> bool,
    monitors: &'a [Mon],
    mouse: &'a mut MouseState,
    panicked: bool,
}

thread_local! {
    static ACTIVE_HOOKS: Cell<*const ()> = const { Cell::new(std::ptr::null()) };
}

struct HookScope;

impl Drop for HookScope {
    fn drop(&mut self) {
        ACTIVE_HOOKS.set(std::ptr::null());
    }
}

impl Native for Driver {
    fn open() -> Result<Self, String> {
        let dpi = ThreadDpi::new()?;
        if physical_position().is_none() {
            return Err(last_error("Read the Windows cursor position"));
        }
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        if module.is_null() {
            return Err(last_error("Find the Limi executable module"));
        }
        let keyboard = Hook::new(WH_KEYBOARD_LL, Some(keyboard_hook), module, "keyboard")?;
        let mouse = Hook::new(WH_MOUSE_LL, Some(mouse_hook), module, "mouse")?;
        let (repeat_delay, repeat_interval) = keyboard_repeat();

        Ok(Self {
            _keyboard: keyboard,
            _mouse: mouse,
            _dpi: dpi,
            monitors: enumerate_monitors(),
            last_monitor_check: Instant::now(),
            mouse: MouseState::default(),
            repeat: None,
            repeat_delay,
            repeat_interval,
        })
    }

    fn pump(&mut self, emit: &mut dyn FnMut(Event) -> bool) -> Result<(), String> {
        if self.last_monitor_check.elapsed() >= Duration::from_secs(1) {
            self.monitors = enumerate_monitors();
            self.last_monitor_check = Instant::now();
        }
        let context = RefCell::new(HookContext {
            emit,
            monitors: &self.monitors,
            mouse: &mut self.mouse,
            panicked: false,
        });
        // Low-level hooks run on their installing thread while it services Win32 messages.
        // The guard clears the borrowed context before it can go out of scope.
        ACTIVE_HOOKS.set((&context as *const RefCell<HookContext<'_>>).cast());
        let _scope = HookScope;
        if let Some((code, deadline)) = self.repeat {
            let now = Instant::now();
            if now >= deadline {
                self.repeat = send_key(code, true).then_some((code, now + self.repeat_interval));
            }
        }
        let mut msg = MSG::default();
        for _ in 0..64 {
            let posted = unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0;
            let pin = context.borrow_mut().mouse.pending_pin.take();
            if let Some(pin) = pin {
                // SendInput may dispatch a hook. Keep the context installed and unborrowed.
                if move_pointer(f64::from(pin.x), f64::from(pin.y)) {
                    context.borrow_mut().mouse.pinned = true;
                }
            }
            if context.borrow().panicked {
                return Err("The Windows input callback failed.".into());
            }
            if !posted {
                break;
            }
            if msg.message == WM_QUIT {
                return Err("The Windows input message loop was stopped.".into());
            }
            unsafe { DispatchMessageW(&msg) };
        }
        Ok(())
    }

    fn position(&self) -> Option<(f64, f64)> {
        physical_position().map(|point| (f64::from(point.x), f64::from(point.y)))
    }

    fn warp(&mut self, x: f64, y: f64) -> bool {
        self.mouse.edge = None;
        self.mouse.pinned = false;
        self.mouse.pending_pin = None;
        move_pointer(x, y)
    }

    fn key(&mut self, code: u16, down: bool) -> bool {
        if !down && self.repeat.is_some_and(|(key, _)| key == code) {
            self.repeat = None;
        }
        let sent = send_key(code, down);
        // Peers send held-key transitions. Schedule repeat for typing and navigation keys.
        if sent && down && repeatable_key(code) {
            self.repeat = Some((code, Instant::now() + self.repeat_delay));
        }
        sent
    }

    fn button(&mut self, code: u16, down: bool) -> bool {
        let (press, release, data) = match code {
            BTN_LEFT => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
            BTN_RIGHT => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
            BTN_MIDDLE => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
            BTN_SIDE | BTN_BACK => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, u32::from(XBUTTON1)),
            BTN_EXTRA | BTN_FORWARD => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, u32::from(XBUTTON2)),
            _ => return false,
        };
        send_inputs(&[mouse_input(if down { press } else { release }, data, 0, 0)])
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> bool {
        let mut events = [INPUT::default(); 2];
        let mut count = 0;
        for (steps, flag) in [(dx, MOUSEEVENTF_HWHEEL), (dy, MOUSEEVENTF_WHEEL)] {
            if steps != 0 {
                let data = steps.saturating_mul(WHEEL_DELTA as i32) as u32;
                events[count] = mouse_input(flag, data, 0, 0);
                count += 1;
            }
        }
        send_inputs(&events[..count])
    }
}

fn with_hooks(handle: impl FnOnce(&mut HookContext<'_>) -> bool) -> bool {
    ACTIVE_HOOKS.with(|active| {
        let context = active.get().cast::<RefCell<HookContext<'_>>>();
        // The pointer is valid only during pump and lives on this thread.
        let Some(context) = (unsafe { context.as_ref() }) else {
            return false;
        };
        // A Win32 call can reenter a hook. Let that event through if the callback is busy.
        let Ok(mut context) = context.try_borrow_mut() else {
            return false;
        };
        if context.panicked {
            return false;
        }
        match catch_unwind(AssertUnwindSafe(|| handle(&mut context))) {
            Ok(block) => block,
            Err(_) => {
                context.panicked = true;
                false
            }
        }
    })
}

unsafe extern "system" fn keyboard_hook(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let key = unsafe { &*(data as *const KBDLLHOOKSTRUCT) };
        if (key.flags & LLKHF_INJECTED == 0 || key.dwExtraInfo != INPUT_TAG)
            && captured_key(key).is_some_and(|code| {
                with_hooks(|context| {
                    (context.emit)(Event::Key {
                        code,
                        down: key.flags & LLKHF_UP == 0,
                    })
                })
            })
        {
            return 1;
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, msg, data) }
}

unsafe extern "system" fn mouse_hook(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let mouse = unsafe { &*(data as *const MSLLHOOKSTRUCT) };
        if (mouse.flags & LLMHF_INJECTED == 0 || mouse.dwExtraInfo != INPUT_TAG)
            && with_hooks(|context| context.mouse_event(msg as u32, mouse))
        {
            return 1;
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, msg, data) }
}

impl HookContext<'_> {
    fn mouse_event(&mut self, message: u32, mouse: &MSLLHOOKSTRUCT) -> bool {
        let high_word = (mouse.mouseData >> 16) as u16;
        match message {
            WM_MOUSEMOVE => self.motion(mouse.pt, mouse.flags & LLMHF_INJECTED == 0),
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let axis = usize::from(message == WM_MOUSEWHEEL);
                let steps = scroll_steps(&mut self.mouse.wheel[axis], high_word as i16);
                let (dx, dy) = if axis == 0 { (steps, 0) } else { (0, steps) };
                // Even a fractional wheel tick must ask whether local delivery is allowed.
                let block = (self.emit)(Event::Scroll { dx, dy });
                if !block {
                    self.mouse.wheel[axis] = 0;
                }
                block
            }
            _ => button_event(message, high_word)
                .is_some_and(|(code, down)| (self.emit)(Event::Button { code, down })),
        }
    }

    fn motion(&mut self, proposed: POINT, physical: bool) -> bool {
        let current = physical_position().unwrap_or(proposed);
        // The hook point is the proposed position. Derive each delta from the actual
        // cursor, which stays at the anchor when Windows discards a suppressed move.
        let check_edge = physical && !self.mouse.pinned;
        let (dx, dy) = self
            .mouse
            .delta(self.monitors, current, proposed, check_edge);
        let block = (self.emit)(Event::Motion {
            x: f64::from(proposed.x),
            y: f64::from(proposed.y),
            dx,
            dy,
        });
        if block {
            if !self.mouse.pinned && self.mouse.pending_pin.is_none() {
                // Once control leaves the desktop, give the cursor room to move in every
                // direction. The message pump applies the tagged warp outside this hook.
                self.mouse.pending_pin = monitor_at(self.monitors, current).map(|m| POINT {
                    x: m[0] + m[2] / 2,
                    y: m[1] + m[3] / 2,
                });
            }
        } else {
            self.mouse.pinned = false;
            self.mouse.pending_pin = None;
            self.mouse.wheel = [0; 2];
        }
        block
    }
}

impl MouseState {
    fn delta(
        &mut self,
        monitors: &[Mon],
        current: POINT,
        proposed: POINT,
        check_edge: bool,
    ) -> (f64, f64) {
        let dx = f64::from(proposed.x) - f64::from(current.x);
        let dy = f64::from(proposed.y) - f64::from(current.y);
        if !check_edge {
            self.edge = None;
            return (dx, dy);
        }
        let position = (proposed.x, proposed.y);
        if dx == 0.0 && dy == 0.0 {
            return self
                .edge
                .as_ref()
                .filter(|edge| edge.at == position)
                .map_or((dx, dy), |edge| edge.delta);
        }

        // Some mouse moves arrive already clipped at the last pixel. A move arriving
        // at an exposed edge and repeated proposals there indicate outward pressure.
        let step_x = dx.signum() as i32;
        let step_y = dy.signum() as i32;
        let push_x = dx != 0.0
            && monitor_at(
                monitors,
                POINT {
                    x: proposed.x.saturating_add(step_x),
                    y: proposed.y,
                },
            )
            .is_none();
        let push_y = dy != 0.0
            && monitor_at(
                monitors,
                POINT {
                    x: proposed.x,
                    y: proposed.y.saturating_add(step_y),
                },
            )
            .is_none();
        if monitor_at(monitors, proposed).is_some() && (push_x || push_y) {
            let outward_x = if push_x { dx.clamp(-8.0, 8.0) } else { 0.0 };
            let outward_y = if push_y { dy.clamp(-8.0, 8.0) } else { 0.0 };
            self.edge = Some(EdgePressure {
                at: position,
                delta: (outward_x, outward_y),
            });
            (dx + outward_x, dy + outward_y)
        } else {
            self.edge = None;
            (dx, dy)
        }
    }
}

fn scroll_steps(remainder: &mut i32, delta: i16) -> i32 {
    let total = *remainder + i32::from(delta);
    *remainder = total % WHEEL_DELTA as i32;
    total / WHEEL_DELTA as i32
}

fn button_event(message: u32, high_word: u16) -> Option<(u16, bool)> {
    Some(match message {
        WM_LBUTTONDOWN | WM_LBUTTONUP => (BTN_LEFT, message == WM_LBUTTONDOWN),
        WM_RBUTTONDOWN | WM_RBUTTONUP => (BTN_RIGHT, message == WM_RBUTTONDOWN),
        WM_MBUTTONDOWN | WM_MBUTTONUP => (BTN_MIDDLE, message == WM_MBUTTONDOWN),
        WM_XBUTTONDOWN | WM_XBUTTONUP => (
            match high_word {
                XBUTTON1 => BTN_SIDE,
                XBUTTON2 => BTN_EXTRA,
                _ => return None,
            },
            message == WM_XBUTTONDOWN,
        ),
        _ => return None,
    })
}

fn physical_position() -> Option<POINT> {
    let mut point = POINT::default();
    (unsafe { GetPhysicalCursorPos(&mut point) } != 0).then_some(point)
}

fn move_pointer(x: f64, y: f64) -> bool {
    if !x.is_finite() || !y.is_finite() {
        return false;
    }
    let (left, top, width, height) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    if width <= 0 || height <= 0 {
        return false;
    }
    send_inputs(&[mouse_input(
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        0,
        normalize_axis(x, left, width),
        normalize_axis(y, top, height),
    )])
}

fn normalize_axis(pixel: f64, origin: i32, extent: i32) -> i32 {
    let pixel =
        (i64::from(pixel.round() as i32) - i64::from(origin)).clamp(0, i64::from(extent) - 1);
    // Select the center of the addressed pixel in Win32's 16-bit coordinate space.
    (((2 * pixel + 1) * 32768) / i64::from(extent)).min(65535) as i32
}

fn mouse_input(flags: MOUSE_EVENT_FLAGS, data: u32, dx: i32, dy: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: INPUT_TAG,
            },
        },
    }
}

fn send_inputs(events: &[INPUT]) -> bool {
    let count = events.len() as u32;
    events.is_empty()
        || unsafe { SendInput(count, events.as_ptr(), size_of::<INPUT>() as i32) } == count
}

fn send_key(code: u16, down: bool) -> bool {
    key_input(code, down).is_some_and(|ki| {
        send_inputs(&[INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki },
        }])
    })
}

fn repeatable_key(code: u16) -> bool {
    matches!(
        code,
        2..=28 | 30..=41 | 43..=53 | 55 | 57 | 71..=83 | 86 | 96 | 98 | 102..=109 | 111 | 117
    )
}

fn keyboard_repeat() -> (Duration, Duration) {
    let mut delay = 1u32;
    let mut speed = 31u32;
    unsafe {
        SystemParametersInfoW(SPI_GETKEYBOARDDELAY, 0, (&mut delay as *mut u32).cast(), 0);
        SystemParametersInfoW(SPI_GETKEYBOARDSPEED, 0, (&mut speed as *mut u32).cast(), 0);
    }
    let delay = Duration::from_millis(250 * (u64::from(delay.min(3)) + 1));
    let rate = 2.5 + f64::from(speed.min(31)) * 27.5 / 31.0;
    (delay, Duration::from_secs_f64(1.0 / rate))
}

fn captured_key(key: &KBDLLHOOKSTRUCT) -> Option<u16> {
    match key.vkCode as VIRTUAL_KEY {
        VK_PAUSE | VK_CANCEL => return Some(119),
        VK_NUMLOCK => return Some(69),
        VK_SNAPSHOT => return Some(99),
        _ => {}
    }
    let scan = u16::try_from(key.scanCode).ok()?;
    let scan = if key.flags & LLKHF_EXTENDED != 0 {
        scan | 0xe000
    } else {
        scan
    };
    if (1..=0x53).contains(&scan) {
        return Some(scan);
    }
    SCAN_TO_EVDEV
        .iter()
        .find(|(s, _)| *s == scan)
        .map(|(_, evdev)| *evdev)
}

fn key_input(code: u16, down: bool) -> Option<KEYBDINPUT> {
    let up = if down { 0 } else { KEYEVENTF_KEYUP };
    let (vk, scan, flags) = if code == 119 {
        // Pause has an E1 sequence. KEYEVENTF_EXTENDEDKEY represents E0 only.
        (VK_PAUSE, 0x45, up)
    } else {
        let scan = match code {
            69 => 0xe045, // Num Lock
            1..=0x53 => code,
            _ => SCAN_TO_EVDEV.iter().find(|(_, evdev)| *evdev == code)?.0,
        };
        let extended = if scan & 0xff00 == 0xe000 {
            KEYEVENTF_EXTENDEDKEY
        } else {
            0
        };
        (0, scan & 0xff, up | KEYEVENTF_SCANCODE | extended)
    };
    Some(KEYBDINPUT {
        wVk: vk,
        wScan: scan,
        dwFlags: flags,
        time: 0,
        dwExtraInfo: INPUT_TAG,
    })
}

// Set 1 make codes outside the range shared with evdev. E0 is retained so keypad
// keys and left/right modifiers remain distinct on both capture and injection.
const SCAN_TO_EVDEV: &[(u16, u16)] = &[
    (0x56, 86),    // ISO backslash
    (0x57, 87),    // F11
    (0x58, 88),    // F12
    (0x59, 117),   // Keypad equals
    (0x64, 183),   // F13
    (0x65, 184),   // F14
    (0x66, 185),   // F15
    (0x67, 186),   // F16
    (0x68, 187),   // F17
    (0x69, 188),   // F18
    (0x6a, 189),   // F19
    (0x6b, 190),   // F20
    (0x6c, 191),   // F21
    (0x6d, 192),   // F22
    (0x6e, 193),   // F23
    (0x76, 194),   // F24
    (0x70, 93),    // Katakana/Hiragana
    (0x73, 89),    // Ro
    (0x79, 92),    // Henkan
    (0x7b, 94),    // Muhenkan
    (0x7d, 124),   // Yen
    (0x7e, 121),   // Keypad comma
    (0xe010, 165), // Previous track
    (0xe019, 163), // Next track
    (0xe01c, 96),  // Keypad Enter
    (0xe01d, 97),  // Right Ctrl
    (0xe020, 113), // Mute
    (0xe021, 140), // Calculator
    (0xe022, 164), // Play/Pause
    (0xe024, 166), // Stop media
    (0xe02e, 114), // Volume down
    (0xe030, 115), // Volume up
    (0xe032, 172), // Browser home
    (0xe035, 98),  // Keypad slash
    (0xe037, 99),  // Print Screen
    (0xe038, 100), // Right Alt
    (0xe045, 69),  // Num Lock
    (0xe047, 102), // Home
    (0xe048, 103), // Up
    (0xe049, 104), // Page Up
    (0xe04b, 105), // Left
    (0xe04d, 106), // Right
    (0xe04f, 107), // End
    (0xe050, 108), // Down
    (0xe051, 109), // Page Down
    (0xe052, 110), // Insert
    (0xe053, 111), // Delete
    (0xe05b, 125), // Left Meta
    (0xe05c, 126), // Right Meta
    (0xe05d, 127), // Application menu
    (0xe05e, 116), // Power
    (0xe05f, 142), // Sleep
    (0xe063, 143), // Wake
    (0xe065, 217), // Browser search
    (0xe066, 156), // Browser bookmarks
    (0xe067, 173), // Browser refresh
    (0xe068, 128), // Browser stop
    (0xe069, 159), // Browser forward
    (0xe06a, 158), // Browser back
    (0xe06b, 157), // Computer
    (0xe06c, 155), // Mail
    (0xe06d, 171), // Media select
];

fn monitor_at(monitors: &[Mon], point: POINT) -> Option<&Mon> {
    monitors.iter().find(|m| {
        point.x >= m[0] && point.x < m[0] + m[2] && point.y >= m[1] && point.y < m[1] + m[3]
    })
}

pub(super) fn monitors() -> Vec<Mon> {
    let Ok(_dpi) = ThreadDpi::new() else {
        return Vec::new();
    };
    enumerate_monitors()
}

fn enumerate_monitors() -> Vec<Mon> {
    let mut monitors: Vec<Mon> = Vec::new();
    let ok = unsafe {
        EnumDisplayMonitors(
            null_mut(),
            std::ptr::null(),
            Some(collect_monitor),
            (&mut monitors as *mut Vec<Mon>) as LPARAM,
        )
    };
    if ok == 0 {
        monitors.clear();
    }
    monitors
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _: HDC,
    bounds: *mut RECT,
    context: LPARAM,
) -> i32 {
    let bounds = unsafe { &*bounds };
    let w = bounds.right - bounds.left;
    let h = bounds.bottom - bounds.top;
    if w > 0 && h > 0 {
        let monitors = unsafe { &mut *(context as *mut Vec<Mon>) };
        let rect = [bounds.left, bounds.top, w, h];
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0
            && info.dwFlags & MONITORINFOF_PRIMARY != 0
        {
            monitors.insert(0, rect);
        } else {
            monitors.push(rect);
        }
    }
    1
}

pub(super) fn permission_report() -> (bool, String) {
    if physical_position().is_some() {
        (
            true,
            "Mouse and keyboard sharing is available on the Windows desktop. Windows restricts input to apps with an equal or lower privilege level.".into(),
        )
    } else {
        (
            false,
            "Windows input requires access to the active desktop.".into(),
        )
    }
}

pub(super) fn grant_permissions() -> String {
    permission_report().1
}

fn last_error(operation: &str) -> String {
    format!("{operation}: {}", io::Error::last_os_error())
}

struct Hook(HHOOK);

impl Hook {
    fn new(
        id: WINDOWS_HOOK_ID,
        callback: HOOKPROC,
        module: windows_sys::Win32::Foundation::HMODULE,
        device: &str,
    ) -> Result<Self, String> {
        let hook = unsafe { SetWindowsHookExW(id, callback, module, 0) };
        if hook.is_null() {
            return Err(last_error(&format!("Install the Windows {device} hook")));
        }
        Ok(Self(hook))
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        unsafe { UnhookWindowsHookEx(self.0) };
    }
}

struct ThreadDpi(DPI_AWARENESS_CONTEXT);

impl ThreadDpi {
    fn new() -> Result<Self, String> {
        let context =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE) };
        if context.is_null() {
            return Err(last_error("Enable Windows per-monitor DPI awareness"));
        }
        Ok(Self(context))
    }
}

impl Drop for ThreadDpi {
    fn drop(&mut self) {
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_and_keypad_positions_round_trip() {
        for (code, scan, extended) in [
            (29, 0x1d, false),
            (97, 0x1d, true),
            (28, 0x1c, false),
            (96, 0x1c, true),
            (72, 0x48, false),
            (103, 0x48, true),
            (88, 0x58, false),
            (125, 0x5b, true),
            (164, 0x22, true),
        ] {
            let input = key_input(code, false).unwrap();
            assert_eq!(input.wScan, scan);
            assert_eq!(input.dwFlags & KEYEVENTF_EXTENDEDKEY != 0, extended);
            assert_ne!(input.dwFlags & KEYEVENTF_KEYUP, 0);
            let hook = KBDLLHOOKSTRUCT {
                scanCode: u32::from(scan),
                flags: if extended { LLKHF_EXTENDED } else { 0 },
                ..Default::default()
            };
            assert_eq!(captured_key(&hook), Some(code));
        }
    }

    #[test]
    fn virtual_keys_disambiguate_pause_num_lock_and_print_screen() {
        for (vk, scan, code) in [
            (VK_PAUSE, 0x45, 119),
            (VK_NUMLOCK, 0x45, 69),
            (VK_SNAPSHOT, 0x54, 99),
        ] {
            let hook = KBDLLHOOKSTRUCT {
                vkCode: u32::from(vk),
                scanCode: scan,
                ..Default::default()
            };
            assert_eq!(captured_key(&hook), Some(code));
        }
        assert_eq!(key_input(119, true).unwrap().wVk, VK_PAUSE);
        assert!(key_input(0x110, true).is_none());
    }

    #[test]
    fn repeat_applies_to_typing_and_navigation_keys() {
        for code in [14, 30, 96, 103] {
            assert!(repeatable_key(code));
        }
        for code in [29, 42, 56, 58, 69, 97, 100, 115, 119, 125] {
            assert!(!repeatable_key(code));
        }
    }

    #[test]
    fn clipped_motion_keeps_pushing_only_on_an_exposed_edge() {
        let monitors = [[-1920, 0, 1920, 1080], [0, 300, 2560, 1440]];
        let mut state = MouseState::default();
        let before = POINT { x: -4, y: 100 };
        let edge = POINT { x: -1, y: 100 };
        assert_eq!(state.delta(&monitors, before, edge, true), (6.0, 0.0));
        assert_eq!(state.delta(&monitors, edge, edge, true), (3.0, 0.0));

        let before = POINT { x: -4, y: 500 };
        let seam = POINT { x: -1, y: 500 };
        assert_eq!(state.delta(&monitors, before, seam, true), (3.0, 0.0));
        assert_eq!(state.delta(&monitors, seam, seam, true), (0.0, 0.0));
    }

    #[test]
    fn repeated_proposals_while_blocked_are_relative_to_the_anchor() {
        let monitors = [[-1920, 0, 1920, 1080]];
        let mut state = MouseState::default();
        let anchor = POINT { x: -960, y: 540 };
        let proposed = POINT { x: -968, y: 553 };
        assert_eq!(
            state.delta(&monitors, anchor, proposed, false),
            (-8.0, 13.0)
        );
        assert_eq!(
            state.delta(&monitors, anchor, proposed, false),
            (-8.0, 13.0)
        );
        assert_eq!(state.delta(&monitors, anchor, anchor, false), (0.0, 0.0));
    }

    #[test]
    fn wheel_accumulates_signed_substeps() {
        let mut remainder = 0;
        assert_eq!(scroll_steps(&mut remainder, -40), 0);
        assert_eq!(scroll_steps(&mut remainder, -100), -1);
        assert_eq!(remainder, -20);
        assert_eq!(scroll_steps(&mut remainder, 260), 2);
        assert_eq!(remainder, 0);
    }

    #[test]
    fn normalizes_signed_desktop_coordinates_to_the_requested_pixel() {
        let origin = -1920;
        let extent = 4480;
        for pixel in origin..origin + extent {
            let value = normalize_axis(f64::from(pixel), origin, extent);
            assert_eq!(value * extent / 65536 + origin, pixel);
        }
    }
}
