use super::KEYS;
use crate::{
    controller::Controller,
    input::{Button, Event, Physical, Rect, VOLUME_DOWN, VOLUME_MUTE, VOLUME_UP},
};
use anyhow::{Result, bail};
use std::{
    cell::{Cell, RefCell},
    mem::size_of,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW},
    System::LibraryLoader::GetModuleHandleW,
    System::Threading::{CreateEventW, ResetEvent, SetEvent},
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
        Input::KeyboardAndMouse::*,
        Magnification::{MagInitialize, MagShowSystemCursor, MagUninitialize},
        WindowsAndMessaging::*,
    },
};

const OKOM_KEY_MARK: usize = 0x4f4b4f4d;
const START_REPLAY_MARK: usize = 0x4f4b5354;

thread_local! {
    static VIDEO_CURSOR: Cell<HANDLE> = const { Cell::new(null_mut()) };
    static VIDEO_VISIBLE: Cell<bool> = const { Cell::new(false) };
    static POINTER_HIDDEN: Cell<bool> = const { Cell::new(false) };
    static MAG_READY: Cell<bool> = const { Cell::new(false) };
    static CONTROL: RefCell<Option<Controller>> = const { RefCell::new(None) };
    static PREVIOUS: Cell<(i32, i32)> = const { Cell::new((0, 0)) };
    static WINDOW_SWITCH: RefCell<Option<tokio::sync::watch::Sender<WindowSwitch>>> = const { RefCell::new(None) };
    static SWITCH_CHORD: Cell<SwitchChord> = const { Cell::new(SwitchChord { id: 0, steps: 0, tab: false, cancel: false }) };
    static START_KEY: Cell<u16> = const { Cell::new(0) };
    static SHELL_CLICK: Cell<Option<&'static str>> = const { Cell::new(None) };
    static SHELL_KEY: Cell<u16> = const { Cell::new(0) };
    static WIN_SHORTCUT: Cell<u16> = const { Cell::new(0) };
}

#[derive(serde::Deserialize, Default, Clone, Copy)]
pub struct TaskbarButtons {
    start: Option<Rect>,
    search: Option<Rect>,
    tasks: Option<Rect>,
}

impl TaskbarButtons {
    fn action(&self, point: POINT) -> Option<&'static str> {
        [
            (self.start, "apps"),
            (self.search, "search"),
            (self.tasks, "tasks"),
        ]
        .into_iter()
        .find(|(rect, _)| {
            rect.is_some_and(|r| crate::topology::valid(r) && r.contains(point.x, point.y))
        })
        .map(|(_, action)| action)
    }
}

static TASKBAR: std::sync::Mutex<TaskbarButtons> = std::sync::Mutex::new(TaskbarButtons {
    start: None,
    search: None,
    tasks: None,
});

pub fn update_taskbar(buttons: TaskbarButtons) {
    *TASKBAR.lock().unwrap() = buttons;
}

fn taskbar_action(point: POINT) -> Option<&'static str> {
    // UI Automation runs in the viewer, never in a low-level hook. Even
    // inside a cached button rectangle the taskbar may be hidden or covered.
    let action = TASKBAR.try_lock().ok()?.action(point)?;
    let mut name = [0u16; 64];
    let count = unsafe {
        let root = GetAncestor(WindowFromPoint(point), GA_ROOT);
        GetClassNameW(root, name.as_mut_ptr(), name.len() as i32)
    };
    let class = &name[..count as usize];
    (class.iter().copied().eq("Shell_TrayWnd".encode_utf16())
        || class
            .iter()
            .copied()
            .eq("Shell_SecondaryTrayWnd".encode_utf16()))
    .then_some(action)
}

fn open_projected(action: &'static str) {
    publish_switch(
        SwitchChord {
            id: switch_id(),
            steps: 0,
            tab: false,
            cancel: false,
        },
        action,
    );
}

#[derive(Clone, Copy, serde::Serialize)]
struct WindowSwitch {
    id: u64,
    steps: i32,
    action: &'static str,
    selection: Option<[i32; 4]>,
    anchor: Option<(i32, i32)>,
}

#[derive(Clone, Copy)]
struct SwitchChord {
    id: u64,
    steps: i32,
    tab: bool,
    cancel: bool,
}

fn start_window_switch() {
    let Ok(state) = crate::config::state_dir() else {
        return;
    };
    let path = state.join("screen-swap-switcher.json");
    let temporary = path.with_extension("tmp");
    let (sender, mut receiver) = tokio::sync::watch::channel(WindowSwitch {
        id: 0,
        steps: 0,
        action: "cancel",
        selection: None,
        anchor: None,
    });
    WINDOW_SWITCH.set(Some(sender));
    tokio::spawn(async move {
        loop {
            let request = *receiver.borrow_and_update();
            if let Ok(data) = serde_json::to_vec(&request) {
                let _ = std::fs::write(&temporary, data)
                    .and_then(|()| std::fs::rename(&temporary, &path));
            }
            if receiver.changed().await.is_err() {
                break;
            }
        }
    });
}

fn publish_switch(chord: SwitchChord, action: &'static str) {
    WINDOW_SWITCH.with_borrow(|sender| {
        if let Some(sender) = sender {
            sender.send_replace(WindowSwitch {
                id: chord.id,
                steps: chord.steps,
                action,
                selection: None,
                anchor: None,
            });
        }
    });
}

pub fn selection_overlay(selection: Option<Rect>, anchor: Option<(i32, i32)>) {
    WINDOW_SWITCH.with_borrow(|sender| {
        if let Some(sender) = sender {
            sender.send_replace(WindowSwitch {
                id: switch_id(),
                steps: 0,
                action: "region",
                selection: selection.map(|r| [r.x, r.y, r.width, r.height]),
                anchor,
            });
        }
    });
}

static OUTPUT_DESKTOP: std::sync::Mutex<Option<Rect>> = std::sync::Mutex::new(None);

pub fn initialize(_capture: bool) -> Result<()> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    Ok(())
}

pub fn cursor_position() -> Option<(i32, i32)> {
    let mut cursor = POINT::default();
    (unsafe { GetCursorPos(&mut cursor) } != 0).then_some((cursor.x, cursor.y))
}

pub fn displays() -> Vec<crate::shared::Display> {
    unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> i32 {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) } != 0 {
            let length = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            let id = String::from_utf16_lossy(&info.szDevice[..length]);
            let rect = info.monitorInfo.rcMonitor;
            let label = format!(
                "{} · {} × {}",
                id.trim_start_matches(r"\\.\"),
                rect.right - rect.left,
                rect.bottom - rect.top
            );
            unsafe { &mut *(out as *mut Vec<crate::shared::Display>) }.push(
                crate::shared::Display {
                    id,
                    label,
                    native_id: None,
                    bounds: Some(Rect {
                        x: rect.left,
                        y: rect.top,
                        width: rect.right - rect.left,
                        height: rect.bottom - rect.top,
                    }),
                },
            );
        }
        1
    }
    let mut displays = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(collect),
            (&mut displays as *mut Vec<_>) as LPARAM,
        );
    }
    displays
}

pub fn bounds() -> Result<Rect> {
    let rect = unsafe {
        Rect {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    };
    if rect.width <= 0 || rect.height <= 0 {
        bail!("no Windows desktop is available");
    }
    Ok(rect)
}

static STOP_CAPTURE: AtomicBool = AtomicBool::new(false);

pub fn request_capture_stop() {
    STOP_CAPTURE.store(true, Ordering::Release);
}

// GetCursorInfo still reports a visible cursor while magnification hides
// it. Give the video encoder an immediate signal before any parking warp.
fn set_video_cursor(visible: bool) {
    let event = VIDEO_CURSOR.get();
    if event.is_null() || VIDEO_VISIBLE.get() == visible {
        return;
    }
    let ok = unsafe {
        if visible {
            SetEvent(event)
        } else {
            ResetEvent(event)
        }
    };
    if ok != 0 {
        VIDEO_VISIBLE.set(visible);
    }
}

// Hide before warping to the center. The OS pointer stays usable for relative
// input, and no cursor shapes or user preferences need to be replaced.
fn hide_pointer(hidden: bool) {
    if hidden == POINTER_HIDDEN.get() || !MAG_READY.get() {
        return;
    }
    if unsafe { MagShowSystemCursor(i32::from(!hidden)) } != 0 {
        POINTER_HIDDEN.set(hidden);
    } else {
        eprintln!(
            "could not update cursor visibility: {}",
            std::io::Error::last_os_error()
        );
    }
}

pub fn run_capture(controller: Controller) -> Result<()> {
    start_window_switch();
    let mut cursor = POINT { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut cursor);
    }
    PREVIOUS.set((cursor.x, cursor.y));
    CONTROL.with(|control| *control.borrow_mut() = Some(controller));
    unsafe {
        let module = GetModuleHandleW(null());
        let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), module, 0);
        if keyboard.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), module, 0);
        if mouse.is_null() {
            let error = std::io::Error::last_os_error();
            UnhookWindowsHookEx(keyboard);
            return Err(error.into());
        }
        let timer = SetTimer(null_mut(), 0, 100, None);
        let event = CreateEventW(
            null(),
            1,
            0,
            windows_sys::core::w!("Local\\OneKeyboardOneMouse.VideoCursor"),
        );
        if !event.is_null() {
            ResetEvent(event);
            VIDEO_CURSOR.set(event);
            VIDEO_VISIBLE.set(false);
        } else {
            eprintln!(
                "could not signal video cursor visibility: {}",
                std::io::Error::last_os_error()
            );
        }
        MAG_READY.set(timer != 0 && MagInitialize() != 0);
        if !MAG_READY.get() {
            eprintln!("system pointer hiding unavailable");
        }
        let mut message = MSG::default();
        let status = loop {
            let status = GetMessageW(&mut message, null_mut(), 0, 0);
            if status <= 0 {
                break status;
            }
            if message.message == WM_TIMER && message.hwnd.is_null() && message.wParam == timer {
                if STOP_CAPTURE.load(Ordering::Acquire) {
                    break 0;
                }
                if POINTER_HIDDEN.get() {
                    let hidden = CONTROL.with_borrow_mut(|slot| {
                        slot.as_mut().is_some_and(Controller::check_hidden_cursor)
                    });
                    if hidden {
                        // A previous receiver can restore the system pointer
                        // when it is disposed during a role change.
                        MagShowSystemCursor(0);
                    } else {
                        set_video_cursor(false);
                        hide_pointer(false);
                    }
                }
                continue;
            }
            TranslateMessage(&message);
            DispatchMessageW(&message);
        };
        if timer != 0 {
            KillTimer(null_mut(), timer);
        }
        hide_pointer(false);
        let event = VIDEO_CURSOR.replace(null_mut());
        if !event.is_null() {
            ResetEvent(event);
            CloseHandle(event);
        }
        if MAG_READY.replace(false) {
            MagUninitialize();
        }
        UnhookWindowsHookEx(mouse);
        UnhookWindowsHookEx(keyboard);
        route(Physical::CaptureLost);
        if status == -1 {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    Ok(())
}

fn route(event: Physical) -> bool {
    CONTROL.with(|control| {
        control
            .try_borrow_mut()
            .ok()
            .and_then(|mut slot| {
                slot.as_mut().map(|controller| {
                    let suppressed = controller.handle(event);
                    set_video_cursor(controller.stream_cursor());
                    hide_pointer(controller.hide_host_cursor());
                    suppressed
                })
            })
            .unwrap_or(false)
    })
}

fn volume_usage(virtual_key: u16) -> Option<u16> {
    match virtual_key {
        VK_VOLUME_MUTE => Some(VOLUME_MUTE),
        VK_VOLUME_UP => Some(VOLUME_UP),
        VK_VOLUME_DOWN => Some(VOLUME_DOWN),
        _ => None,
    }
}

fn is_capturable_key(event: &KBDLLHOOKSTRUCT) -> bool {
    if event.flags & LLKHF_INJECTED == 0 {
        return true;
    }
    // Windows translates HID consumer volume reports into injected extended keys
    // with no scan code. Leave other injected keys and our own playback alone.
    if event.dwExtraInfo == OKOM_KEY_MARK || event.dwExtraInfo == START_REPLAY_MARK {
        return false;
    }
    if matches!(event.vkCode as u16, VK_LWIN | VK_RWIN) {
        return event.flags & LLKHF_LOWER_IL_INJECTED == 0;
    }
    event.scanCode == 0
        && event.flags & (LLKHF_EXTENDED | LLKHF_LOWER_IL_INJECTED) == LLKHF_EXTENDED
        && volume_usage(event.vkCode as u16).is_some()
}

fn switch_id() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |elapsed| elapsed.as_micros() as u64)
}

fn windows_is_projected(injected_from_peer: bool) -> bool {
    CONTROL.with_borrow(|controller| {
        controller
            .as_ref()
            .is_some_and(|controller| controller.quiet_window_switching(injected_from_peer))
    })
}

fn projected_start(event: &KBDLLHOOKSTRUCT, down: bool, injected_from_peer: bool) -> bool {
    if event.dwExtraInfo == START_REPLAY_MARK || event.flags & LLKHF_LOWER_IL_INJECTED != 0 {
        return false;
    }
    let pending = START_KEY.get();
    let key = event.vkCode as u16;
    if key != 0 && WIN_SHORTCUT.get() == key {
        if !down {
            WIN_SHORTCUT.set(0);
        }
        return true;
    }
    if key != 0 && SHELL_KEY.get() == key {
        if !down {
            SHELL_KEY.set(0);
        }
        return true;
    }
    if down
        && pending != 0
        && matches!(key, VK_TAB | 0x53)
        && windows_is_projected(injected_from_peer)
        && unsafe { GetAsyncKeyState(VK_SHIFT.into()) } >= 0
        && unsafe { GetAsyncKeyState(VK_CONTROL.into()) } >= 0
    {
        // Neither the delayed Win modifier nor this key has reached the
        // shell. Keep the corresponding Win-up from opening Start as well.
        START_KEY.set(0);
        WIN_SHORTCUT.set(pending);
        SHELL_KEY.set(key);
        open_projected(if key == VK_TAB { "tasks" } else { "search" });
        return true;
    }
    if down
        && key == VK_ESCAPE
        && pending == 0
        && unsafe { GetAsyncKeyState(VK_CONTROL.into()) } < 0
        && unsafe { GetAsyncKeyState(VK_SHIFT.into()) } >= 0
        && windows_is_projected(injected_from_peer)
    {
        SHELL_KEY.set(key);
        open_projected("apps");
        return true;
    }
    if matches!(key, VK_LWIN | VK_RWIN) {
        if !down && pending == key {
            START_KEY.set(0);
            open_projected("apps");
            return true;
        }
        if down && (pending == key || (pending == 0 && windows_is_projected(injected_from_peer))) {
            START_KEY.set(key);
            return true;
        }
    }
    if pending == 0 || !down {
        return false;
    }
    START_KEY.set(0);
    // Replay the saved modifier and this key together to preserve ordinary Win shortcuts.
    let key_input = |vk, scan, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: START_REPLAY_MARK,
            },
        },
    };
    let mut flags = if event.flags & LLKHF_EXTENDED != 0 {
        KEYEVENTF_EXTENDEDKEY
    } else {
        0
    };
    let (vk, scan) = if event.scanCode == 0 {
        (key, 0)
    } else {
        flags |= KEYEVENTF_SCANCODE;
        (0, event.scanCode as u16)
    };
    let inputs = [key_input(pending, 0, 0), key_input(vk, scan, flags)];
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        ) == inputs.len() as u32
    }
}

unsafe extern "system" fn keyboard_hook(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 {
        let event = unsafe { &*(data as *const KBDLLHOOKSTRUCT) };
        let down = matches!(message as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let injected = event.flags & LLKHF_INJECTED != 0;
        let ours = !injected || event.dwExtraInfo == OKOM_KEY_MARK;
        let mut chord = SWITCH_CHORD.get();
        if ours && event.vkCode == u32::from(VK_ESCAPE) && (chord.id != 0 || chord.cancel) {
            // The projected Alt+Tab picker consumes this key. Keep the local
            // emergency hold working without sending a second Esc to the app.
            if !injected {
                CONTROL.with(|slot| {
                    if let Ok(mut slot) = slot.try_borrow_mut()
                        && let Some(controller) = slot.as_mut()
                    {
                        controller.escape_button(down);
                    }
                });
            }
            if down && chord.id != 0 {
                publish_switch(chord, "cancel");
            }
            chord.id = 0;
            chord.cancel = down;
            SWITCH_CHORD.set(chord);
            return 1;
        }
        if is_capturable_key(event) {
            let scan = event.scanCode as u16
                | if event.flags & LLKHF_EXTENDED != 0 {
                    0x100
                } else {
                    0
                };
            let key = match event.vkCode as u16 {
                VK_ESCAPE => Some(41),
                VK_PAUSE => Some(72),
                VK_NUMLOCK => Some(83),
                VK_LWIN => Some(227),
                VK_RWIN => Some(231),
                // Extended function keys can arrive without a useful scan code.
                key @ VK_F13..=VK_F24 => Some(104 + key - VK_F13),
                virtual_key => volume_usage(virtual_key).or_else(|| {
                    KEYS.iter()
                        .find(|(_, win, _)| *win == scan)
                        .map(|&(id, _, _)| id)
                }),
            };
            let physical = match key {
                Some(code) => Physical::Key { code, down },
                None => Physical::UnmappedKey { down },
            };
            if route(physical) && !(chord.tab && !down && event.vkCode == u32::from(VK_TAB)) {
                if !down && START_KEY.get() == event.vkCode as u16 {
                    START_KEY.set(0);
                }
                return 1;
            }
        }
        if projected_start(event, down, injected && event.dwExtraInfo == OKOM_KEY_MARK) {
            return 1;
        }
        if ours
            && !down
            && matches!(event.vkCode as u16, VK_MENU | VK_LMENU | VK_RMENU)
            && chord.id != 0
        {
            publish_switch(chord, "select");
            chord.id = 0;
            SWITCH_CHORD.set(chord);
        }
        if ours && event.vkCode == u32::from(VK_TAB) {
            if !down && chord.tab {
                chord.tab = false;
                SWITCH_CHORD.set(chord);
                return 1;
            }
            if down
                && (chord.id != 0
                    || (event.flags & LLKHF_ALTDOWN != 0
                        && unsafe { GetAsyncKeyState(VK_CONTROL.into()) } >= 0
                        && windows_is_projected(injected)))
            {
                if chord.id == 0 {
                    chord.id = switch_id();
                    chord.steps = 0;
                }
                let step = if unsafe { GetAsyncKeyState(VK_SHIFT.into()) } < 0 {
                    -1
                } else {
                    1
                };
                chord.steps = chord.steps.saturating_add(step);
                chord.tab = true;
                publish_switch(chord, "show");
                SWITCH_CHORD.set(chord);
                return 1;
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, message, data) }
}

unsafe extern "system" fn mouse_hook(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 {
        let event = unsafe { &*(data as *const MSLLHOOKSTRUCT) };
        let x = event.pt.x;
        let y = event.pt.y;
        let message = message as u32;
        let injected = event.flags & LLMHF_INJECTED != 0;
        if (!injected || event.dwExtraInfo == OKOM_KEY_MARK)
            && matches!(message, WM_LBUTTONDOWN | WM_LBUTTONUP)
        {
            if message == WM_LBUTTONUP
                && let Some(action) = SHELL_CLICK.take()
            {
                if windows_is_projected(injected) && taskbar_action(event.pt) == Some(action) {
                    open_projected(action);
                }
                return 1;
            }
            if message == WM_LBUTTONDOWN
                && windows_is_projected(injected)
                && let Some(action) = taskbar_action(event.pt)
            {
                SHELL_CLICK.set(Some(action));
                return 1;
            }
        }
        if event.flags & LLMHF_INJECTED != 0 {
            // Keep the reference position in sync with synthetic warps and incoming cursor moves.
            if message == WM_MOUSEMOVE {
                PREVIOUS.set((x, y));
            }
        } else {
            let was_remote = message == WM_MOUSEMOVE
                && CONTROL.with(|controller| {
                    controller
                        .try_borrow()
                        .is_ok_and(|slot| slot.as_ref().is_some_and(Controller::park_cursor))
                });
            let detail = (event.mouseData >> 16) as i16;
            let physical = match message {
                WM_MOUSEMOVE => {
                    // Suppressed moves do not advance the desktop cursor. Each proposal
                    // is relative to the parked cursor, not the previous proposal.
                    let (old_x, old_y) = if was_remote {
                        let mut cursor = POINT { x: 0, y: 0 };
                        if unsafe { GetCursorPos(&mut cursor) } != 0 {
                            (cursor.x, cursor.y)
                        } else {
                            PREVIOUS.get()
                        }
                    } else {
                        PREVIOUS.replace((x, y))
                    };
                    Some(Physical::Motion {
                        x,
                        y,
                        dx: x - old_x,
                        dy: y - old_y,
                    })
                }
                WM_MOUSEWHEEL => Some(Physical::Scroll { x: 0, y: detail }),
                WM_MOUSEHWHEEL => Some(Physical::Scroll { x: detail, y: 0 }),
                WM_LBUTTONDOWN | WM_LBUTTONUP => Some(Physical::Button {
                    button: Button::Left,
                    down: message == WM_LBUTTONDOWN,
                }),
                WM_RBUTTONDOWN | WM_RBUTTONUP => Some(Physical::Button {
                    button: Button::Right,
                    down: message == WM_RBUTTONDOWN,
                }),
                WM_MBUTTONDOWN | WM_MBUTTONUP => Some(Physical::Button {
                    button: Button::Middle,
                    down: message == WM_MBUTTONDOWN,
                }),
                WM_XBUTTONDOWN | WM_XBUTTONUP => Some(Physical::Button {
                    button: if detail as u16 == XBUTTON1 {
                        Button::Back
                    } else {
                        Button::Forward
                    },
                    down: message == WM_XBUTTONDOWN,
                }),
                _ => None,
            };
            if physical.is_some_and(route) {
                let remote = CONTROL.with(|controller| {
                    controller
                        .borrow()
                        .as_ref()
                        .is_some_and(Controller::park_cursor)
                });
                if message == WM_MOUSEMOVE && remote && !was_remote {
                    if let Ok(rect) = bounds() {
                        warp((rect.x + rect.width / 2, rect.y + rect.height / 2));
                    }
                }
                return 1;
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, message as WPARAM, data) }
}

pub fn warp((x, y): (i32, i32)) {
    if let Ok(rect) = bounds() {
        move_cursor(rect.normalize(x, y));
    }
}

fn mouse(dx: i32, dy: i32, data: u32, flags: MOUSE_EVENT_FLAGS) {
    submit(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: OKOM_KEY_MARK,
            },
        },
    });
}

fn submit(input: INPUT) {
    unsafe {
        SendInput(1, &input, size_of::<INPUT>() as i32);
    }
}

pub fn inject(event: Event) {
    match event {
        Event::Move(pos) | Event::Enter { position: pos, .. } => {
            let mut target = OUTPUT_DESKTOP.lock().unwrap();
            if let Event::Enter { desktop, .. } = event {
                *target = if desktop {
                    None
                } else {
                    crate::config::state_dir()
                        .ok()
                        .and_then(|state| crate::swap::target_display(&state))
                };
            }
            let position = target
                .and_then(|rect| {
                    let (x, y) = rect.project(pos);
                    bounds().ok().map(|desktop| desktop.normalize(x, y))
                })
                .unwrap_or(pos);
            move_cursor(position);
        }
        Event::Key { code, down } => {
            let virtual_key = match code {
                72 => Some(VK_PAUSE),
                VOLUME_MUTE => Some(VK_VOLUME_MUTE),
                VOLUME_UP => Some(VK_VOLUME_UP),
                VOLUME_DOWN => Some(VK_VOLUME_DOWN),
                _ => None,
            };
            if let Some(w_vk) = virtual_key {
                submit(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: w_vk,
                            wScan: 0,
                            dwFlags: if down { 0 } else { KEYEVENTF_KEYUP },
                            time: 0,
                            dwExtraInfo: OKOM_KEY_MARK,
                        },
                    },
                });
                return;
            }
            if let Some(&(_, scan, _)) = KEYS.iter().find(|(id, _, _)| *id == code) {
                let mut flags = KEYEVENTF_SCANCODE;
                if !down {
                    flags |= KEYEVENTF_KEYUP;
                }
                if scan & 0x100 != 0 {
                    flags |= KEYEVENTF_EXTENDEDKEY;
                }
                submit(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: 0,
                            wScan: scan & 0xff,
                            dwFlags: flags,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                });
            }
        }
        Event::Button { button, down } => {
            let (press, release, data) = match button {
                Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
                Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
                Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
                Button::Back => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON1.into()),
                Button::Forward => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON2.into()),
            };
            mouse(0, 0, data, if down { press } else { release });
        }
        Event::Scroll { x, y } => {
            if x != 0 {
                mouse(0, 0, i32::from(x) as u32, MOUSEEVENTF_HWHEEL);
            }
            if y != 0 {
                mouse(0, 0, i32::from(y) as u32, MOUSEEVENTF_WHEEL);
            }
        }
        Event::Leave | Event::Wake | Event::Heartbeat | Event::Capture { .. } => {}
    }
}

fn move_cursor(pos: crate::input::Position) {
    mouse(
        pos.x.into(),
        pos.y.into(),
        0,
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projected_buttons_use_real_screen_coordinates_and_leave_gaps_alone() {
        let buttons: TaskbarButtons = serde_json::from_str(
            r#"{
            "start":{"x":584,"y":1032,"width":45,"height":48},
            "search":{"x":631,"y":1040,"width":220,"height":32},
            "tasks":{"x":853,"y":1032,"width":44,"height":48}
        }"#,
        )
        .unwrap();
        let hit = |x, y| buttons.action(POINT { x, y });
        assert_eq!(hit(584, 1032), Some("apps"));
        assert_eq!(hit(628, 1079), Some("apps"));
        assert_eq!(hit(629, 1079), None);
        assert_eq!(hit(631, 1039), None);
        assert_eq!(hit(710, 1050), Some("search"));
        assert_eq!(hit(893, 1052), Some("tasks"));
        assert_eq!(hit(910, 1052), None);
        assert_eq!(
            TaskbarButtons::default().action(POINT { x: 610, y: 1050 }),
            None
        );
    }

    #[test]
    fn accepts_windows_consumer_volume_keys_without_recapturing_playback() {
        let mut event = KBDLLHOOKSTRUCT {
            vkCode: u32::from(VK_VOLUME_DOWN),
            scanCode: 0,
            flags: LLKHF_INJECTED | LLKHF_EXTENDED,
            time: 0,
            dwExtraInfo: 0,
        };
        assert!(is_capturable_key(&event));
        event.flags |= LLKHF_UP;
        assert!(is_capturable_key(&event));
        event.dwExtraInfo = OKOM_KEY_MARK;
        assert!(!is_capturable_key(&event));
        event.dwExtraInfo = 0;
        event.flags |= LLKHF_LOWER_IL_INJECTED;
        assert!(!is_capturable_key(&event));
        event.flags &= !LLKHF_LOWER_IL_INJECTED;
        event.vkCode = u32::from(VK_RETURN);
        assert!(!is_capturable_key(&event));
        event.flags = 0;
        assert!(is_capturable_key(&event));
    }
}

pub fn wake_display() {
    use windows_sys::Win32::System::Power::{ES_DISPLAY_REQUIRED, SetThreadExecutionState};
    if unsafe { SetThreadExecutionState(ES_DISPLAY_REQUIRED) } == 0 {
        eprintln!("display wake failed: {}", std::io::Error::last_os_error());
    } else {
        eprintln!("peer requested display wake");
    }
}
