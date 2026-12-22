use super::KEYS;
use crate::{
    controller::Controller,
    input::{Button, Event, Physical, Rect, VOLUME_DOWN, VOLUME_MUTE, VOLUME_UP},
};
use anyhow::{Result, bail};
use std::{
    ffi::c_void,
    ptr::null_mut,
    sync::Mutex,
    time::{Duration, Instant},
};

type Object = *mut c_void;
type TapCallback = unsafe extern "C" fn(Object, u32, Object, Object) -> Object;

unsafe extern "C" {
    fn okom_double_click_interval() -> f64;
    fn okom_is_menu_bar_bundle() -> bool;
    fn okom_run_menu_bar(start_at_login: bool);
    fn okom_run_layout(state: *const std::ffi::c_char);
}

pub fn is_menu_bar_bundle() -> bool {
    unsafe { okom_is_menu_bar_bundle() }
}

pub fn run_menu_bar(start_at_login: bool) {
    unsafe { okom_run_menu_bar(start_at_login) }
}

pub fn run_layout_editor(state: &std::path::Path) -> Result<()> {
    let path = std::ffi::CString::new(state.as_os_str().as_encoded_bytes())?;
    unsafe { okom_run_layout(path.as_ptr()) };
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
}
#[repr(C)]
struct Size {
    width: f64,
    height: f64,
}
#[repr(C)]
struct Bounds {
    origin: Point,
    size: Size,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGGetActiveDisplayList(max: u32, list: *mut u32, count: *mut u32) -> i32;
    fn CGGetOnlineDisplayList(max: u32, list: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayMirrorsDisplay(display: u32) -> u32;
    fn CGDisplayIsAsleep(display: u32) -> u32;
    fn CGDisplayIsBuiltin(display: u32) -> u32;
    fn CGDisplayVendorNumber(display: u32) -> u32;
    fn CGDisplayModelNumber(display: u32) -> u32;
    fn CGDisplaySerialNumber(display: u32) -> u32;
    fn CGDisplayBounds(display: u32) -> Bounds;
    #[cfg(not(test))]
    fn CGWarpMouseCursorPosition(point: Point) -> i32;
    fn CGPreflightListenEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
    fn CGPreflightPostEventAccess() -> bool;
    fn CGRequestPostEventAccess() -> bool;
    fn CGEventTapCreate(
        location: u32,
        placement: u32,
        options: u32,
        mask: u64,
        callback: TapCallback,
        state: Object,
    ) -> Object;
    fn CGEventTapEnable(tap: Object, enable: bool);
    fn CGEventCreate(source: Object) -> Object;
    fn CGEventCreateMouseEvent(source: Object, kind: u32, point: Point, button: u32) -> Object;
    fn CGEventCreateKeyboardEvent(source: Object, key: u16, down: bool) -> Object;
    fn CGEventCreateScrollWheelEvent(
        source: Object,
        unit: u32,
        wheels: u32,
        wheel1: i32,
        ...
    ) -> Object;
    fn CGEventGetLocation(event: Object) -> Point;
    fn CGEventGetFlags(event: Object) -> u64;
    fn CGEventGetIntegerValueField(event: Object, field: u32) -> i64;
    fn CGEventSetIntegerValueField(event: Object, field: u32, value: i64);
    fn CGEventSetFlags(event: Object, flags: u64);
    fn CGEventSetType(event: Object, kind: u32);
    fn CGEventPost(location: u32, event: Object);
}

#[link(name = "ColorSync", kind = "framework")]
unsafe extern "C" {
    fn CGDisplayCreateUUIDFromDisplayID(display: u32) -> Object;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: Object;
    fn CFStringCreateWithCString(
        allocator: Object,
        text: *const std::ffi::c_char,
        encoding: u32,
    ) -> Object;
    fn CFMachPortCreateRunLoopSource(allocator: Object, port: Object, order: isize) -> Object;
    fn CFRunLoopGetCurrent() -> Object;
    fn CFRunLoopAddSource(run_loop: Object, source: Object, mode: Object);
    fn CFRunLoopRun();
    fn CFRelease(object: Object);
    fn CFUUIDCreateString(allocator: Object, uuid: Object) -> Object;
    fn CFStringGetCString(
        value: Object,
        bytes: *mut std::ffi::c_char,
        length: isize,
        encoding: u32,
    ) -> bool;
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionDeclareUserActivity(name: Object, kind: u32, assertion: *mut u32) -> i32;
}

static DISPLAY_ACTIVITY: Mutex<u32> = Mutex::new(0);

pub fn wake_display() {
    let mut assertion = DISPLAY_ACTIVITY.lock().unwrap();
    unsafe {
        let name =
            CFStringCreateWithCString(null_mut(), c"One Keyboard One Mouse".as_ptr(), 0x08000100);
        if name.is_null() {
            return;
        }
        let result = IOPMAssertionDeclareUserActivity(name, 1, &mut *assertion);
        CFRelease(name);
        if result == 0 {
            eprintln!("peer requested display wake");
        } else {
            eprintln!("display wake failed: {result:#x}");
        }
    }
}

const SOURCE_USER_DATA: u32 = 42;
const SOURCE_MARK: i64 = 0x4f4b4f4d;
const KEY_CODE: u32 = 9;
const BUTTON_NUMBER: u32 = 3;
const DELTA_X: u32 = 4;
const DELTA_Y: u32 = 5;
const WHEEL_Y: u32 = 11;
const WHEEL_X: u32 = 12;
const SYSTEM_DEFINED: u32 = 14;

// (USB HID Keyboard/Keypad usage, macOS NX_KEYTYPE_* value).
const VOLUME_KEYS: &[(u16, u16)] = &[(VOLUME_MUTE, 7), (VOLUME_UP, 0), (VOLUME_DOWN, 1)];

unsafe extern "C" {
    fn okom_read_aux_button(event: Object, key: *mut u16, down: *mut bool) -> bool;
    fn okom_create_aux_button(key: u16, down: bool) -> Object;
}

fn volume_button(event: Object) -> Option<(u16, bool)> {
    let mut native = 0;
    let mut down = false;
    if !unsafe { okom_read_aux_button(event, &mut native, &mut down) } {
        return None;
    }
    VOLUME_KEYS
        .iter()
        .find_map(|&(usage, key)| (key == native).then_some((usage, down)))
}

// (USB HID, device-specific flag, generic flag) for left/right modifiers.
const MODIFIERS: &[(u16, u64, u64)] = &[
    (224, 0x0001, 1 << 18),
    (225, 0x0002, 1 << 17),
    (226, 0x0020, 1 << 19),
    (227, 0x0008, 1 << 20),
    (228, 0x2000, 1 << 18),
    (229, 0x0004, 1 << 17),
    (230, 0x0040, 1 << 19),
    (231, 0x0010, 1 << 20),
];

struct Capture {
    controller: Controller,
    tap: Object,
    modifier_keys: u64,
    caps_lock: bool,
}

pub fn initialize(capture: bool) -> Result<()> {
    unsafe {
        if !CGPreflightPostEventAccess() && !CGRequestPostEventAccess() {
            bail!(
                "allow Accessibility access for this app or its terminal in macOS System Settings, then rerun it from the desktop"
            );
        }
        if capture && !CGPreflightListenEventAccess() && !CGRequestListenEventAccess() {
            bail!(
                "allow Input Monitoring in macOS System Settings, then rerun the app from the desktop"
            );
        }
    }
    Ok(())
}

pub fn bounds() -> Result<Rect> {
    let mut displays = [0; 32];
    let mut count = 0;
    if unsafe { CGGetActiveDisplayList(displays.len() as u32, displays.as_mut_ptr(), &mut count) }
        != 0
        || count == 0
    {
        bail!("no macOS desktop is available");
    }
    let mut left = f64::INFINITY;
    let mut top = f64::INFINITY;
    let mut right = f64::NEG_INFINITY;
    let mut bottom = f64::NEG_INFINITY;
    for display in displays.into_iter().take(count as usize) {
        let bounds = unsafe { CGDisplayBounds(display) };
        left = left.min(bounds.origin.x);
        top = top.min(bounds.origin.y);
        right = right.max(bounds.origin.x + bounds.size.width);
        bottom = bottom.max(bounds.origin.y + bounds.size.height);
    }
    Ok(Rect {
        x: left as i32,
        y: top as i32,
        width: (right - left) as i32,
        height: (bottom - top) as i32,
    })
}

pub fn cursor_position() -> Option<(i32, i32)> {
    current_cursor().map(|point| (point.x.floor() as i32, point.y.floor() as i32))
}

pub fn displays() -> Vec<crate::shared::Display> {
    displays_for_layout(None)
}

pub fn displays_for_layout(
    saved: Option<&std::collections::BTreeMap<String, Rect>>,
) -> Vec<crate::shared::Display> {
    let mut displays = [0; 32];
    let mut count = 0;
    if unsafe { CGGetActiveDisplayList(displays.len() as u32, displays.as_mut_ptr(), &mut count) }
        != 0
    {
        return Vec::new();
    }
    // Hardware mirror followers are online but inactive. Keep the source
    // exactly once, even when every attached panel is in a mirror set.
    let mut online = [0; 32];
    let mut online_count = 0;
    if unsafe {
        CGGetOnlineDisplayList(online.len() as u32, online.as_mut_ptr(), &mut online_count)
    } != 0
    {
        online_count = 0;
    }
    displays
        .into_iter()
        .take(count as usize)
        .filter(|&id| unsafe { CGDisplayMirrorsDisplay(id) == 0 && CGDisplayIsAsleep(id) == 0 })
        .enumerate()
        .map(|(index, id)| {
            let bounds = unsafe { CGDisplayBounds(id) };
            let virtual_mac = unsafe {
                CGDisplayVendorNumber(id) == 0x4f4b
                    && CGDisplayModelNumber(id) == 0x4f4d
                    && CGDisplaySerialNumber(id) == 1
            };
            let mut uuid = display_uuid(id).unwrap_or_else(|| id.to_string());
            let followers: Vec<_> = online
                .iter()
                .copied()
                .take(online_count as usize)
                .filter(|&other| other != id && unsafe { CGDisplayMirrorsDisplay(other) == id })
                .filter_map(display_uuid)
                .collect();
            // The OS may choose a newly plugged-in panel as the source of a
            // mirror group. Retain a familiar panel's saved physical position
            // while always targeting the active CGDirectDisplayID for input.
            if let Some(positions) = saved
                && !positions.contains_key(&uuid)
                && let Some(known) = followers
                    .iter()
                    .filter(|s| positions.contains_key(*s))
                    .min()
            {
                uuid.clone_from(known);
            }
            let title = if virtual_mac {
                "OKOM virtual desktop".to_owned()
            } else if !followers.is_empty() {
                format!("Mirrored displays ({})", followers.len() + 1)
            } else if unsafe { CGDisplayIsBuiltin(id) } != 0 {
                "Built-in display".to_owned()
            } else {
                format!("External display {}", index + 1)
            };
            crate::shared::Display {
                id: if virtual_mac {
                    crate::swap::VIRTUAL.into()
                } else {
                    uuid
                },
                native_id: Some(id.to_string()),
                label: format!("{title} · {} × {}", bounds.size.width, bounds.size.height),
                bounds: Some(Rect {
                    x: bounds.origin.x as i32,
                    y: bounds.origin.y as i32,
                    width: bounds.size.width as i32,
                    height: bounds.size.height as i32,
                }),
            }
        })
        .collect()
}

fn display_uuid(id: u32) -> Option<String> {
    unsafe {
        let uuid = CGDisplayCreateUUIDFromDisplayID(id);
        if uuid.is_null() {
            return None;
        }
        let text = CFUUIDCreateString(null_mut(), uuid);
        CFRelease(uuid);
        if text.is_null() {
            return None;
        }
        let mut bytes = [0u8; 40];
        let success = CFStringGetCString(
            text,
            bytes.as_mut_ptr().cast(),
            bytes.len() as isize,
            0x08000100,
        );
        CFRelease(text);
        success
            .then(|| {
                std::ffi::CStr::from_bytes_until_nul(&bytes)
                    .ok()?
                    .to_str()
                    .ok()
                    .map(str::to_owned)
            })
            .flatten()
    }
}

pub fn run_capture(controller: Controller) -> Result<()> {
    let mut state = Capture {
        controller,
        tap: null_mut(),
        modifier_keys: 0,
        caps_lock: false,
    };
    let mask = [
        1,
        2,
        3,
        4,
        5,
        6,
        7,
        10,
        11,
        12,
        SYSTEM_DEFINED,
        22,
        25,
        26,
        27,
    ]
    .into_iter()
    .fold(0, |mask, kind| mask | (1 << kind));
    unsafe {
        state.tap = CGEventTapCreate(1, 0, 0, mask, capture, (&mut state as *mut Capture).cast());
        if state.tap.is_null() {
            bail!(
                "could not start the macOS event tap; confirm Accessibility and Input Monitoring permissions"
            );
        }
        let source = CFMachPortCreateRunLoopSource(null_mut(), state.tap, 0);
        if source.is_null() {
            CFRelease(state.tap);
            bail!("could not install the macOS event tap");
        }
        CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
        CGEventTapEnable(state.tap, true);
        CFRunLoopRun();
        state.controller.reset();
        CFRelease(source);
        CFRelease(state.tap);
    }
    Ok(())
}

unsafe extern "C" fn capture(_proxy: Object, kind: u32, event: Object, state: Object) -> Object {
    let state = unsafe { &mut *state.cast::<Capture>() };
    if matches!(kind, 0xffff_fffe | 0xffff_ffff) {
        state.controller.handle(Physical::CaptureLost);
        state.modifier_keys = 0;
        unsafe {
            CGEventTapEnable(state.tap, true);
        }
        return event;
    }
    let field = |key| unsafe { CGEventGetIntegerValueField(event, key) };
    if field(SOURCE_USER_DATA) == SOURCE_MARK {
        return event;
    }
    let physical = match kind {
        5 | 6 | 7 | 27 => {
            let pos = unsafe { CGEventGetLocation(event) };
            Physical::Motion {
                x: pos.x as i32,
                y: pos.y as i32,
                dx: field(DELTA_X) as i32,
                dy: field(DELTA_Y) as i32,
            }
        }
        10..=12 => {
            let virtual_key = field(KEY_CODE) as u16;
            let key = KEYS
                .iter()
                .find(|(_, _, mac)| *mac == virtual_key)
                .map(|&(id, _, _)| id);
            if kind == 12 {
                let flags = unsafe { CGEventGetFlags(event) };
                if key == Some(57) {
                    let enabled = flags & (1 << 16) != 0;
                    if enabled == state.caps_lock {
                        return event;
                    }
                    state.caps_lock = enabled;
                    let swallow = state.controller.handle(Physical::Key {
                        code: 57,
                        down: true,
                    });
                    state.controller.handle(Physical::Key {
                        code: 57,
                        down: false,
                    });
                    return if swallow { null_mut() } else { event };
                }
                let Some(&(key, device, generic)) =
                    MODIFIERS.iter().find(|&&(id, _, _)| Some(id) == key)
                else {
                    return event;
                };
                let mask = 1 << (key - 224);
                let down = flags & device != 0
                    || (flags & generic != 0 && state.modifier_keys & mask == 0);
                if down {
                    state.modifier_keys |= mask;
                } else {
                    state.modifier_keys &= !mask;
                }
                Physical::Key { code: key, down }
            } else {
                match key {
                    Some(code) => Physical::Key {
                        code,
                        down: kind == 10,
                    },
                    None => Physical::UnmappedKey { down: kind == 10 },
                }
            }
        }
        SYSTEM_DEFINED => {
            let Some((code, down)) = volume_button(event) else {
                return event;
            };
            Physical::Key { code, down }
        }
        22 => {
            let wheel = |delta: i64| {
                delta
                    .saturating_mul(120)
                    .clamp(i16::MIN.into(), i16::MAX.into()) as i16
            };
            Physical::Scroll {
                x: wheel(-field(WHEEL_X)),
                y: wheel(field(WHEEL_Y)),
            }
        }
        1..=4 | 25 | 26 => {
            let button = match field(BUTTON_NUMBER) {
                0 => Button::Left,
                1 => Button::Right,
                2 => Button::Middle,
                3 => Button::Back,
                4 => Button::Forward,
                _ => return event,
            };
            Physical::Button {
                button,
                down: matches!(kind, 1 | 3 | 25),
            }
        }
        _ => return event,
    };
    if state.controller.handle(physical) {
        null_mut()
    } else {
        event
    }
}

// Quartz does not infer a multi-click sequence for posted mouse events.
// Keep the press count for the matching drag and release, even if the
// pointer has moved too far to continue the sequence on the next press.
const CLICK_STATE: u32 = 1; // kCGMouseEventClickState
struct Click {
    button: u32,
    origin: Point,
    at: Instant,
    count: i64,
}

#[derive(Default)]
struct Clicks {
    last: Option<Click>,
    pressed: [i64; 5],
}

impl Clicks {
    fn moved(&mut self, point: Point) {
        if self
            .last
            .as_ref()
            .is_some_and(|p| (p.origin.x - point.x).abs() > 4. || (p.origin.y - point.y).abs() > 4.)
        {
            self.last = None;
        }
    }

    fn press(&mut self, button: u32, point: Point, at: Instant, interval: Duration) {
        self.moved(point);
        let count = self
            .last
            .as_ref()
            .filter(|p| {
                p.button == button
                    && at.duration_since(p.at) <= interval
                    && self.pressed.iter().all(|&n| n == 0)
            })
            .map_or(1, |p| p.count.saturating_add(1));
        self.pressed[button as usize] = count;
        self.last = Some(Click {
            button,
            origin: point,
            at,
            count,
        });
    }

    fn mouse_event(&mut self, kind: u32, point: Point, button: u32) -> Object {
        let up = matches!(kind, 2 | 4 | 26);
        let count = self.pressed[button as usize];
        if up {
            self.pressed[button as usize] = 0;
        }
        unsafe {
            let event = CGEventCreateMouseEvent(null_mut(), kind, point, button);
            if !event.is_null() && kind != 5 {
                CGEventSetIntegerValueField(event, CLICK_STATE, count.max(1));
            }
            event
        }
    }
}

#[derive(Default)]
struct Output {
    clicks: Clicks,
    modifiers: u64,
    buttons: u8,
    desktop: Option<Rect>,
    full_desktop: bool,
    desktop_at: Option<std::time::Instant>,
    position: Option<Point>,
}
static OUTPUT: Mutex<Output> = Mutex::new(Output {
    clicks: Clicks {
        last: None,
        pressed: [0; 5],
    },
    modifiers: 0,
    buttons: 0,
    desktop: None,
    full_desktop: false,
    desktop_at: None,
    position: None,
});

fn button_number(button: Button) -> u32 {
    match button {
        Button::Left => 0,
        Button::Right => 1,
        Button::Middle => 2,
        Button::Back => 3,
        Button::Forward => 4,
    }
}

fn current_cursor() -> Option<Point> {
    unsafe {
        let event = CGEventCreate(null_mut());
        if event.is_null() {
            return None;
        }
        let point = CGEventGetLocation(event);
        CFRelease(event);
        Some(point)
    }
}

fn cursor() -> Point {
    current_cursor().unwrap_or(Point { x: 0., y: 0. })
}

#[cfg(not(test))]
pub fn warp((x, y): (i32, i32)) {
    unsafe {
        CGWarpMouseCursorPosition(Point {
            x: x.into(),
            y: y.into(),
        });
    }
}

pub fn inject(event: Event) {
    if let Event::Capture {
        start,
        end,
        clipboard,
    } = event
    {
        // Sink has verified the current input owner. Bind the request to
        // this viewer session, never to the desktop after a swap ends.
        if let Ok(state) = crate::config::state_dir()
            && let Some(session) = crate::swap::capture_session(&state)
        {
            let path = state.join("screen-swap-region.json");
            let temp = path.with_extension("tmp");
            let request = serde_json::json!({ "session": session,
                "start": start, "end": end, "clipboard": clipboard });
            if let Err(error) = std::fs::write(&temp, request.to_string())
                .and_then(|_| std::fs::rename(&temp, &path))
            {
                eprintln!("Could not request region capture: {error}");
            }
        }
        return;
    }
    if let Event::Key { code, down } = event
        && let Some(&(_, native)) = VOLUME_KEYS.iter().find(|&&(usage, _)| usage == code)
    {
        unsafe {
            let event = okom_create_aux_button(native, down);
            if !event.is_null() {
                CGEventSetIntegerValueField(event, SOURCE_USER_DATA, SOURCE_MARK);
                CGEventPost(0, event);
                CFRelease(event);
            }
        }
        return;
    }
    let mut output = OUTPUT.lock().unwrap();
    unsafe {
        let source = null_mut();
        let event = match event {
            Event::Enter { position: pos, .. } | Event::Move(pos) => {
                if let Event::Enter { desktop, .. } = event {
                    output.clicks.last = None;
                    output.full_desktop = desktop;
                    output.desktop_at = None;
                }
                if output
                    .desktop_at
                    .is_none_or(|at| at.elapsed() >= std::time::Duration::from_millis(500))
                {
                    output.desktop = if output.full_desktop {
                        bounds().ok()
                    } else {
                        crate::config::state_dir()
                            .ok()
                            .and_then(|state| crate::swap::target_display(&state))
                            .or_else(|| bounds().ok())
                    };
                    output.desktop_at = Some(std::time::Instant::now());
                }
                let Some(rect) = output.desktop else {
                    return;
                };
                let (x, y) = rect.project(pos);
                let point = Point {
                    x: x.into(),
                    y: y.into(),
                };
                // CGEventPost is asynchronous. A click in the same batch must use
                // the commanded position even before the system cursor catches up.
                output.position = Some(point);
                let indexed = output.buttons.trailing_zeros();
                let (kind, button) = match indexed {
                    0 => (6, 0),
                    1 => (7, 1),
                    2..=4 => (27, indexed),
                    _ => (5, 0),
                };
                output.clicks.moved(point);
                output.clicks.mouse_event(kind, point, button)
            }
            Event::Button { button, down } => {
                let index = button_number(button);
                let point = output.position.unwrap_or_else(cursor);
                if down {
                    let interval = Duration::from_secs_f64(okom_double_click_interval());
                    output.clicks.press(index, point, Instant::now(), interval);
                    output.buttons |= 1 << index;
                } else {
                    output.buttons &= !(1 << index);
                }
                let kind = match (button, down) {
                    (Button::Left, true) => 1,
                    (Button::Left, false) => 2,
                    (Button::Right, true) => 3,
                    (Button::Right, false) => 4,
                    (_, true) => 25,
                    (_, false) => 26,
                };
                output.clicks.mouse_event(kind, point, index)
            }
            Event::Key { code, down } => {
                if down {
                    output.clicks.last = None;
                }
                let Some(&(_, _, key)) = KEYS
                    .iter()
                    .find(|(id, _, key)| *id == code && *key != u16::MAX)
                else {
                    return;
                };
                let event = CGEventCreateKeyboardEvent(source, key, down);
                if event.is_null() {
                    return;
                }
                if let Some(&(_, device, _)) = MODIFIERS.iter().find(|&&(id, _, _)| id == code) {
                    if down {
                        output.modifiers |= device;
                    } else {
                        output.modifiers &= !device;
                    }
                    CGEventSetType(event, 12);
                }
                event
            }
            Event::Scroll { x, y } => {
                output.clicks.last = None;
                let x = -(i32::from(x) / 3);
                let y = i32::from(y) / 3;
                CGEventCreateScrollWheelEvent(source, 0, 2, y, x)
            }
            Event::Leave | Event::Wake | Event::Heartbeat | Event::Capture { .. } => return,
        };
        if !event.is_null() {
            let generic = MODIFIERS
                .iter()
                .filter(|&&(_, device, _)| output.modifiers & device != 0)
                .fold(0, |flags, &(_, _, generic)| flags | generic);
            CGEventSetFlags(event, output.modifiers | generic);
            CGEventSetIntegerValueField(event, SOURCE_USER_DATA, SOURCE_MARK);
            CGEventPost(0, event);
            CFRelease(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quartz_preserves_click_counts_for_down_drag_and_up() {
        let mut clicks = Clicks::default();
        let point = Point { x: 100., y: 101. };
        let start = Instant::now();
        let interval = Duration::from_millis(400);
        let verify = |event: Object, expected| unsafe {
            assert!(!event.is_null());
            let count = CGEventGetIntegerValueField(event, CLICK_STATE);
            CFRelease(event);
            assert_eq!(count, expected);
        };
        for expected in 1..=3 {
            let at = start + Duration::from_millis(expected as u64 * 100);
            clicks.press(0, point, at, interval);
            verify(clicks.mouse_event(1, point, 0), expected);
            clicks.moved(Point { x: 102., ..point });
            verify(clicks.mouse_event(6, point, 0), expected);
            verify(clicks.mouse_event(2, point, 0), expected);
        }
        let at = start + Duration::from_secs(1);
        clicks.press(0, point, at, interval);
        verify(clicks.mouse_event(2, point, 0), 1);
        clicks.press(0, point, at, interval);
        clicks.moved(Point { x: 120., ..point });
        verify(clicks.mouse_event(6, point, 0), 2);
        verify(clicks.mouse_event(2, point, 0), 2);
        clicks.press(0, point, at, interval);
        verify(clicks.mouse_event(2, point, 0), 1);
        clicks.press(1, point, at, interval);
        verify(clicks.mouse_event(4, point, 1), 1);
        clicks.press(0, point, at, interval);
        verify(clicks.mouse_event(2, point, 0), 1);
        assert!(unsafe { okom_double_click_interval() } > 0.);
    }

    #[test]
    fn volume_events_preserve_native_key_and_press_state() {
        for &(usage, native) in VOLUME_KEYS {
            for down in [true, false] {
                let event = unsafe { okom_create_aux_button(native, down) };
                assert!(!event.is_null());
                let button = volume_button(event);
                unsafe { CFRelease(event) };
                assert_eq!(button, Some((usage, down)));
            }
        }
    }
}
