//! Quartz input capture and injection, driven by the desktop input worker.

use super::desktop::{Event, Native};
use crate::config::Mon;
use std::cell::Cell;
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::{null_mut, NonNull};
use std::rc::Rc;
use std::time::{Duration, Instant};

const LEFT_DOWN: u32 = 1;
const LEFT_UP: u32 = 2;
const RIGHT_DOWN: u32 = 3;
const RIGHT_UP: u32 = 4;
const MOUSE_MOVED: u32 = 5;
const LEFT_DRAGGED: u32 = 6;
const RIGHT_DRAGGED: u32 = 7;
const KEY_DOWN: u32 = 10;
const KEY_UP: u32 = 11;
const FLAGS_CHANGED: u32 = 12;
const SCROLL_WHEEL: u32 = 22;
const OTHER_DOWN: u32 = 25;
const OTHER_UP: u32 = 26;
const OTHER_DRAGGED: u32 = 27;
const TAP_DISABLED_TIMEOUT: u32 = 0xffff_fffe;
const TAP_DISABLED_INPUT: u32 = 0xffff_ffff;

const MOUSE_EVENT_NUMBER: u32 = 0;
const MOUSE_CLICK_STATE: u32 = 1;
const MOUSE_BUTTON_NUMBER: u32 = 3;
const MOUSE_DELTA_X: u32 = 4;
const MOUSE_DELTA_Y: u32 = 5;
const KEY_AUTOREPEAT: u32 = 8;
const KEY_CODE: u32 = 9;
const WHEEL_DELTA_Y: u32 = 11;
const WHEEL_DELTA_X: u32 = 12;
const EVENT_USER_DATA: u32 = 42;
const WHEEL_CONTINUOUS: u32 = 88;
const WHEEL_PIXELS_Y: u32 = 96;
const WHEEL_PIXELS_X: u32 = 97;

const HID_TAP: u32 = 0;
const SESSION_TAP: u32 = 1;
const HEAD_INSERT_TAP: u32 = 0;
const ACTIVE_FILTER: u32 = 0;
const PRIVATE_SOURCE: i32 = -1;
const HID_SYSTEM_SOURCE: i32 = 1;
const SCROLL_UNIT_LINE: u32 = 1;
const RUN_LOOP_FINISHED: i32 = 1;
const RUN_LOOP_STOPPED: i32 = 2;
const RUN_LOOP_HANDLED_SOURCE: i32 = 4;
const MAX_TAP_POLLS: usize = 64;

const CAPTURE_MASK: u64 = (1 << LEFT_DOWN)
    | (1 << LEFT_UP)
    | (1 << RIGHT_DOWN)
    | (1 << RIGHT_UP)
    | (1 << MOUSE_MOVED)
    | (1 << LEFT_DRAGGED)
    | (1 << RIGHT_DRAGGED)
    | (1 << KEY_DOWN)
    | (1 << KEY_UP)
    | (1 << FLAGS_CHANGED)
    | (1 << SCROLL_WHEEL)
    | (1 << OTHER_DOWN)
    | (1 << OTHER_UP)
    | (1 << OTHER_DRAGGED);

const FIRST_BUTTON: u16 = 0x110; // evdev BTN_LEFT through BTN_TASK
const BUTTON_COUNT: usize = 8;
const CAPS_KEY: u16 = 0x39;
const CAPS_FLAG: u64 = 1 << 16;
const REPEAT_DELAY: Duration = Duration::from_millis(500);
const REPEAT_INTERVAL: Duration = Duration::from_millis(33);
const POINTS_PER_SCROLL_STEP: i64 = 10;

// Quartz virtual keycode (index) to evdev physical key code. Zero means unmapped.
#[rustfmt::skip]
const KEY_CODES: [u16; 128] = [
    30, 31, 32, 33, 35, 34, 44, 45,       // 00–07  A S D F H G Z X
    46, 47, 86, 48, 16, 17, 18, 19,       // 08–0f  C V ISO B Q W E R
    21, 20,  2,  3,  4,  5,  7,  6,       // 10–17  Y T 1 2 3 4 6 5
    13, 10,  8, 12,  9, 11, 27, 24,       // 18–1f  = 9 7 - 8 0 ] O
    22, 26, 23, 25, 28, 38, 36, 40,       // 20–27  U [ I P Return L J '
    37, 39, 43, 51, 53, 49, 50, 52,       // 28–2f  K ; Backslash , / N M .
    15, 57, 41, 14,  0,  1,126,125,       // 30–37  Tab Space Grave Backspace — Esc RCmd LCmd
    42, 58, 56, 29, 54,100, 97,  0,       // 38–3f  LShift Caps LAlt LCtrl RShift RAlt RCtrl Fn
   187, 83,  0, 55,  0, 78,  0, 69,       // 40–47  F17 KP. — KP* — KP+ — KPClear
   115,114,113, 98, 96,  0, 74,188,       // 48–4f  VolUp VolDown Mute KP/ KPEnter — KP- F18
   189,117, 82, 79, 80, 81, 75, 76,       // 50–57  F19 KP= KP0 KP1 KP2 KP3 KP4 KP5
    77, 71,190, 72, 73,124, 89, 95,       // 58–5f  KP6 KP7 F20 KP8 KP9 JIS-Yen JIS-Ro JIS-KPComma
    63, 64, 65, 61, 66, 67, 94, 87,       // 60–67  F5 F6 F7 F3 F8 F9 JIS-Eisu F11
    93,183,186,184,  0, 68,  0, 88,       // 68–6f  JIS-Kana F13 F16 F14 — F10 — F12
     0,185,110,102,104,111, 62,107,       // 70–77  — F15 Help/Insert Home PageUp Delete F4 End
    60,109, 59,105,106,108,103,  0,       // 78–7f  F2 PageDown F1 Left Right Down Up —
];

#[derive(Clone, Copy)]
struct Modifier {
    key: u16,
    group: u64,
    side: u64,
}

// The lower bits distinguish left and right in hardware events. The upper bits
// describe the group (either key is held) and are also used in synthetic events.
#[rustfmt::skip]
const MODIFIERS: [Modifier; 8] = [
    Modifier { key: 0x36, group: 1 << 20, side: 0x0010 }, // right command
    Modifier { key: 0x37, group: 1 << 20, side: 0x0008 }, // left command
    Modifier { key: 0x38, group: 1 << 17, side: 0x0002 }, // left shift
    Modifier { key: 0x3a, group: 1 << 19, side: 0x0020 }, // left option
    Modifier { key: 0x3b, group: 1 << 18, side: 0x0001 }, // left control
    Modifier { key: 0x3c, group: 1 << 17, side: 0x0004 }, // right shift
    Modifier { key: 0x3d, group: 1 << 19, side: 0x0040 }, // right option
    Modifier { key: 0x3e, group: 1 << 18, side: 0x2000 }, // right control
];

fn evdev_key(key: u16) -> Option<u16> {
    KEY_CODES.get(usize::from(key)).copied().filter(|&k| k != 0)
}

fn quartz_key(code: u16) -> Option<u16> {
    if code == 0 {
        return None;
    }
    KEY_CODES.iter().position(|&k| k == code).map(|k| k as u16)
}

impl Modifier {
    fn find(key: u16) -> Option<Self> {
        MODIFIERS.into_iter().find(|modifier| modifier.key == key)
    }

    fn transition(self, flags: u64, tracked: u64) -> (bool, u64) {
        let sides = MODIFIERS
            .iter()
            .filter(|modifier| modifier.group == self.group)
            .fold(0, |bits, modifier| bits | modifier.side);
        let updated = if flags & self.group == 0 {
            tracked & !sides
        } else if flags & sides != 0 {
            (tracked & !sides) | (flags & sides)
        } else {
            // Some event sources provide only the group flag. The changed
            // keycode still distinguishes transitions while both keys are held.
            tracked ^ self.side
        };
        (updated & self.side != 0, updated)
    }
}

struct Capture {
    active: Cell<Object>,
    marker: i64,
    modifiers: Cell<u64>,
    wheel_remainder: Cell<(i64, i64)>,
    cursor: Cell<Point>,
    pin_cursor: Cell<bool>,
}

struct Pump<'a> {
    emit: &'a mut dyn FnMut(Event) -> bool,
    error: Option<&'static str>,
}

unsafe extern "C" fn tap_callback(
    _proxy: Object,
    kind: u32,
    event: Object,
    context: Object,
) -> Object {
    // The shared allocation outlives both the tap and its run loop source. The
    // stack pointer is installed only while pump is running on this thread.
    let capture = unsafe { &*context.cast::<Capture>() };
    let active = capture.active.replace(null_mut());
    if active.is_null() {
        return event;
    }
    // Temporarily clearing the pointer also prevents a nested run loop callback
    // from re-entering the borrowed FnMut.
    let pump = unsafe { &mut *active.cast::<Pump<'_>>() };
    let suppress = if matches!(kind, TAP_DISABLED_TIMEOUT | TAP_DISABLED_INPUT) {
        // Release focus through the worker's failure path. The worker can open a
        // fresh tap after missed events that may have contained key/button ups.
        pump.error = Some("macOS disabled the mouse and keyboard event tap.");
        false
    } else if pump.error.is_some() || event.is_null() {
        false
    } else {
        match catch_unwind(AssertUnwindSafe(|| {
            capture.dispatch(kind, event, pump.emit)
        })) {
            Ok(suppress) => suppress,
            Err(_) => {
                pump.error = Some("Processing a macOS input event failed.");
                false
            }
        }
    };
    capture.active.set(active);
    if suppress {
        null_mut()
    } else {
        event
    }
}

impl Capture {
    fn dispatch(&self, kind: u32, event: Object, emit: &mut dyn FnMut(Event) -> bool) -> bool {
        let integer = |field| unsafe { CGEventGetIntegerValueField(event, field) };
        if integer(EVENT_USER_DATA) == self.marker {
            return false;
        }
        match kind {
            MOUSE_MOVED | LEFT_DRAGGED | RIGHT_DRAGGED | OTHER_DRAGGED => {
                let Point { x, y } = unsafe { CGEventGetLocation(event) };
                let suppress = emit(Event::Motion {
                    x,
                    y,
                    dx: integer(MOUSE_DELTA_X) as f64,
                    dy: integer(MOUSE_DELTA_Y) as f64,
                });
                self.pin_cursor.set(suppress);
                if !suppress {
                    self.cursor.set(Point { x, y });
                }
                suppress
            }
            LEFT_DOWN | LEFT_UP | RIGHT_DOWN | RIGHT_UP | OTHER_DOWN | OTHER_UP => {
                let button = match kind {
                    LEFT_DOWN | LEFT_UP => 0,
                    RIGHT_DOWN | RIGHT_UP => 1,
                    _ => integer(MOUSE_BUTTON_NUMBER),
                };
                (0..BUTTON_COUNT as i64).contains(&button)
                    && emit(Event::Button {
                        code: FIRST_BUTTON + button as u16,
                        down: matches!(kind, LEFT_DOWN | RIGHT_DOWN | OTHER_DOWN),
                    })
            }
            KEY_DOWN | KEY_UP | FLAGS_CHANGED => {
                let key = integer(KEY_CODE) as u16;
                let Some(code) = evdev_key(key) else {
                    return false;
                };
                if kind != FLAGS_CHANGED {
                    // The desktop router uses these repeated down events to
                    // filter autorepeat while focus is on the peer.
                    return emit(Event::Key {
                        code,
                        down: kind == KEY_DOWN,
                    });
                }
                if key == CAPS_KEY {
                    let caps_flag = unsafe { CGEventGetFlags(event) } & CAPS_FLAG;
                    let tracked = self.modifiers.get();
                    if tracked & CAPS_FLAG == caps_flag {
                        return false;
                    }
                    self.modifiers.set((tracked & !CAPS_FLAG) | caps_flag);
                    // Quartz delivers a toggle. Emit a complete momentary press.
                    let down = emit(Event::Key { code, down: true });
                    return emit(Event::Key { code, down: false }) || down;
                }
                Modifier::find(key).is_some_and(|modifier| {
                    let flags = unsafe { CGEventGetFlags(event) };
                    let (down, tracked) = modifier.transition(flags, self.modifiers.get());
                    self.modifiers.set(tracked);
                    emit(Event::Key { code, down })
                })
            }
            SCROLL_WHEEL => {
                // Quartz uses positive values for left/up, while evdev uses
                // right/up. Accumulate trackpad point deltas into wheel steps.
                let (dx, dy) = if integer(WHEEL_CONTINUOUS) != 0 {
                    let (x, y) = self.wheel_remainder.get();
                    let x = x.saturating_sub(integer(WHEEL_PIXELS_X));
                    let y = y.saturating_add(integer(WHEEL_PIXELS_Y));
                    self.wheel_remainder
                        .set((x % POINTS_PER_SCROLL_STEP, y % POINTS_PER_SCROLL_STEP));
                    (x / POINTS_PER_SCROLL_STEP, y / POINTS_PER_SCROLL_STEP)
                } else {
                    self.wheel_remainder.set((0, 0));
                    (
                        integer(WHEEL_DELTA_X).saturating_neg(),
                        integer(WHEEL_DELTA_Y),
                    )
                };
                let suppress = emit(Event::Scroll {
                    dx: dx.clamp(-20, 20) as i32,
                    dy: dy.clamp(-20, 20) as i32,
                });
                if !suppress {
                    self.wheel_remainder.set((0, 0));
                }
                suppress
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Click {
    number: i64,
    count: i64,
    position: Point,
    started: Option<Instant>,
}

impl Click {
    fn next(self, number: i64, position: Point, now: Instant) -> Self {
        let nearby = (position.x - self.position.x).hypot(position.y - self.position.y) <= 4.0;
        let in_time = self
            .started
            .is_some_and(|start| now - start <= Duration::from_millis(500));
        Self {
            number,
            count: if nearby && in_time { self.count + 1 } else { 1 },
            position,
            started: Some(now),
        }
    }
}

pub(super) struct Driver {
    tap: Owned,
    tap_source: Owned,
    event_source: Owned,
    capture: Rc<Capture>,
    keys: [bool; KEY_CODES.len()],
    repeat: Option<(u16, Instant)>,
    caps_flag: u64,
    buttons: [bool; BUTTON_COUNT],
    clicks: [Click; BUTTON_COUNT],
    click_number: i64,
}

impl Driver {
    fn flags(&self) -> u64 {
        MODIFIERS.iter().fold(self.caps_flag, |bits, modifier| {
            if self.keys[usize::from(modifier.key)] {
                bits | modifier.group | modifier.side
            } else {
                bits
            }
        })
    }

    fn cursor() -> Option<Point> {
        let event = Owned::new(unsafe { CGEventCreate(null_mut()) })?;
        let point = unsafe { CGEventGetLocation(event.get()) };
        (point.x.is_finite() && point.y.is_finite()).then_some(point)
    }

    fn post(&self, event: &Owned) {
        unsafe {
            CGEventSetIntegerValueField(event.get(), EVENT_USER_DATA, self.capture.marker);
            CGEventPost(HID_TAP, event.get());
        }
    }

    fn mouse_event(&self, kind: u32, pos: Point, button: usize) -> Option<Owned> {
        let event = Owned::new(unsafe {
            CGEventCreateMouseEvent(self.event_source.get(), kind, pos, button as u32)
        })?;
        unsafe { CGEventSetFlags(event.get(), self.flags()) };
        Some(event)
    }
}

impl Native for Driver {
    fn open() -> Result<Self, String> {
        let (allowed, guidance) = permission_report();
        if !allowed {
            return Err(guidance);
        }
        let cursor = Self::cursor().ok_or("Could not read the macOS cursor position.")?;
        let flags = unsafe { CGEventSourceFlagsState(HID_SYSTEM_SOURCE) };
        let capture = Rc::new(Capture {
            active: Cell::new(null_mut()),
            marker: 0x4c49_4d49_0000_0000 | i64::from(std::process::id()),
            modifiers: Cell::new(flags),
            wheel_remainder: Cell::new((0, 0)),
            cursor: Cell::new(cursor),
            pin_cursor: Cell::new(false),
        });
        let event_source = Owned::new(unsafe { CGEventSourceCreate(PRIVATE_SOURCE) })
            .ok_or("Could not create the macOS input event source.")?;
        let tap = Owned::new(unsafe {
            CGEventTapCreate(
                SESSION_TAP,
                HEAD_INSERT_TAP,
                ACTIVE_FILTER,
                CAPTURE_MASK,
                tap_callback,
                Rc::as_ptr(&capture).cast_mut().cast(),
            )
        })
        .ok_or("Could not start the macOS event tap. Check Limi’s access in Privacy & Security.")?;
        let tap_source =
            Owned::new(unsafe { CFMachPortCreateRunLoopSource(null_mut(), tap.get(), 0) })
                .ok_or("Could not create the macOS event tap’s run loop source.")?;
        unsafe {
            CGEventSourceSetLocalEventsSuppressionInterval(event_source.get(), 0.0);
            CFRunLoopAddSource(
                CFRunLoopGetCurrent(),
                tap_source.get(),
                kCFRunLoopDefaultMode,
            );
            CGEventTapEnable(tap.get(), true);
        }
        Ok(Self {
            tap,
            tap_source,
            event_source,
            capture,
            keys: [false; KEY_CODES.len()],
            repeat: None,
            caps_flag: flags & CAPS_FLAG,
            buttons: [false; BUTTON_COUNT],
            clicks: [Click::default(); BUTTON_COUNT],
            click_number: 0,
        })
    }

    fn pump(&mut self, emit: &mut dyn FnMut(Event) -> bool) -> Result<(), String> {
        let mut pump = Pump { emit, error: None };
        self.capture
            .active
            .set(std::ptr::from_mut(&mut pump).cast());
        // Each zero-timeout pass polls a ready source. Drain bursts without
        // adding to the desktop worker's idle sleep or starving its commands.
        let mut state = RUN_LOOP_HANDLED_SOURCE;
        for _ in 0..MAX_TAP_POLLS {
            state = unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.0, 1) };
            if state != RUN_LOOP_HANDLED_SOURCE {
                break;
            }
        }
        self.capture.active.set(null_mut());
        if let Some(error) = pump.error {
            return Err(error.into());
        }
        if matches!(state, RUN_LOOP_FINISHED | RUN_LOOP_STOPPED)
            || !unsafe { CGEventTapIsEnabled(self.tap.get()) }
        {
            return Err("The macOS mouse and keyboard event tap stopped.".into());
        }
        if self.capture.pin_cursor.replace(false) {
            // The WindowServer can move the hardware cursor before the
            // session tap filters delivery to applications.
            let anchor = self.capture.cursor.get();
            if Self::cursor().is_some_and(|cursor| cursor != anchor) {
                unsafe { CGWarpMouseCursorPosition(anchor) };
            }
        }
        if let Some((code, deadline)) = self.repeat {
            let now = Instant::now();
            if now >= deadline {
                self.key(code, true);
                self.repeat = Some((code, now + REPEAT_INTERVAL));
            }
        }
        Ok(())
    }

    fn position(&self) -> Option<(f64, f64)> {
        Self::cursor().map(|p| (p.x, p.y))
    }

    fn warp(&mut self, x: f64, y: f64) -> bool {
        if !x.is_finite() || !y.is_finite() {
            return false;
        }
        let point = Point { x, y };
        let pressed = self.buttons.iter().position(|&down| down);
        let kind = match pressed {
            Some(0) => LEFT_DRAGGED,
            Some(1) => RIGHT_DRAGGED,
            Some(_) => OTHER_DRAGGED,
            None => MOUSE_MOVED,
        };
        let Some(event) = self.mouse_event(kind, point, pressed.unwrap_or(0)) else {
            return false;
        };
        if let Some(button) = pressed {
            let click = self.clicks[button];
            unsafe {
                CGEventSetIntegerValueField(event.get(), MOUSE_EVENT_NUMBER, click.number);
                CGEventSetIntegerValueField(event.get(), MOUSE_CLICK_STATE, click.count);
            }
        }
        // A warp updates the cursor immediately. The tagged mouse event also
        // delivers the movement or drag to the application under the pointer.
        if unsafe { CGWarpMouseCursorPosition(point) } != 0 {
            return false;
        }
        self.capture.cursor.set(point);
        self.post(&event);
        true
    }

    fn key(&mut self, code: u16, down: bool) -> bool {
        let Some(key) = quartz_key(code) else {
            return false;
        };
        let index = usize::from(key);
        let held = self.keys[index];
        let modifier = Modifier::find(key).is_some();
        if (modifier || key == CAPS_KEY) && held == down {
            return true;
        }
        if key == CAPS_KEY && !down {
            self.keys[index] = false;
            return true;
        }
        let Some(event) =
            Owned::new(unsafe { CGEventCreateKeyboardEvent(self.event_source.get(), key, down) })
        else {
            return false;
        };
        self.keys[index] = down;
        unsafe {
            if modifier || key == CAPS_KEY {
                if key == CAPS_KEY {
                    self.caps_flag ^= CAPS_FLAG;
                }
                CGEventSetType(event.get(), FLAGS_CHANGED);
            } else if down && held {
                CGEventSetIntegerValueField(event.get(), KEY_AUTOREPEAT, 1);
            }
            let flags = CGEventGetFlags(event.get());
            let modifier_mask = MODIFIERS
                .iter()
                .fold(CAPS_FLAG, |bits, m| bits | m.group | m.side);
            CGEventSetFlags(event.get(), (flags & !modifier_mask) | self.flags());
        }
        // The wire carries key transitions. Recreate held-key repeat for
        // ordinary typing and navigation keys on the destination worker.
        if down
            && !held
            && !modifier
            && matches!(code, 2..=53 | 55 | 57 | 71..=83 | 96 | 98 | 102..=109 | 111 | 117)
        {
            self.repeat = Some((code, Instant::now() + REPEAT_DELAY));
        } else if !down && self.repeat.is_some_and(|(repeating, _)| repeating == code) {
            self.repeat = None;
        }
        self.post(&event);
        true
    }

    fn button(&mut self, code: u16, down: bool) -> bool {
        let Some(button) = code.checked_sub(FIRST_BUTTON).map(usize::from) else {
            return false;
        };
        if button >= BUTTON_COUNT {
            return false;
        }
        if self.buttons[button] == down {
            return true;
        }
        let Some(point) = Self::cursor() else {
            return false;
        };
        let kind = match (button, down) {
            (0, true) => LEFT_DOWN,
            (0, false) => LEFT_UP,
            (1, true) => RIGHT_DOWN,
            (1, false) => RIGHT_UP,
            (_, true) => OTHER_DOWN,
            (_, false) => OTHER_UP,
        };
        let Some(event) = self.mouse_event(kind, point, button) else {
            return false;
        };
        if down {
            self.click_number += 1;
            self.clicks[button] =
                self.clicks[button].next(self.click_number, point, Instant::now());
        }
        let click = self.clicks[button];
        unsafe {
            CGEventSetIntegerValueField(event.get(), MOUSE_EVENT_NUMBER, click.number);
            CGEventSetIntegerValueField(event.get(), MOUSE_CLICK_STATE, click.count);
        }
        self.buttons[button] = down;
        self.post(&event);
        true
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> bool {
        let dx = dx.clamp(-20, 20);
        let dy = dy.clamp(-20, 20);
        if dx == 0 && dy == 0 {
            return true;
        }
        let Some(event) = Owned::new(unsafe {
            CGEventCreateScrollWheelEvent2(self.event_source.get(), SCROLL_UNIT_LINE, 2, dy, -dx, 0)
        }) else {
            return false;
        };
        unsafe { CGEventSetFlags(event.get(), self.flags()) };
        self.post(&event);
        true
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        for (index, code) in KEY_CODES.into_iter().enumerate() {
            if self.keys[index] {
                self.key(code, false);
            }
        }
        for button in 0..BUTTON_COUNT {
            if self.buttons[button] {
                self.button(FIRST_BUTTON + button as u16, false);
            }
        }
        unsafe {
            CGEventTapEnable(self.tap.get(), false);
            CFRunLoopSourceInvalidate(self.tap_source.get());
            CFMachPortInvalidate(self.tap.get());
        }
    }
}

pub(super) fn monitors() -> Vec<Mon> {
    let mut count = 0;
    if unsafe { CGGetActiveDisplayList(0, null_mut(), &mut count) } != 0 || count == 0 {
        return Vec::new();
    }
    let mut displays = vec![0; count as usize];
    if unsafe { CGGetActiveDisplayList(count, displays.as_mut_ptr(), &mut count) } != 0 {
        return Vec::new();
    }
    displays.truncate(count as usize);
    displays
        .into_iter()
        .filter_map(|display| {
            let bounds = unsafe { CGDisplayBounds(display) };
            let [x, y, w, h] = [
                bounds.origin.x,
                bounds.origin.y,
                bounds.size.w,
                bounds.size.h,
            ]
            .map(|value| value.round() as i32);
            (w > 0 && h > 0).then_some([x, y, w, h])
        })
        .collect()
}

pub(super) fn permission_report() -> (bool, String) {
    let listen = unsafe { CGPreflightListenEventAccess() };
    let post = unsafe { CGPreflightPostEventAccess() };
    let message = match (listen, post) {
        (true, true) => "macOS granted mouse and keyboard access.",
        (false, true) => "Allow Limi in System Settings → Privacy & Security → Input Monitoring, then reopen Limi.",
        (true, false) => "Allow Limi in System Settings → Privacy & Security → Accessibility, then reopen Limi.",
        (false, false) => "Allow Limi in System Settings → Privacy & Security under Accessibility and Input Monitoring, then reopen Limi.",
    };
    (listen && post, message.into())
}

pub(super) fn grant_permissions() -> String {
    unsafe {
        if !CGPreflightPostEventAccess() {
            CGRequestPostEventAccess();
        }
        if !CGPreflightListenEventAccess() {
            CGRequestListenEventAccess();
        }
    }
    permission_report().1
}

type Object = *mut c_void;

// The Quartz and Core Foundation create functions used here return owned objects.
struct Owned(NonNull<c_void>);

impl Owned {
    fn new(object: Object) -> Option<Self> {
        NonNull::new(object).map(Self)
    }

    fn get(&self) -> Object {
        self.0.as_ptr()
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.get()) };
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
struct Point {
    x: f64,
    y: f64,
}

#[repr(C)]
struct Size {
    w: f64,
    h: f64,
}

#[repr(C)]
struct Rect {
    origin: Point,
    size: Size,
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventTapCreate(
        location: u32,
        placement: u32,
        options: u32,
        mask: u64,
        callback: unsafe extern "C" fn(Object, u32, Object, Object) -> Object,
        context: Object,
    ) -> Object;
    fn CGEventTapEnable(tap: Object, enable: bool);
    fn CGEventTapIsEnabled(tap: Object) -> bool;
    fn CGEventSourceCreate(state: i32) -> Object;
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventSourceSetLocalEventsSuppressionInterval(source: Object, seconds: f64);
    fn CGEventCreate(source: Object) -> Object;
    fn CGEventCreateKeyboardEvent(source: Object, key: u16, down: bool) -> Object;
    fn CGEventCreateMouseEvent(source: Object, kind: u32, position: Point, button: u32) -> Object;
    fn CGEventCreateScrollWheelEvent2(
        source: Object,
        units: u32,
        count: u32,
        wheel1: i32,
        wheel2: i32,
        wheel3: i32,
    ) -> Object;
    fn CGEventGetIntegerValueField(event: Object, field: u32) -> i64;
    fn CGEventSetIntegerValueField(event: Object, field: u32, value: i64);
    fn CGEventGetFlags(event: Object) -> u64;
    fn CGEventSetFlags(event: Object, flags: u64);
    fn CGEventSetType(event: Object, kind: u32);
    fn CGEventGetLocation(event: Object) -> Point;
    fn CGEventPost(location: u32, event: Object);
    fn CGWarpMouseCursorPosition(point: Point) -> i32;
    fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayBounds(display: u32) -> Rect;
    fn CGPreflightListenEventAccess() -> bool;
    fn CGPreflightPostEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
    fn CGRequestPostEventAccess() -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFRunLoopDefaultMode: Object;
    fn CFRelease(object: Object);
    fn CFMachPortCreateRunLoopSource(alloc: Object, port: Object, order: isize) -> Object;
    fn CFMachPortInvalidate(port: Object);
    fn CFRunLoopGetCurrent() -> Object;
    fn CFRunLoopAddSource(run_loop: Object, source: Object, mode: Object);
    fn CFRunLoopRunInMode(mode: Object, seconds: f64, return_after_source: u8) -> i32;
    fn CFRunLoopSourceInvalidate(source: Object);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quartz_keys_round_trip_through_evdev() {
        for key in 0..KEY_CODES.len() as u16 {
            if let Some(code) = evdev_key(key) {
                assert_eq!(quartz_key(code), Some(key));
            }
        }
        assert_eq!(evdev_key(0x00), Some(30)); // A
        assert_eq!(evdev_key(0x6f), Some(88)); // F12
        assert_eq!(evdev_key(0x3b), Some(29)); // Left Control
        assert_eq!(evdev_key(0x3d), Some(100)); // Right Alt
        assert_eq!(evdev_key(0x7f), None);
        assert_eq!(quartz_key(0), None);
    }

    #[test]
    fn modifier_sides_release_independently() {
        let left = Modifier::find(0x3b).unwrap();
        let right = Modifier::find(0x3e).unwrap();
        let flags = left.group | left.side | right.side;
        let (down, tracked) = left.transition(flags, 0);
        assert!(down);
        let (down, tracked) = left.transition(right.group | right.side, tracked);
        assert!(!down);
        assert_eq!(tracked, right.side);
        assert_eq!(right.transition(0, tracked), (false, 0));
    }

    #[test]
    fn modifier_group_only_events_follow_the_changed_key() {
        let left = Modifier::find(0x38).unwrap();
        let right = Modifier::find(0x3c).unwrap();
        let (down, tracked) = left.transition(left.group, 0);
        assert!(down);
        let (down, tracked) = right.transition(right.group, tracked);
        assert!(down);
        let (down, tracked) = left.transition(left.group, tracked);
        assert!(!down);
        assert_eq!(right.transition(0, tracked), (false, 0));
    }
}
