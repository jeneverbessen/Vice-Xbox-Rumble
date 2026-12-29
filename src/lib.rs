// The test build leaves out DllMain, so everything only it reaches looks unused there.
#![cfg_attr(test, allow(dead_code))]
mod impulse;
mod debug;
mod menu;
mod pause;
mod vehicle;
mod weapon;
mod scripthook;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;
static GRIP: AtomicU32 = AtomicU32::new(0);
static START_STATUS: OnceLock<&'static str> = OnceLock::new();
mod official;
static READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SENT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

extern "system" fn output(left: u16, right: u16, active: bool) -> bool {
    let ready = READY.load(Ordering::Acquire);
    let enabled = ready && active;
    GRIP.store(
        if enabled {
            (u32::from(left) << 16) | u32::from(right)
        } else {
            0
        },
        Ordering::Release,
    );
    ACTIVE.store(active, Ordering::Release);
    if enabled {
        SENT.store(1, Ordering::Relaxed);
    }
    ready
}

/// The grips at the grip gain; each trigger the stronger of the vehicle feedback and
/// the game's own trigger rumble (`title`), at the trigger gain.
fn vehicle_motors(grip: u32, g: Levels, effects: (f64, f64), title: (f64, f64)) -> GamepadVibration {
    let mut v = mix(
        XINPUT_VIBRATION {
            wLeftMotorSpeed: (grip >> 16) as u16,
            wRightMotorSpeed: grip as u16,
        },
        g,
        0.,
        0.,
    );
    v.LeftTrigger = (effects.0.max(title.0) * g.trigger).clamp(0., 1.);
    v.RightTrigger = (effects.1.max(title.1) * g.trigger).clamp(0., 1.);
    v
}
use std::{fs, path::Path, sync::OnceLock, time::Duration};
use windows::{
    Gaming::Input::{Gamepad, GamepadVibration, IGameController, RawGameController},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize},
    core::Interface,
};
use windows_sys::Win32::UI::Input::XboxController::*;

/// What the log shows; it is rewritten only when this changes.
#[derive(Clone, Copy, PartialEq)]
struct Status {
    in_use: bool,
    accepted: bool,
    in_vehicle: bool,
    sdl_output: u8,
    seen_vehicle: bool,
    seen_trigger: bool,
    grip_sent: bool,
    gain: Levels,
    pad_id: u32,
    series_only: bool,
    title_triggers: bool,
    wheels: bool,
    grip_calls: bool,
    xinput_calls: bool,
    trigger_calls: bool,
    /// Changes of the title search, so its line in the log stays current.
    title_changes: u32,
    /// How far shot detection got, and the shots it saw.
    shot_stage: u8,
    pause_check: u8,
    shots: (u32, u32, u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Levels {
    grip: f64,
    trigger: f64,
}
fn settings(text: &str) -> Levels {
    let mut gain = Levels {
        grip: 1.0,
        trigger: 1.0,
    };
    for line in text.lines() {
        let Some((key, value)) = line.split('#').next().unwrap_or("").split_once('=') else {
            continue;
        };
        let Ok(n) = value.trim().parse::<f64>() else {
            continue;
        };
        if !n.is_finite() {
            continue;
        }
        match key.trim() {
            "LARP_RUMBLE_GAIN" => gain.grip = n.clamp(0., 3.),
            "TRIGGER_GAIN" => gain.trigger = n.clamp(0., 1.),
            _ => (),
        }
    }
    gain
}
fn mix(request: XINPUT_VIBRATION, g: Levels, lt: f64, rt: f64) -> GamepadVibration {
    let left = request.wLeftMotorSpeed as f64 / 65535.;
    let right = request.wRightMotorSpeed as f64 / 65535.;
    let peak = left.max(right) * g.trigger;
    let pull = |v: f64| {
        if v.is_finite() {
            ((v - 0.05) / 0.95).clamp(0., 1.)
        } else {
            0.
        }
    };
    GamepadVibration {
        LeftMotor: (left * g.grip).min(1.),
        RightMotor: (right * g.grip).min(1.),
        LeftTrigger: peak * pull(lt),
        RightTrigger: peak * pull(rt),
    }
}
// Wait for two matching reads so an editor can finish replacing the file.
fn poll_settings(path: &Path, last: &mut String, pending: &mut Option<String>) -> bool {
    let Ok(now) = fs::read_to_string(path) else {
        *pending = None;
        return false;
    };
    if now == *last {
        *pending = None;
        return false;
    }
    if pending.as_ref() != Some(&now) {
        *pending = Some(now);
        return false;
    }
    let mut found = false;
    for line in now.trim_start_matches('\u{feff}').lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('[') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return false;
        };
        if key.trim().ends_with("_GAIN") {
            if !value.trim().parse::<f32>().is_ok_and(f32::is_finite) {
                return false;
            }
            found = true;
        }
    }
    if !found {
        return false;
    }
    *last = now;
    *pending = None;
    true
}
static LIVE: std::sync::RwLock<Option<Levels>> = std::sync::RwLock::new(None);
fn latest(initial: Levels) -> Levels {
    (*LIVE.read().unwrap_or_else(|e| e.into_inner())).unwrap_or(initial)
}
fn refresh(text: &str) {
    SERIES_ONLY.store(series_only(text), Ordering::Relaxed);
    debug::SHOWN.store(debug::wanted(text), Ordering::Relaxed);
    let levels = settings(text);
    impulse::configure(text);
    *LIVE.write().unwrap_or_else(|e| e.into_inner()) = Some(levels);
}
/// SERIES_ONLY in the ini: 1 (default) uses only an Xbox Series X|S controller, 0 any Xbox-type pad.
static SERIES_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Vendor and product id of the single pad, `vid << 16 | pid`, 0 when there is none.
static PAD_ID: AtomicU32 = AtomicU32::new(0);
const MICROSOFT: u16 = 0x045E;
/// Xbox Series X|S controller: USB or Xbox Wireless (0x0B12) and Bluetooth (0x0B13),
/// the ids SDL lists for it.
const SERIES_PIDS: [u16; 2] = [0x0B12, 0x0B13];
fn is_series(id: u32) -> bool {
    (id >> 16) as u16 == MICROSOFT && SERIES_PIDS.contains(&(id as u16))
}
fn series_only(text: &str) -> bool {
    for line in text.lines() {
        let Some((key, value)) = line.split('#').next().unwrap_or("").split_once('=') else {
            continue;
        };
        if key.trim() == "SERIES_ONLY" {
            return value.trim() != "0";
        }
    }
    true
}
fn pad_id(pad: &Gamepad) -> u32 {
    let ids = || -> Option<u32> {
        let raw = RawGameController::FromGameController(&pad.cast::<IGameController>().ok()?).ok()?;
        Some(u32::from(raw.HardwareVendorId().ok()?) << 16 | u32::from(raw.HardwareProductId().ok()?))
    };
    ids().unwrap_or(0)
}
/// Whether the wheels' own slip has been read at least once.
fn vehicle_wheels() -> bool {
    impulse::WHEELS_READ.load(Ordering::Relaxed)
}
/// Buttons held on any connected controller, for the menu.
fn held_buttons() -> u32 {
    let Ok(pads) = Gamepad::Gamepads() else {
        return 0;
    };
    let mut held = 0;
    for i in 0..pads.Size().unwrap_or(0) {
        if let Ok(reading) = pads.GetAt(i).and_then(|p| p.GetCurrentReading()) {
            held |= reading.Buttons.0;
        }
    }
    held
}
fn single_pad() -> Option<Gamepad> {
    PAD_ID.store(0, Ordering::Relaxed);
    for slot in 0..4 {
        let mut state = XINPUT_STATE::default();
        if (unsafe { XInputGetState(slot, &mut state) } == 0) != (slot == 0) {
            return None;
        }
    }
    let pads = Gamepad::Gamepads().ok()?;
    if pads.Size().ok()? != 1 {
        return None;
    }
    let pad = pads.GetAt(0).ok()?;
    let id = pad_id(&pad);
    PAD_ID.store(id, Ordering::Relaxed);
    // Another controller keeps the game's own rumble: nothing of this mod reaches it.
    if SERIES_ONLY.load(Ordering::Relaxed) && !is_series(id) {
        return None;
    }
    Some(pad)
}
fn run() {
    // Settings live beside this DLL, in the launcher's mods folder, so the same build
    // works under LMB, Vodka and other launchers that load .dll mods. The log goes where
    // it always did: logs\XboxRumble.log beside the mods folder.
    let Some(folder) = official::own_folder() else {
        return;
    };
    let logs = folder.parent().unwrap_or(&folder).join("logs");
    let _ = fs::create_dir_all(&logs);
    let log_file = logs.join("XboxRumble.log");
    let report = |msg: &str| {
        let _ = fs::write(&log_file, format!("XboxRumble 0.11\n{msg}\n"));
    };
    report("Connecting");
    let status = match official::connect() {
        Ok(status) => status,
        Err(reason) => {
            report(reason);
            return;
        }
    };
    let _ = START_STATUS.set(status);
    ACTIVE.store(true, Ordering::Release);
    let config = folder.join("XboxRumble.ini");
    // View (Select) + B opens the settings menu.
    let menu_config = config.clone();
    let _ = std::thread::Builder::new()
        .name("XboxRumble menu".into())
        .spawn(move || {
            if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok() {
                menu::run(menu_config, held_buttons);
            }
        });
    let text = fs::read_to_string(&config).unwrap_or_default();
    let initial = text.trim_start_matches('\u{feff}');
    impulse::configure(initial);
    SERIES_ONLY.store(series_only(initial), Ordering::Relaxed);
    debug::SHOWN.store(debug::wanted(initial), Ordering::Relaxed);
    let _ = std::thread::Builder::new().name("XboxRumble debug".into()).spawn(debug::run);
    let gain = settings(initial);
    let log = |msg: &str| {
        let _ = fs::write(
            &log_file,
            format!(
                "XboxRumble 0.11 {:?}\n{}\n{}\n{msg}\n",
                latest(gain),
                official::title_status(),
                official::hooks_status()
            ),
        );
    };
    let _ = std::thread::Builder::new()
        .name("XboxRumble settings".into())
        .spawn(move || {
            let mut last = text;
            let mut pending = None;
            loop {
                std::thread::sleep(Duration::from_millis(125));
                if poll_settings(&config, &mut last, &mut pending) {
                    refresh(last.trim_start_matches('\u{feff}'));
                }
            }
        });
    if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
        log("WinRT unavailable");
        return;
    }
    let mut pad: Option<Gamepad> = None;
    let mut next = Instant::now();
    let mut previous = None;
    let mut last_status = None;
    let mut seen_vehicle = false;
    let mut seen_trigger = false;
    let mut grip_sent = false;
    loop {
        if Instant::now() >= next {
            let found = single_pad();
            if found != pad {
                READY.store(false, Ordering::Release);
                impulse::DRIVING.store(false, Ordering::Release);
                if let Some(old) = pad.take() {
                    let _ = old.SetVibration(GamepadVibration::default());
                }
                GRIP.store(0, Ordering::Release);

                previous = None;
                pad = found;
                READY.store(pad.is_some(), Ordering::Release);
            }
            next = Instant::now() + Duration::from_millis(if pad.is_some() { 2000 } else { 200 });
        }
        let gain = latest(gain);
        let mut accepted = false;
        if let Some(p) = pad.as_ref() {
            let active = ACTIVE.load(Ordering::Acquire);
            impulse::DRIVING.store(active && scripthook::hooked(), Ordering::Release);
            let levels = if active { impulse::levels() } else { None };
            let motors = vehicle_motors(
                if active { official::grip() } else { 0 },
                gain,
                levels.unwrap_or_default(),
                if active { official::title_triggers() } else { (0., 0.) },
            );
            if previous != Some(motors) && p.SetVibration(motors).is_err() {
                READY.store(false, Ordering::Release);
                impulse::DRIVING.store(false, Ordering::Release);
                log("Controller rejected vibration. Restoring native output.");
                pad = None;
                previous = None;
                continue;
            }
            grip_sent |= motors.LeftMotor > 0. || motors.RightMotor > 0.;
            debug::sent(
                [motors.LeftMotor, motors.RightMotor, motors.LeftTrigger, motors.RightTrigger],
                if active { official::title_triggers() } else { (0., 0.) },
                gain.trigger,
            );
            previous = Some(motors);
            accepted = levels.is_some();
        }
        seen_vehicle |= accepted && impulse::VEHICLE.load(Ordering::Relaxed);
        seen_trigger |=
            accepted && previous.is_some_and(|m| m.LeftTrigger > 0.0 || m.RightTrigger > 0.0);
        let state = Status {
            in_use: pad.is_some(),
            accepted,
            in_vehicle: impulse::VEHICLE.load(Ordering::Relaxed),
            sdl_output: SENT.load(Ordering::Relaxed),
            seen_vehicle,
            seen_trigger,
            grip_sent,
            gain,
            pad_id: PAD_ID.load(Ordering::Relaxed),
            series_only: SERIES_ONLY.load(Ordering::Relaxed),
            title_triggers: official::TRIGGERS_SEEN.load(Ordering::Relaxed),
            wheels: vehicle_wheels(),
            // Only whether calls arrive, not how many, so the log is not rewritten for each.
            grip_calls: official::GRIP_CALLS.load(Ordering::Relaxed) > 0,
            xinput_calls: official::XINPUT_CALLS.load(Ordering::Relaxed) > 0,
            trigger_calls: official::TRIGGER_CALLS.load(Ordering::Relaxed) > 0,
            title_changes: official::TITLE_CHANGES.load(Ordering::Acquire),
            shot_stage: weapon::STAGE.load(Ordering::Relaxed),
            pause_check: pause::STATE.load(Ordering::Relaxed),
            shots: (
                weapon::BY_CLIP.load(Ordering::Relaxed),
                weapon::BY_TIMER.load(Ordering::Relaxed),
                weapon::BY_FLAG.load(Ordering::Relaxed),
            ),
        };
        if last_status != Some(state) {
            let id = state.pad_id;
            let kind = match id {
                0 => "none or unknown",
                _ if is_series(id) => "Xbox Series X|S",
                _ if (id >> 16) as u16 == MICROSOFT => "other Microsoft controller",
                _ => "other brand",
            };
            log(&format!(
                "Controller {:04X}:{:04X} ({kind}), Series X|S only: {}. In use: {}.\nLive script readings and output: {}. In vehicle: {}. SDL output seen: {}.\nVehicle seen: {}. Vehicle trigger output accepted: {}. Grip output accepted: {}.\nGame trigger rumble seen: {}. Wheels read: {}.\nRumble calls received: SDL {}, XInput {}. SDL trigger calls received: {}.\nShooting: {}. Shots seen: {} by the clip, {} by the weapon's timer, {} by is_ped_shooting.\nPause check: {}.",
                id >> 16,
                id & 0xFFFF,
                state.series_only,
                state.in_use,
                state.accepted,
                state.in_vehicle,
                state.sdl_output,
                state.seen_vehicle,
                state.seen_trigger,
                state.grip_sent,
                state.title_triggers,
                state.wheels,
                state.grip_calls,
                state.xinput_calls,
                state.trigger_calls,
                weapon::stage_text(),
                state.shots.0,
                state.shots.1,
                state.shots.2,
                pause::state_text(),
            ));
            last_status = Some(state);
        }
        std::thread::sleep(Duration::from_millis(12));
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn live_file_save_and_recovery() {
        let path = std::env::temp_dir().join(format!(
            "rumble-{}-{}.ini",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut last = String::from("TRIGGER_GAIN=0");
        let mut pending = None;
        assert!(!super::poll_settings(&path, &mut last, &mut pending));
        for value in [
            "",
            "TRIGGER_GAIN=",
            "BRAKE_GAIN=NaN",
            "TRIGGER_GAIN=0.8\nABS_GAIN=",
        ] {
            std::fs::write(&path, value).unwrap();
            for _ in 0..2 {
                assert!(!super::poll_settings(&path, &mut last, &mut pending));
            }
        }
        assert_eq!(last, "TRIGGER_GAIN=0");
        std::fs::write(&path, "TRIGGER_GAIN=0.85 # on").unwrap();
        for expected in [false, true, false] {
            assert_eq!(
                super::poll_settings(&path, &mut last, &mut pending),
                expected
            );
        }
        assert_eq!(super::settings(&last).trigger, 0.85);
        std::fs::remove_file(path).unwrap();
    }
    use super::*;
    fn req(left: u16, right: u16) -> XINPUT_VIBRATION {
        XINPUT_VIBRATION {
            wLeftMotorSpeed: left,
            wRightMotorSpeed: right,
        }
    }
    #[test]
    fn zero_silences_all_motors() {
        let v = mix(req(0, 0), settings(""), 1., 1.);
        assert_eq!(
            [v.LeftMotor, v.RightMotor, v.LeftTrigger, v.RightTrigger],
            [0.; 4]
        );
    }
    #[test]
    fn grip_gain_clamps_and_preserves_balance() {
        let v = mix(req(21845, 65535), settings("LARP_RUMBLE_GAIN=1.5"), 0., 0.);
        assert_eq!(
            [v.LeftMotor, v.RightMotor, v.LeftTrigger, v.RightTrigger],
            [0.5, 1., 0., 0.]
        );
    }
    #[test]
    fn triggers_follow_pull_and_original_level() {
        let a = mix(
            req(0, 65535),
            settings("LARP_RUMBLE_GAIN = 3\nTRIGGER_GAIN=0.45"),
            1.,
            0.04,
        );
        assert_eq!([a.LeftTrigger, a.RightTrigger], [0.45, 0.]);
        let b = mix(req(21845, 0), settings("TRIGGER_GAIN=0.6"), 0., 1.);
        assert!((b.RightTrigger - 0.2).abs() < 0.00001);
        assert_eq!(b.LeftTrigger, 0.);
    }
    #[test]
    fn config_limits_and_invalid_values() {
        assert_eq!(
            settings("LARP_RUMBLE_GAIN=NaN\nTRIGGER_GAIN=-inf"),
            settings("")
        );
        assert_eq!(
            settings("LARP_RUMBLE_GAIN = 4 # max\nTRIGGER_GAIN=-1"),
            Levels {
                grip: 3.,
                trigger: 0.
            }
        );
    }
    #[test]
    fn lmb_routing() {
        assert!(!output(123, 456, true));
        READY.store(true, Ordering::Release);
        assert!(output(123, 456, true));
        assert_eq!(GRIP.load(Ordering::Acquire), (123 << 16) | 456);
        assert!(output(123, 456, false));
        assert_eq!(GRIP.load(Ordering::Acquire), 0);
        refresh("TRIGGER_GAIN=0.25\nBRAKE_GAIN=0.19");
        assert_eq!(impulse::current_brake(), 0.19);
        assert_eq!(latest(settings("")).trigger, 0.25);
    }
    #[test]
    fn motor_channels_are_independent() {
        let v = vehicle_motors(0xFFFF0000, settings(""), (0.25, 0.6), (0., 0.));
        assert_eq!(
            [v.LeftMotor, v.RightMotor, v.LeftTrigger, v.RightTrigger],
            [1., 0., 0.25, 0.6]
        );
        let v = vehicle_motors(0, settings("TRIGGER_GAIN=0.5"), (0.4, 0.2), (0.1, 0.8));
        assert_eq!([v.LeftTrigger, v.RightTrigger], [0.2, 0.4]);
    }
}
