//! Debug overlay: a small window above the game, at the top right, that shows what
//! goes to the controller's four motors and, for each trigger, every effect and how
//! strong it is now. On one trigger only the strongest effect counts; it is marked.
//!
//! On with `DEBUG_OVERLAY = 1` in the ini or "Debug overlay" in the settings menu.
//! Like the menu it never takes focus, lets the mouse through, and shows over a
//! borderless or windowed game, not over exclusive fullscreen.

use crate::menu::{fill, rgb, text, wide};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, DT_LEFT, DT_RIGHT,
        DeleteDC, DeleteObject, EndPaint, GetMonitorInfoW, HDC, InvalidateRect, MONITOR_DEFAULTTOPRIMARY,
        MONITORINFO, MonitorFromWindow, PAINTSTRUCT, SRCCOPY, SelectObject, SetBkMode, TRANSPARENT,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetForegroundWindow, HWND_TOPMOST, LWA_ALPHA, MSG,
        PM_REMOVE, PeekMessageW, RegisterClassW, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
        SetLayeredWindowAttributes, SetWindowPos, ShowWindow, TranslateMessage, WM_ERASEBKGND, WM_PAINT,
        WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
        WS_POPUP,
    },
};

/// Whether the overlay should show (DEBUG_OVERLAY).
pub(crate) static SHOWN: AtomicBool = AtomicBool::new(false);

/// DEBUG_OVERLAY in the ini text: 1 shows the overlay; off when the line is missing.
pub(crate) fn wanted(text: &str) -> bool {
    for line in text.lines() {
        let Some((key, value)) = line.split('#').next().unwrap_or("").split_once('=') else {
            continue;
        };
        if key.trim() == "DEBUG_OVERLAY" {
            return value.trim() == "1";
        }
    }
    false
}

/// What the output loop sent last: the four motors (grips, LT, RT), the game's own
/// trigger rumble and the trigger gain.
#[derive(Clone, Copy, Default)]
struct Sent {
    motors: [f64; 4],
    title: (f64, f64),
    trigger_gain: f64,
}
static SENT: Mutex<Sent> = Mutex::new(Sent { motors: [0.; 4], title: (0., 0.), trigger_gain: 1. });
pub(crate) fn sent(motors: [f64; 4], title: (f64, f64), trigger_gain: f64) {
    if let Ok(mut s) = SENT.try_lock() {
        *s = Sent { motors, title, trigger_gain };
    }
}

const WIDTH: i32 = 380;
const ROW: i32 = 22;
const HEAD: i32 = 26;
/// Title, the motors, and the rows of both triggers.
const HEIGHT: i32 = 40 + HEAD + 4 * ROW + HEAD + 5 * ROW + HEAD + 10 * ROW + 12;

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            unsafe { paint(hwnd) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn rect(l: i32, t: i32, r: i32, b: i32) -> RECT {
    RECT { left: l, top: t, right: r, bottom: b }
}

/// One line: a label, a bar from 0 to 1 and the value; `win` marks the effect that
/// counts on its trigger.
unsafe fn row(dc: HDC, top: i32, label: &str, value: f64, win: bool) {
    let (on, off) = (rgb(235, 235, 235), rgb(130, 130, 130));
    let color = if win { on } else if value > 0.0005 { rgb(190, 190, 190) } else { off };
    let mark = if win { "\u{25B6} " } else { "   " };
    unsafe {
        text(dc, &format!("{mark}{label}"), rect(12, top, 150, top + ROW), DT_LEFT, color);
        let (l, r) = (152, WIDTH - 62);
        let mid = top + ROW / 2;
        fill(dc, rect(l, mid - 4, r, mid + 4), rgb(55, 57, 62));
        let x = l + ((r - l) as f64 * value.clamp(0., 1.)) as i32;
        let bar: COLORREF = if win { rgb(16, 170, 16) } else { rgb(80, 110, 80) };
        fill(dc, rect(l, mid - 4, x, mid + 4), bar);
        text(dc, &format!("{value:.2}"), rect(r + 6, top, WIDTH - 12, top + ROW), DT_RIGHT, color);
    }
}

unsafe fn heading(dc: HDC, top: i32, label: &str) {
    unsafe { text(dc, label, rect(12, top, WIDTH - 12, top + HEAD), DT_LEFT, rgb(120, 200, 120)) };
}

/// Each row's label and level; the strongest one is marked.
unsafe fn trigger(dc: HDC, mut top: i32, rows: &[(&str, f64)]) {
    let best = rows.iter().map(|r| r.1).fold(0.0, f64::max);
    let mut marked = false;
    for &(label, value) in rows {
        let win = !marked && best > 0.0005 && value == best;
        marked |= win;
        unsafe { row(dc, top, label, value, win) };
        top += ROW;
    }
}

unsafe fn paint(hwnd: HWND) {
    let sent = SENT.lock().map(|s| *s).unwrap_or_default();
    let (parts, in_vehicle, paused) = crate::impulse::PARTS.lock().map(|p| *p).unwrap_or_default();
    // Each effect as it reaches the motor: VEHICLE_GAIN is in `parts` already.
    let t = sent.trigger_gain;
    let e = |v: f32| f64::from(v) * t;
    let kick = f64::from(crate::impulse::shot_kick()) * t;
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let screen = BeginPaint(hwnd, &mut ps);
        let dc = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, WIDTH, HEIGHT);
        let old_bitmap = SelectObject(dc, bitmap);
        let face = wide("Segoe UI");
        let font = CreateFontW(16, 0, 0, 0, 500, 0, 0, 0, 0, 0, 0, 5, 0, face.as_ptr());
        let old_font = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);

        fill(dc, rect(0, 0, WIDTH, HEIGHT), rgb(18, 20, 24));
        fill(dc, rect(0, 0, WIDTH, 3), rgb(16, 124, 16));
        let state = if paused {
            "paused: no driving feedback"
        } else if in_vehicle {
            "in a vehicle"
        } else {
            "on foot"
        };
        text(dc, "XboxRumble debug", rect(12, 8, WIDTH - 12, 32), DT_LEFT, rgb(240, 240, 240));
        text(dc, state, rect(12, 8, WIDTH - 12, 32), DT_RIGHT, rgb(150, 150, 150));

        let mut top = 40;
        heading(dc, top, "Sent to the motors");
        top += HEAD;
        let m = sent.motors;
        for (label, v) in [("Grip left", m[0]), ("Grip right", m[1]), ("Left trigger", m[2]), ("Right trigger", m[3])] {
            row(dc, top, label, v, false);
            top += ROW;
        }
        heading(dc, top, "Left trigger: effects (the marked one counts)");
        top += HEAD;
        trigger(
            dc,
            top,
            &[
                ("Brake hum", e(parts.brake)),
                ("ABS", e(parts.abs)),
                ("Impact", e(parts.impact)),
                ("Landing", e(parts.landing)),
                ("Game's own", sent.title.0 * t),
            ],
        );
        top += 5 * ROW;
        heading(dc, top, "Right trigger: effects (the marked one counts)");
        top += HEAD;
        trigger(
            dc,
            top,
            &[
                ("Wheelspin", e(parts.wheelspin)),
                ("Sliding", e(parts.sliding)),
                ("Launch", e(parts.launch)),
                ("Drift", e(parts.drift)),
                ("Gear shift", e(parts.shift)),
                ("Engine damage", e(parts.damage)),
                ("Impact", e(parts.impact)),
                ("Landing", e(parts.landing)),
                ("Shot kick", kick),
                ("Game's own", sent.title.1 * t),
            ],
        );

        BitBlt(screen, 0, 0, WIDTH, HEIGHT, dc, 0, 0, SRCCOPY);
        SelectObject(dc, old_font);
        DeleteObject(font);
        SelectObject(dc, old_bitmap);
        DeleteObject(bitmap);
        DeleteDC(dc);
        EndPaint(hwnd, &ps);
    }
}

fn create_window() -> Option<HWND> {
    let class = wide("XboxRumbleDebug");
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(window_proc);
        wc.hInstance = instance;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        let title = wide("XboxRumble debug");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            WIDTH,
            HEIGHT,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return None;
        }
        SetLayeredWindowAttributes(hwnd, 0, 225, LWA_ALPHA);
        Some(hwnd)
    }
}

/// Top right of the screen the game is on, clear of the settings menu at the top left.
fn show(hwnd: HWND) {
    unsafe {
        let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        let (x, y) = if GetMonitorInfoW(monitor, &mut info) != 0 {
            (info.rcWork.right - WIDTH - 40, info.rcWork.top + 60)
        } else {
            (60, 60)
        };
        SetWindowPos(hwnd, HWND_TOPMOST, x, y, WIDTH, HEIGHT, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

/// Runs on its own thread: shows or hides the overlay as DEBUG_OVERLAY says, and
/// redraws it twenty times a second while it shows.
pub(crate) fn run() {
    let Some(hwnd) = create_window() else {
        return;
    };
    let mut visible = false;
    loop {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let wanted = SHOWN.load(Ordering::Relaxed);
        if wanted != visible {
            visible = wanted;
            if visible {
                show(hwnd);
            } else {
                unsafe { ShowWindow(hwnd, SW_HIDE) };
            }
        }
        if visible {
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn off_unless_set_to_one() {
        assert!(!wanted(""));
        assert!(!wanted("DEBUG_OVERLAY = 0"));
        assert!(wanted("DEBUG_OVERLAY = 1 # on"));
    }
}
