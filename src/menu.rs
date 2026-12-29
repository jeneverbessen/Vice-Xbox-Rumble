//! Settings menu: View (Select) + B on the controller opens a small window that stays
//! above the game. D-pad up/down picks a setting, left/right changes it, B (or View + B
//! again) closes it. Every change is written to XboxRumble.ini and applied at once.
//!
//! The game itself has no known drawing functions in this mod, so the menu is a
//! separate always-on-top window: it never takes focus and lets the mouse through.
//! It shows over a borderless or windowed game, not over exclusive fullscreen.
//! While it is open the game sees the controller as idle: the launcher reads the pad
//! through SDL, whose button and axis reads are hooked in `official`.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW,
        CreateSolidBrush, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject,
        DrawTextW, EndPaint, FillRect, GetMonitorInfoW, HDC, InvalidateRect, MONITOR_DEFAULTTOPRIMARY,
        MONITORINFO, MonitorFromWindow, PAINTSTRUCT, SRCCOPY, SelectObject, SetBkMode, SetTextColor,
        TRANSPARENT,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetForegroundWindow, HWND_TOPMOST,
        LWA_ALPHA, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_HIDE, SWP_NOACTIVATE,
        SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, TranslateMessage,
        WM_ERASEBKGND, WM_PAINT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    },
};

/// GamepadButtons values of Windows.Gaming.Input.
const VIEW: u32 = 2;
const B: u32 = 8;
const UP: u32 = 64;
const DOWN: u32 = 128;
const LEFT: u32 = 256;
const RIGHT: u32 = 512;

/// While set, the game sees the controller as idle (see `official::gamepad_button`):
/// from opening the menu until every button is let go after it closes, so the press
/// that closes it does not reach the game either.
pub static BLOCK_INPUT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct Item {
    key: &'static str,
    label: &'static str,
    min: f64,
    max: f64,
    step: f64,
    /// The value the mod uses when the ini has no line for it.
    default: f64,
}
const fn item(key: &'static str, label: &'static str, max: f64, default: f64) -> Item {
    Item { key, label, min: 0., max, step: 0.05, default }
}
const fn toggle(key: &'static str, label: &'static str, default: f64) -> Item {
    Item { key, label, min: 0., max: 1., step: 1., default }
}
const ITEMS: [Item; 18] = [
    item("LARP_RUMBLE_GAIN", "Grips (game rumble)", 3., 1.),
    item("TRIGGER_GAIN", "Triggers overall", 1., 1.),
    item("VEHICLE_GAIN", "Driving effects overall", 2., 1.),
    toggle("WHEELS", "Read the wheels", 1.),
    item("WHEEL_DRIVE_GAIN", "Wheelspin (wheels)", 1., 0.55),
    item("WHEEL_SIDE_GAIN", "Sliding sideways (wheels)", 1., 0.35),
    item("WHEEL_ABS_GAIN", "ABS (wheels)", 1., 0.35),
    item("BRAKE_GAIN", "Braking", 1., 0.14),
    item("ABS_GAIN", "ABS (without wheels)", 1., 0.25),
    item("LAUNCH_GAIN", "Launch (without wheels)", 1., 0.45),
    item("DRIFT_GAIN", "Drift (without wheels)", 1., 0.55),
    item("SHIFT_GAIN", "Gear shifts", 1., 0.28),
    item("DAMAGE_GAIN", "Engine damage", 1., 0.22),
    item("IMPACT_GAIN", "Impact", 1., 0.60),
    item("LANDING_GAIN", "Landing", 1., 0.55),
    item("SHOOT_GAIN", "Shooting kick", 1., 0.70),
    toggle("SERIES_ONLY", "Series X|S only", 1.),
    toggle("DEBUG_OVERLAY", "Debug overlay", 0.),
];

struct Menu {
    selected: usize,
    values: [f64; ITEMS.len()],
}
static MENU: Mutex<Menu> = Mutex::new(Menu { selected: 0, values: [0.; ITEMS.len()] });

const WIDTH: i32 = 560;
const ROW: i32 = 34;
const TOP: i32 = 52;
const HEIGHT: i32 = TOP + ROW * ITEMS.len() as i32 + 44;

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub(crate) fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

/// The value of `key` in the ini text, if a line sets it.
fn read_value(text: &str, key: &str) -> Option<f64> {
    for line in text.lines() {
        let Some((k, v)) = line.split('#').next().unwrap_or("").split_once('=') else {
            continue;
        };
        if k.trim() == key {
            return v.trim().parse().ok().filter(|n: &f64| n.is_finite());
        }
    }
    None
}
/// The ini text with `key` set to `value`. A comment after the value is kept, and a
/// missing key is added at the end.
fn set_value(text: &str, key: &str, value: &str) -> String {
    let mut out = Vec::new();
    let mut done = false;
    for line in text.lines() {
        let body = line.split('#').next().unwrap_or("");
        let matches = !done && body.split_once('=').is_some_and(|(k, _)| k.trim() == key);
        if matches {
            let comment = line.find('#').map(|i| format!(" {}", &line[i..])).unwrap_or_default();
            out.push(format!("{key} = {value}{comment}"));
            done = true;
        } else {
            out.push(line.to_string());
        }
    }
    if !done {
        out.push(format!("{key} = {value}"));
    }
    out.join("\r\n") + "\r\n"
}
fn format_value(i: usize, v: f64) -> String {
    if ITEMS[i].step >= 1. {
        format!("{}", v.round() as i32)
    } else {
        format!("{v:.2}")
    }
}
fn load(config: &Path) {
    let text = fs::read_to_string(config).unwrap_or_default();
    let text = text.trim_start_matches('\u{feff}');
    let mut m = MENU.lock().unwrap_or_else(|e| e.into_inner());
    for (i, it) in ITEMS.iter().enumerate() {
        m.values[i] = read_value(text, it.key).unwrap_or(it.default).clamp(it.min, it.max);
    }
}
/// Writes the changed setting and applies the whole file at once.
fn save(config: &Path, i: usize, v: f64) {
    let text = fs::read_to_string(config).unwrap_or_default();
    let bom = text.starts_with('\u{feff}');
    let new = set_value(text.trim_start_matches('\u{feff}'), ITEMS[i].key, &format_value(i, v));
    let _ = fs::write(config, if bom { format!("\u{feff}{new}") } else { new.clone() });
    super::refresh(&new);
}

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

pub(crate) unsafe fn fill(dc: HDC, r: RECT, color: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(dc, &r, brush);
        DeleteObject(brush);
    }
}
pub(crate) unsafe fn text(dc: HDC, s: &str, mut r: RECT, flags: u32, color: COLORREF) {
    let mut w: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        SetTextColor(dc, color);
        DrawTextW(dc, w.as_mut_ptr(), w.len() as i32, &mut r, flags | DT_SINGLELINE | DT_VCENTER);
    }
}
/// Drawn into a back buffer first, so the menu never flickers.
unsafe fn paint(hwnd: HWND) {
    let (selected, values) = {
        let m = MENU.lock().unwrap_or_else(|e| e.into_inner());
        (m.selected, m.values)
    };
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let screen = BeginPaint(hwnd, &mut ps);
        let dc = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, WIDTH, HEIGHT);
        let old_bitmap = SelectObject(dc, bitmap);
        let face = wide("Segoe UI");
        let font = CreateFontW(20, 0, 0, 0, 500, 0, 0, 0, 0, 0, 0, 5, 0, face.as_ptr());
        let old_font = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);

        let rect = |l, t, r, b| RECT { left: l, top: t, right: r, bottom: b };
        fill(dc, rect(0, 0, WIDTH, HEIGHT), rgb(18, 20, 24));
        fill(dc, rect(0, 0, WIDTH, 4), rgb(16, 124, 16));
        text(dc, "XboxRumble", rect(18, 8, WIDTH - 18, TOP - 8), DT_LEFT, rgb(240, 240, 240));
        let (light, dim) = (rgb(230, 230, 230), rgb(150, 150, 150));
        for (i, it) in ITEMS.iter().enumerate() {
            let top = TOP + ROW * i as i32;
            if i == selected {
                fill(dc, rect(8, top, WIDTH - 8, top + ROW - 2), rgb(38, 48, 40));
            }
            let color = if i == selected { light } else { dim };
            text(dc, it.label, rect(18, top, 262, top + ROW - 2), DT_LEFT, color);
            let (bar_l, bar_r) = (270, WIDTH - 82);
            let mid = top + ROW / 2 - 1;
            fill(dc, rect(bar_l, mid - 3, bar_r, mid + 3), rgb(60, 62, 68));
            let part = (values[i] - it.min) / (it.max - it.min);
            let x = bar_l + ((bar_r - bar_l) as f64 * part.clamp(0., 1.)) as i32;
            let accent = if i == selected { rgb(16, 160, 16) } else { rgb(70, 120, 70) };
            fill(dc, rect(bar_l, mid - 3, x, mid + 3), accent);
            fill(dc, rect(x - 4, mid - 9, x + 4, mid + 9), color);
            let shown = if it.step >= 1. {
                (if values[i] >= 0.5 { "On" } else { "Off" }).to_string()
            } else {
                format_value(i, values[i])
            };
            text(dc, &shown, rect(bar_r + 8, top, WIDTH - 18, top + ROW - 2), DT_RIGHT, color);
        }
        text(
            dc,
            "D-pad \u{2191}\u{2193} select   \u{2190}\u{2192} adjust   B close",
            rect(18, HEIGHT - 40, WIDTH - 18, HEIGHT - 8),
            DT_LEFT,
            dim,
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
    let class = wide("XboxRumbleMenu");
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(window_proc);
        wc.hInstance = instance;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        let title = wide("XboxRumble");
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
        SetLayeredWindowAttributes(hwnd, 0, 235, LWA_ALPHA);
        Some(hwnd)
    }
}
/// Top left of the screen the game is on.
fn show(hwnd: HWND) {
    unsafe {
        let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        let (x, y) = if GetMonitorInfoW(monitor, &mut info) != 0 {
            (info.rcWork.left + 60, info.rcWork.top + 60)
        } else {
            (60, 60)
        };
        SetWindowPos(hwnd, HWND_TOPMOST, x, y, WIDTH, HEIGHT, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
}

/// Runs on its own thread. `buttons` gives the held buttons of every controller.
pub fn run(config: PathBuf, buttons: impl Fn() -> u32) {
    let Some(hwnd) = create_window() else {
        return;
    };
    let mut open = false;
    // Closed, but a button may still be held: the game keeps seeing nothing until then.
    let mut releasing = false;
    let mut before = 0u32;
    // When a held D-pad direction repeats next.
    let mut repeat_at = Instant::now();
    loop {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let now = buttons();
        let pressed = now & !before;
        // View + B opens or closes; B alone closes an open menu.
        let combo = now & (VIEW | B) == VIEW | B && pressed & (VIEW | B) != 0;
        let close = open && pressed & B != 0 && now & VIEW == 0;
        if combo || close {
            open = combo && !open;
            if open {
                BLOCK_INPUT.store(true, std::sync::atomic::Ordering::Release);
                releasing = false;
                load(&config);
                show(hwnd);
            } else {
                releasing = true;
                unsafe { ShowWindow(hwnd, SW_HIDE) };
            }
        } else if open {
            let dir = now & (UP | DOWN | LEFT | RIGHT);
            let fresh = pressed & dir != 0;
            if dir != 0 && (fresh || Instant::now() >= repeat_at) {
                repeat_at = Instant::now() + Duration::from_millis(if fresh { 350 } else { 90 });
                let changed = {
                    let mut m = MENU.lock().unwrap_or_else(|e| e.into_inner());
                    let n = ITEMS.len();
                    if dir & UP != 0 {
                        m.selected = (m.selected + n - 1) % n;
                        None
                    } else if dir & DOWN != 0 {
                        m.selected = (m.selected + 1) % n;
                        None
                    } else {
                        let i = m.selected;
                        let it = &ITEMS[i];
                        let delta = if dir & RIGHT != 0 { it.step } else { -it.step };
                        let v = ((m.values[i] + delta) / it.step).round() * it.step;
                        let v = v.clamp(it.min, it.max);
                        (v != m.values[i]).then(|| {
                            m.values[i] = v;
                            (i, v)
                        })
                    }
                };
                if let Some((i, v)) = changed {
                    save(&config, i, v);
                }
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            }
        }
        if releasing && now == 0 {
            releasing = false;
            BLOCK_INPUT.store(false, std::sync::atomic::Ordering::Release);
        }
        before = now;
        std::thread::sleep(Duration::from_millis(16));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ini_edits() {
        let text = "# header\nLARP_RUMBLE_GAIN = 0.70\nTRIGGER_GAIN = 0.85 # triggers\n";
        assert_eq!(read_value(text, "LARP_RUMBLE_GAIN"), Some(0.70));
        assert_eq!(read_value(text, "ABS_GAIN"), None);
        let out = set_value(text, "TRIGGER_GAIN", "0.50");
        assert_eq!(out, "# header\r\nLARP_RUMBLE_GAIN = 0.70\r\nTRIGGER_GAIN = 0.50 # triggers\r\n");
        let out = set_value(&out, "SERIES_ONLY", "0");
        assert!(out.ends_with("SERIES_ONLY = 0\r\n"));
        assert_eq!(read_value(&out, "SERIES_ONLY"), Some(0.));
    }
}
