// Darner f37cfa5, adapted from the local LMB port; the wheel slip, the eased
// feedback and its wheel gains updated to Darner 49ed215. See CREDITS.md.
mod wheels;
use crate::scripthook::{self, Native};
use std::{
    cell::RefCell,
    sync::{
        LazyLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Instant,
};
pub static DRIVING: AtomicBool = AtomicBool::new(false);
static TRIGGERS: AtomicU64 = AtomicU64::new(0);
static LAST: AtomicU64 = AtomicU64::new(0);
pub static VEHICLE: AtomicBool = AtomicBool::new(false);
/// Set once a vehicle's wheels were read, for the log.
pub static WHEELS_READ: AtomicBool = AtomicBool::new(false);
thread_local! {
    /// The feedback model, the wheels and the shots.
    static ENGINE: RefCell<(Engine, wheels::Detector, crate::weapon::Detector)> = RefCell::default();
}
/// The last shot: when (`now_ms`, 0 for none) and its kick's strength (f32 bits).
static SHOT_AT: AtomicU64 = AtomicU64::new(0);
static SHOT_STRENGTH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// The kick of one shot: full for `SHOT_HOLD_MS`, then down to nothing in `SHOT_FADE_MS`.
/// Short and square, so that the rounds of an automatic weapon (one every 60 to 100 ms)
/// are felt one by one, with a pause between them, and not as one soft hum.
const SHOT_HOLD_MS: u64 = 35;
const SHOT_FADE_MS: u64 = 25;
/// The kick at `now`, worked out by the output loop (every 12 ms) rather than at the
/// game's script updates, so its shape does not depend on the frame rate.
fn kick(now: u64) -> f32 {
    let at = SHOT_AT.load(Ordering::Acquire);
    if at == 0 || now < at {
        return 0.0;
    }
    let strength = f32::from_bits(SHOT_STRENGTH.load(Ordering::Relaxed));
    match now - at {
        t if t < SHOT_HOLD_MS => strength,
        t if t < SHOT_HOLD_MS + SHOT_FADE_MS => {
            strength * (1.0 - (t - SHOT_HOLD_MS) as f32 / SHOT_FADE_MS as f32)
        }
        _ => 0.0,
    }
}
fn now_ms() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    1 + START.elapsed().as_millis() as u64
}
pub fn levels() -> Option<(f64, f64)> {
    let then = LAST.load(Ordering::Acquire);
    if then == 0 || now_ms().saturating_sub(then) > 200 {
        return None;
    }
    let pair = TRIGGERS.load(Ordering::Relaxed);
    let right = f32::from_bits((pair >> 32) as u32).max(kick(now_ms()));
    Some((f32::from_bits(pair as u32) as f64, right.min(1.0) as f64))
}
const PLAYER_PED_ID: Native = Native {
    rva: 0x450_4480,
    hash: 0x6471_f11f_f69d_8a77,
};
const GET_VEHICLE_PED_IS_IN: Native = Native {
    rva: 0x4bf_5050,
    hash: 0xe5d1_5782_9f6b_52fe,
};
const GET_ENTITY_SPEED: Native = Native {
    rva: 0x3c0_a900,
    hash: 0x5acc_207e_0494_5aef,
};
const GET_ENTITY_SPEED_VECTOR: Native = Native {
    rva: 0x3c0_a880,
    hash: 0x95be_623a_0d24_f67e,
};
const IS_ENTITY_IN_AIR: Native = Native {
    rva: 0x3c0_ded0,
    hash: 0xb68d_ff49_7791_c813,
};
const GET_VEHICLE_ENGINE_HEALTH: Native = Native {
    rva: 0x4a8_65d0,
    hash: 0xbc4d_df7e_6f24_0053,
};

pub(crate) const NATIVES: [Native; 6] = [
    PLAYER_PED_ID,
    GET_VEHICLE_PED_IS_IN,
    GET_ENTITY_SPEED,
    GET_ENTITY_SPEED_VECTOR,
    IS_ENTITY_IN_AIR,
    GET_VEHICLE_ENGINE_HEALTH,
];

/// Calls `native` (see [`scripthook::call`]).
///
/// # Safety
/// On the script thread, after its update; functions checked in [`install`].
unsafe fn call(native: Native, args: &[u64]) -> [u64; 4] {
    // SAFETY: the caller's promise.
    unsafe { scripthook::call(native, args) }
}

fn f32_low(word: u64) -> f32 {
    f32::from_bits(word as u32)
}

/// After each script update: reads the player's vehicle and updates the
/// trigger levels the output sends.
pub(crate) fn tick() {
    if !scripthook::hooked() {
        return;
    }
    if !DRIVING.load(Ordering::Acquire) {
        ENGINE.with(|e| e.borrow_mut().0.reset());
        return;
    }
    // Paused (the pause menu or the map): LT/RT zoom the map there, so they are no
    // brake or throttle. The triggers get nothing, and the effects start afresh after.
    if crate::pause::paused(scripthook::base()) {
        ENGINE.with(|e| {
            let mut e = e.borrow_mut();
            e.0.reset();
            e.2.reset();
        });
        SHOT_AT.store(0, Ordering::Release);
        TRIGGERS.store(0, Ordering::Relaxed);
        LAST.store(now_ms(), Ordering::Release);
        publish(Parts::default(), false, true);
        return;
    }
    // SAFETY: on the script thread, after its update; functions checked.
    let sample = unsafe {
        let ped = call(PLAYER_PED_ID, &[]);
        if ped[0] == 0 && ped[1] == 0 {
            None
        } else {
            let vehicle = call(GET_VEHICLE_PED_IS_IN, &[ped[0], ped[1], 0]);
            if vehicle[0] == 0 && vehicle[1] == 0 {
                Some(Sample::default())
            } else {
                let v = [vehicle[0], vehicle[1]];
                let speed = f32_low(call(GET_ENTITY_SPEED, &v)[0]);
                let air = call(IS_ENTITY_IN_AIR, &v)[0] & 0xff != 0;
                let health = f32_low(call(GET_VEHICLE_ENGINE_HEALTH, &v)[0]);
                let local = call(GET_ENTITY_SPEED_VECTOR, &[v[0], v[1], 1]);
                let (brake, throttle) = pad_triggers();
                let now = now_ms();
                let by_wheels = CONFIG
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .is_none_or(|c| c.by_wheels);
                // The wheels' own slip; none: the feedback goes by the body's speed.
                let slip = if by_wheels {
                    let slip = ENGINE.with(|e| e.borrow_mut().1.read(scripthook::base(), throttle, brake, now));
                    if slip.is_some() {
                        WHEELS_READ.store(true, Ordering::Relaxed);
                    }
                    slip
                } else {
                    None
                };
                Some(Sample {
                    valid: true,
                    airborne: air,
                    speed,
                    local: [
                        f32_low(local[0]),
                        f32_low(local[0] >> 32),
                        f32_low(local[1]),
                    ],
                    // The title's scale is 0 to 1000; 1 or below is taken as 0 to 1.
                    engine_health: if health > 1.0 {
                        health / 1000.0
                    } else {
                        health
                    },
                    throttle,
                    brake,
                    now_ms: now,
                    slip,
                })
            }
        }
    };
    let sample = sample.unwrap_or_default();

    let config = (*CONFIG.read().unwrap_or_else(|e| e.into_inner()))
        .unwrap_or_else(|| Config::with_gain(1.0));
    let (lt, rt) = ENGINE.with(|e| e.borrow_mut().0.update(&sample, &config));
    // The overlay shows each effect as it reaches the motor: times VEHICLE_GAIN.
    let parts = ENGINE.with(|e| e.borrow().0.parts);
    let g = config.gain;
    publish(
        Parts {
            brake: parts.brake * g,
            abs: parts.abs * g,
            wheelspin: parts.wheelspin * g,
            sliding: parts.sliding * g,
            launch: parts.launch * g,
            drift: parts.drift * g,
            shift: parts.shift * g,
            damage: parts.damage * g,
            impact: parts.impact * g,
            landing: parts.landing * g,
        },
        sample.valid,
        false,
    );
    // A kick in the right trigger for each shot, on foot or in a vehicle; its shape is
    // the output loop's (see `kick`).
    ENGINE.with(|e| {
        let mut e = e.borrow_mut();
        if config.shoot_gain <= 0.0 {
            e.2.reset();
            SHOT_AT.store(0, Ordering::Release);
        // SAFETY: on the script thread after its update, the build verified.
        } else if unsafe { e.2.fired(scripthook::base()) } {
            SHOT_STRENGTH.store(config.shoot_gain.min(config.max_trigger).to_bits(), Ordering::Relaxed);
            SHOT_AT.store(now_ms(), Ordering::Release);
        }
    });

    VEHICLE.store(sample.valid, Ordering::Relaxed);
    TRIGGERS.store(
        u64::from(lt.to_bits()) | (u64::from(rt.to_bits()) << 32),
        Ordering::Relaxed,
    );
    LAST.store(now_ms(), Ordering::Release);
}
/// Brake and gas: the left and right trigger pulls of XInput slot 0.
#[cfg(windows)]
fn pad_triggers() -> (f32, f32) {
    use windows_sys::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
    let mut state: XINPUT_STATE = unsafe { std::mem::zeroed() };
    // SAFETY: a plain out struct.
    if unsafe { XInputGetState(0, &mut state) } != 0 {
        return (0.0, 0.0);
    }
    (
        f32::from(state.Gamepad.bLeftTrigger) / 255.0,
        f32::from(state.Gamepad.bRightTrigger) / 255.0,
    )
}

#[cfg(not(windows))]
fn pad_triggers() -> (f32, f32) {
    (0.0, 0.0)
}

/// One reading of the player's vehicle.
#[derive(Clone, Copy, Debug, Default)]
struct Sample {
    /// The player is in a vehicle.
    valid: bool,
    airborne: bool,
    /// m/s.
    speed: f32,
    /// Speed in the vehicle's frame: right, forward, up (m/s).
    local: [f32; 3],
    /// 0 to 1.
    engine_health: f32,
    throttle: f32,
    brake: f32,
    now_ms: u64,
    /// The wheels' own slip; none: go by the body.
    slip: Option<wheels::Slip>,
}

/// The feedback's tuning (the defaults of the model this is ported from).
#[derive(Clone, Copy, Debug)]
struct Config {
    gain: f32,
    brake_gain: f32,
    abs_freq_hz: f32,
    abs_min_brake: f32,
    abs_gain: f32,
    abs_min_decel: f32,
    abs_min_slip_deg: f32,
    launch_min_throttle: f32,
    launch_gain: f32,
    launch_min_speed: f32,
    launch_max_speed: f32,
    drift_min_angle: f32,
    drift_gain: f32,
    drift_min_speed: f32,
    wheel_drive_gain: f32,
    wheel_side_gain: f32,
    wheel_abs_gain: f32,
    /// WHEELS: read the wheels' own slip (1, the default) or go by the body only (0).
    by_wheels: bool,
    shift_gain: f32,
    damage_gain: f32,
    impact_gain: f32,
    landing_gain: f32,
    /// SHOOT_GAIN: the kick in the right trigger for each shot; 0 turns shot detection off.
    shoot_gain: f32,
    motor_floor: f32,
    max_trigger: f32,
}

static CONFIG: std::sync::RwLock<Option<Config>> = std::sync::RwLock::new(None);
pub fn configure(text: &str) {
    let parsed = Config::parse(text);
    *CONFIG.write().unwrap_or_else(|e| e.into_inner()) = Some(parsed);
}
impl Config {
    fn parse(text: &str) -> Self {
        let mut c = Self::with_gain(1.0);
        for line in text.lines() {
            let Some((key, value)) = line.split('#').next().unwrap_or("").split_once('=') else {
                continue;
            };
            let Ok(v) = value.trim().parse::<f32>() else {
                continue;
            };
            if !v.is_finite() {
                continue;
            }
            let field = match key.trim() {
                "VEHICLE_GAIN" => {
                    c.gain = v.clamp(0., 2.);
                    continue;
                }
                "WHEELS" => {
                    c.by_wheels = v != 0.;
                    continue;
                }
                "WHEEL_DRIVE_GAIN" => &mut c.wheel_drive_gain,
                "WHEEL_SIDE_GAIN" => &mut c.wheel_side_gain,
                "WHEEL_ABS_GAIN" => &mut c.wheel_abs_gain,
                "BRAKE_GAIN" => &mut c.brake_gain,
                "ABS_GAIN" => &mut c.abs_gain,
                "LAUNCH_GAIN" => &mut c.launch_gain,
                "DRIFT_GAIN" => &mut c.drift_gain,
                "SHIFT_GAIN" => &mut c.shift_gain,
                "DAMAGE_GAIN" => &mut c.damage_gain,
                "IMPACT_GAIN" => &mut c.impact_gain,
                "LANDING_GAIN" => &mut c.landing_gain,
                "SHOOT_GAIN" => &mut c.shoot_gain,
                _ => continue,
            };
            *field = v.clamp(0., 1.);
        }
        c
    }
    fn with_gain(gain: f32) -> Self {
        Self {
            gain,
            brake_gain: 0.14,
            abs_freq_hz: 15.0,
            abs_min_brake: 0.55,
            abs_gain: 0.25,
            abs_min_decel: 3.0,
            abs_min_slip_deg: 6.0,
            launch_min_throttle: 0.75,
            launch_gain: 0.45,
            launch_min_speed: 1.0,
            launch_max_speed: 22.0,
            drift_min_angle: 8.0,
            drift_gain: 0.55,
            // About 29 km/h: below it a slow vehicle that steers by its rear
            // wheels (a forklift) slides sideways at its centre in every turn.
            drift_min_speed: 8.0,
            wheel_drive_gain: 0.55,
            wheel_side_gain: 0.35,
            wheel_abs_gain: 0.35,
            by_wheels: true,
            shift_gain: 0.28,
            damage_gain: 0.22,
            impact_gain: 0.60,
            landing_gain: 0.55,
            shoot_gain: 0.70,
            motor_floor: 0.08,
            max_trigger: 1.0,
        }
    }
}

/// A pulse that fades linearly from `strength` to 0 over `[start, end)`.
#[derive(Clone, Copy, Debug, Default)]
struct Pulse {
    start: u64,
    end: u64,
    strength: f32,
}

impl Pulse {
    fn at(&self, now: u64) -> f32 {
        if self.end <= self.start || now >= self.end {
            return 0.0;
        }
        let t = (now.saturating_sub(self.start)) as f32 / (self.end - self.start) as f32;
        self.strength * (1.0 - t.clamp(0.0, 1.0))
    }

    fn start(now: u64, ms: u64, strength: f32) -> Self {
        Self {
            start: now,
            end: now + ms,
            strength,
        }
    }
}

/// Each effect's level at the last update, before `shape` (for the debug overlay).
/// On one trigger only the strongest counts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Parts {
    pub brake: f32,
    pub abs: f32,
    pub wheelspin: f32,
    pub sliding: f32,
    pub launch: f32,
    pub drift: f32,
    pub shift: f32,
    pub damage: f32,
    pub impact: f32,
    pub landing: f32,
}
/// What the overlay shows of the model: the last `Parts`, whether in a vehicle and
/// whether paused.
pub(crate) static PARTS: std::sync::Mutex<(Parts, bool, bool)> =
    std::sync::Mutex::new((Parts { brake: 0.0, abs: 0.0, wheelspin: 0.0, sliding: 0.0, launch: 0.0, drift: 0.0, shift: 0.0, damage: 0.0, impact: 0.0, landing: 0.0 }, false, false));
fn publish(parts: Parts, in_vehicle: bool, paused: bool) {
    if let Ok(mut p) = PARTS.try_lock() {
        *p = (parts, in_vehicle, paused);
    }
}
/// The kick of the last shot now, for the overlay.
pub(crate) fn shot_kick() -> f32 {
    kick(now_ms())
}

/// The vehicle feedback model: trigger levels from successive readings.
#[derive(Clone, Copy, Debug, Default)]
struct Engine {
    /// Each effect at the last update.
    parts: Parts,
    have_prev: bool,
    prev_ms: u64,
    prev_speed: f32,
    prev_forward: f32,
    prev_vertical: f32,
    a_long: f32,
    was_air: bool,
    prev_gear: u32,
    abs_phase: f32,
    damage_phase: f32,
    /// The wheels' part of each trigger, eased in and out.
    wheel_lt: f32,
    wheel_rt: f32,
    /// The right trigger's wheel part is sliding, not wheelspin (kept while it fades).
    wheel_rt_slides: bool,
    shift: Pulse,
    impact: Pulse,
    landing: Pulse,
}

/// A gear guessed from the speed (m/s), for upshift pulses.
fn gear_for_speed(speed: f32) -> u32 {
    match speed {
        s if s < 5.0 => 1,
        s if s < 12.0 => 2,
        s if s < 22.0 => 3,
        s if s < 35.0 => 4,
        _ => 5,
    }
}

const TAU: f32 = std::f32::consts::TAU;

/// How far `v` is from `onset` to `full`, 0 to 1, eased at both ends.
/// The speed (m/s) from which the driven wheels' sideways slip is felt.
const SLIDE_MIN_SPEED: f32 = 5.0;

fn eased(v: f32, onset: f32, full: f32) -> f32 {
    let t = ((v - onset) / (full - onset)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `now` moved towards `to` over `dt` seconds, with one time constant up and one down.
fn follow(now: f32, to: f32, dt: f32, up: f32, down: f32) -> f32 {
    now + (to - now) * (1.0 - (-dt / if to > now { up } else { down }).exp())
}

impl Engine {
    fn reset(&mut self) {
        *self = Self::default();
    }

    /// The left and right trigger levels for this reading.
    fn update(&mut self, s: &Sample, c: &Config) -> (f32, f32) {
        self.parts = Parts::default();
        if !s.valid {
            self.reset();
            return (0.0, 0.0);
        }
        let [lateral, forward, vertical] = s.local;
        if !self.have_prev {
            *self = Self {
                have_prev: true,
                prev_ms: s.now_ms,
                prev_speed: s.speed,
                prev_forward: forward,
                prev_vertical: vertical,
                was_air: s.airborne,
                prev_gear: gear_for_speed(s.speed),
                ..Self::default()
            };
            return (0.0, 0.0);
        }
        // The real time since the last reading, in ms; `dt` below is kept sane for the
        // smoothing, but a drop in speed only says something over a short gap.
        let gap = s.now_ms.saturating_sub(self.prev_ms);
        let mut dt = gap as f32 / 1000.0;
        if dt <= 0.0001 || dt > 0.15 {
            dt = 1.0 / 60.0;
        }
        self.prev_ms = s.now_ms;

        let speed = s.speed.max(0.0);
        let slip = lateral.abs().atan2(forward.abs().max(2.5)).to_degrees();
        let raw_long = (forward - self.prev_forward) / dt;
        self.a_long += (raw_long.clamp(-60.0, 60.0) - self.a_long) * 0.25;

        let drop = self.prev_speed - speed;
        // A crash stops the car in a moment; braking, however hard, stays near 1 g.
        // So: a drop of over 3 m/s at 4 g or more, between readings at most 100 ms
        // apart (after a hitch the drop is the braking of the whole gap).
        let decel = drop / (gap.max(1) as f32 / 1000.0);
        if !s.airborne && drop > 3.0 && gap <= 100 && decel >= 40.0 {
            self.impact = Pulse::start(s.now_ms, 250, c.impact_gain * (drop / 20.0).clamp(0.3, 1.0));
        }
        if self.was_air && !s.airborne {
            self.landing = Pulse::start(
                s.now_ms,
                180,
                c.landing_gain * (self.prev_vertical.abs() / 15.0).clamp(0.2, 1.0),
            );
        }
        let gear = gear_for_speed(speed);
        if gear > self.prev_gear && s.throttle > 0.25 {
            self.shift = Pulse::start(s.now_ms, 120, c.shift_gain * s.throttle);
        }
        self.prev_gear = gear;

        let throttle = s.throttle.clamp(0.0, 1.0);
        let brake = s.brake.clamp(0.0, 1.0);

        // Left: a light hum while braking, and ABS pulses.
        let mut lt = 0.0f32;
        if !s.airborne && brake > 0.18 && speed > 3.0 {
            lt = c.brake_gain * brake;
            self.parts.brake = lt;
        }
        // The strength of the ABS pulses: by the wheels' slip, or by how the body slows.
        let abs = if let Some(w) = &s.slip {
            let to = if !s.airborne && brake > 0.1 && speed > 3.0 { eased(w.brake, 0.08, 0.55) } else { 0.0 };
            self.wheel_lt = follow(self.wheel_lt, to, dt, 0.06, 0.12);
            if self.wheel_lt > 0.002 { c.wheel_abs_gain * self.wheel_lt } else { 0.0 }
        } else if !s.airborne
            && brake > c.abs_min_brake
            && speed > 3.0
            && (self.a_long < -c.abs_min_decel || slip > c.abs_min_slip_deg)
        {
            c.abs_gain * brake
        } else {
            0.0
        };
        if abs > 0.0 {
            self.abs_phase += TAU * c.abs_freq_hz.max(1.0) * dt;
            if self.abs_phase > TAU {
                self.abs_phase -= TAU;
            }
            let pulse = abs * (0.5 + 0.5 * self.abs_phase.sin());
            self.parts.abs = pulse;
            lt = lt.max(pulse);
        }

        // Right: launch slip, drift, upshifts and engine damage.
        let mut rt = 0.0f32;
        if let Some(w) = &s.slip {
            let mut spin = 0.0f32;
            if !s.airborne && throttle > 0.1 && w.drive > 0.0 {
                let even = ((w.drive - 0.10) / 0.75).clamp(0.0, 1.0);
                // Half as strong from 25 m/s on.
                let fast = 1.0 - 0.5 * eased(speed, 5.0, 25.0);
                spin = c.wheel_drive_gain * (0.55 * even + 0.45 * eased(w.drive, 0.10, 0.85)) * fast;
            }
            let mut side = 0.0f32;
            // Sliding starts at a smaller angle and a lower speed than the drift
            // (which goes by the body alone) and is full by 10 m/s.
            if !s.airborne && speed > SLIDE_MIN_SPEED {
                side = c.wheel_side_gain * eased(w.side, 0.15, 0.6) * (speed / 10.0).clamp(0.0, 1.0);
            }
            self.wheel_rt = follow(self.wheel_rt, spin.max(side), dt, 0.16, 0.26);
            // The fade ends: no tail that never quite reaches zero.
            if spin.max(side) == 0.0 && self.wheel_rt < 0.005 {
                self.wheel_rt = 0.0;
            }
            rt = self.wheel_rt;
            // The eased level goes to whichever of the two drives it now, and while
            // it fades to the one that drove it last.
            if spin > 0.0 || side > 0.0 {
                self.wheel_rt_slides = side > spin;
            }
            if self.wheel_rt_slides {
                self.parts.sliding = rt;
            } else {
                self.parts.wheelspin = rt;
            }
        } else {
            (self.wheel_lt, self.wheel_rt) = (0.0, 0.0);
        }
        if s.slip.is_none()
            && !s.airborne
            && throttle > c.launch_min_throttle
            && speed >= c.launch_min_speed
            && speed < c.launch_max_speed
            && self.a_long > 1.0
        {
            self.parts.launch = c.launch_gain * throttle * ((self.a_long - 1.0) / 5.0).clamp(0.0, 1.0);
            rt = rt.max(self.parts.launch);
        }
        if s.slip.is_none() && !s.airborne && speed > c.drift_min_speed && slip > c.drift_min_angle {
            let angle = ((slip - c.drift_min_angle) / (35.0 - c.drift_min_angle).max(1.0)).clamp(0.0, 1.0);
            self.parts.drift = c.drift_gain * angle * (speed / 15.0).clamp(0.0, 1.0);
            rt = rt.max(self.parts.drift);
        }
        if s.engine_health < 0.4 && throttle > 0.1 {
            self.damage_phase += TAU * 9.0 * dt;
            if self.damage_phase > TAU {
                self.damage_phase -= TAU;
            }
            self.parts.damage =
                c.damage_gain * ((0.4 - s.engine_health) / 0.4) * throttle * (0.5 + 0.5 * self.damage_phase.sin());
            rt = rt.max(self.parts.damage);
        }
        self.parts.shift = self.shift.at(s.now_ms);
        self.parts.impact = self.impact.at(s.now_ms);
        self.parts.landing = self.landing.at(s.now_ms);
        rt = rt.max(self.parts.shift);
        let both = self.parts.impact.max(self.parts.landing);
        lt = lt.max(both);
        rt = rt.max(both);

        self.prev_speed = speed;
        self.prev_forward = forward;
        self.prev_vertical = vertical;
        self.was_air = s.airborne;
        (shape(lt, c), shape(rt, c))
    }
}

/// Gain, a cut-off below 0.02, a floor the motors can be felt at, and the cap.
fn shape(v: f32, c: &Config) -> f32 {
    if v.is_nan() || v <= 0.0 || c.gain <= 0.0 {
        return 0.0;
    }
    let v = v * c.gain;
    if v < 0.02 {
        return 0.0;
    }
    v.max(c.motor_floor).clamp(0.0, c.max_trigger)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn car(ms: u64, speed: f32, forward: f32, lateral: f32, throttle: f32, brake: f32) -> Sample {
        Sample {
            valid: true,
            airborne: false,
            speed,
            local: [lateral, forward, 0.0],
            engine_health: 1.0,
            throttle,
            brake,
            now_ms: ms,
            slip: None,
        }
    }

    fn run(samples: &[Sample]) -> Vec<(f32, f32)> {
        let mut e = Engine::default();
        let c = Config::with_gain(1.0);
        samples.iter().map(|s| e.update(s, &c)).collect()
    }

    #[test]
    fn on_foot_and_the_first_reading_are_silent() {
        assert_eq!(run(&[Sample::default()]), [(0.0, 0.0)]);
        assert_eq!(run(&[car(0, 20.0, 20.0, 0.0, 1.0, 0.0)]), [(0.0, 0.0)]);
    }

    #[test]
    fn steady_cruise_is_silent() {
        let s: Vec<_> = (0..60)
            .map(|i| car(i * 16, 20.0, 20.0, 0.0, 0.3, 0.0))
            .collect();
        assert!(run(&s).iter().all(|&m| m == (0.0, 0.0)));
    }

    #[test]
    fn light_braking_hums_the_left_trigger_only() {
        let s: Vec<_> = (0..10)
            .map(|i| car(i * 16, 20.0, 20.0, 0.0, 0.0, 0.4))
            .collect();
        let last = *run(&s).last().unwrap();
        // 0.14 x 0.4 is below the floor the motor is felt at, so the floor.
        assert_eq!(last, (0.08, 0.0));
    }

    #[test]
    fn hard_braking_that_slows_the_car_pulses() {
        // 1 m/s lost per 16 ms reading: about 60 m/s² of deceleration.
        let s: Vec<_> = (0..40)
            .map(|i| car(i * 16, 30.0 - i as f32, 30.0 - i as f32, 0.0, 0.0, 1.0))
            .collect();
        let left: Vec<f32> = run(&s).iter().skip(5).map(|m| m.0).collect();
        let (lo, hi) = left
            .iter()
            .fold((f32::MAX, 0.0f32), |(a, b), &v| (a.min(v), b.max(v)));
        assert!(hi > 0.2 && hi - lo > 0.05, "ABS should pulse: {left:?}");
    }

    #[test]
    fn a_drift_rumbles_the_right_trigger() {
        let s: Vec<_> = (0..10)
            .map(|i| car(i * 16, 15.0, 10.0, 8.0, 0.5, 0.0))
            .collect();
        let last = *run(&s).last().unwrap();
        assert!(last.1 > 0.2, "{last:?}");
        assert_eq!(last.0, 0.0);
    }

    #[test]
    fn a_slow_turn_sliding_at_the_centre_is_no_drift() {
        // A rear-steered forklift turning at 6 m/s: its centre slides sideways
        // well past the drift angle, with no throttle (the game drives it).
        let s: Vec<_> = (0..30)
            .map(|i| car(i * 16, 6.0, 4.5, 4.0, 0.0, 0.0))
            .collect();
        assert!(run(&s).iter().all(|&m| m == (0.0, 0.0)), "{:?}", run(&s));
    }

    #[test]
    fn an_impact_pulses_both_and_fades() {
        let mut s: Vec<_> = (0..5)
            .map(|i| car(i * 16, 25.0, 25.0, 0.0, 0.0, 0.0))
            .collect();
        s.push(car(80, 5.0, 5.0, 0.0, 0.0, 0.0));
        s.push(car(400, 5.0, 5.0, 0.0, 0.0, 0.0));
        let out = run(&s);
        let hit = out[5];
        assert!(hit.0 > 0.5 && hit.1 > 0.5, "{hit:?}");
        assert_eq!(out[6], (0.0, 0.0), "faded after 250 ms");
    }

    #[test]
    fn gain_zero_silences_and_weak_levels_are_cut() {
        let c = Config {
            gain: 0.0,
            ..Config::with_gain(1.0)
        };
        assert_eq!(shape(0.5, &c), 0.0);
        let c = Config::with_gain(1.0);
        assert_eq!(shape(0.01, &c), 0.0);
        assert_eq!(shape(0.03, &c), 0.08, "raised to the floor");
        assert_eq!(shape(2.0, &c), 1.0);
    }

    #[test]
    fn landing_pulses_both_triggers() {
        let levels = run(&[
            car_in_air(100, 20.0, -12.0),
            car(130, 20.0, 20.0, 0.0, 0.0, 0.0),
        ]);
        assert!(levels[1].0 > 0.0 && levels[1].1 > 0.0);
    }

    fn car_in_air(ms: u64, speed: f32, vertical: f32) -> Sample {
        Sample {
            airborne: true,
            local: [0.0, speed, vertical],
            ..car(ms, speed, speed, 0.0, 0.0, 0.0)
        }
    }

    fn peak(samples: &[Sample], c: &Config) -> (f32, f32) {
        let mut e = Engine::default();
        samples.iter().map(|s| e.update(s, c)).fold((0.0, 0.0), |a, (l, r)| (a.0.max(l), a.1.max(r)))
    }

    #[test]
    fn hard_braking_is_no_impact_but_a_crash_is() {
        let c = Config::with_gain(1.0);
        let lt = |samples: &[Sample]| {
            let mut e = Engine::default();
            samples.iter().map(|s| e.update(s, &c).0).fold(0.0, f32::max)
        };
        // 30 m/s, braking at 12 m/s² (1.2 g) with no brake pedal reading, every 16 ms.
        let braking: Vec<_> = (0..40).map(|i| car(i * 16, 30.0 - 0.192 * i as f32, 30.0 - 0.192 * i as f32, 0.0, 0.0, 0.0)).collect();
        assert_eq!(lt(&braking), 0.0);
        // The same braking with a 600 ms hitch: 7 m/s gone between two readings.
        let hitch = [car(0, 30.0, 30.0, 0.0, 0.0, 0.0), car(16, 29.8, 29.8, 0.0, 0.0, 0.0), car(616, 22.6, 22.6, 0.0, 0.0, 0.0), car(632, 22.4, 22.4, 0.0, 0.0, 0.0)];
        assert_eq!(lt(&hitch), 0.0);
        // A crash: 30 to 12 m/s in one reading.
        let crash = [car(0, 30.0, 30.0, 0.0, 0.0, 0.0), car(16, 30.0, 30.0, 0.0, 0.0, 0.0), car(32, 12.0, 12.0, 0.0, 0.0, 0.0)];
        assert!(lt(&crash) > 0.3);
    }

    #[test]
    fn a_slide_fades_out_as_sliding_and_ends() {
        let c = Config::with_gain(1.0);
        let mut e = Engine::default();
        let slide = wheels::Slip { side: 0.8, ..wheels::Slip::default() };
        for i in 0..30 {
            e.update(&Sample { slip: Some(slide), ..car(i * 16, 15.0, 15.0, 4.0, 0.0, 0.0) }, &c);
        }
        assert!(e.parts.sliding > 0.0 && e.parts.wheelspin == 0.0);
        // Then standing still, no throttle: the tail is sliding, never wheelspin, and ends.
        for i in 30..300 {
            e.update(&Sample { slip: Some(wheels::Slip::default()), ..car(i * 16, 0.0, 0.0, 0.0, 0.0, 0.0) }, &c);
            assert_eq!(e.parts.wheelspin, 0.0, "reading {i}");
        }
        assert_eq!((e.parts.sliding, e.wheel_rt), (0.0, 0.0));
    }

    #[test]
    fn a_shot_is_a_short_square_kick() {
        SHOT_STRENGTH.store(0.8f32.to_bits(), Ordering::Relaxed);
        SHOT_AT.store(1000, Ordering::Release);
        assert_eq!(kick(999), 0.0);
        assert_eq!(kick(1000), 0.8);
        assert_eq!(kick(1034), 0.8);
        assert!((kick(1035 + 12) - 0.8 * (13.0 / 25.0)).abs() < 1e-6);
        assert_eq!(kick(1060), 0.0, "gone before the next round of a fast weapon");
        SHOT_AT.store(0, Ordering::Release);
        assert_eq!(kick(2000), 0.0);
    }

    #[test]
    fn the_wheels_slip_goes_before_the_bodys_speed() {
        let with = |slip: wheels::Slip, throttle: f32, brake: f32| -> Vec<Sample> {
            (0..60)
                .map(|i| Sample {
                    slip: Some(slip),
                    // Gains speed as a launch does and slides as a drift does, to the body.
                    ..car(i * 16, 10.0 + i as f32 * 0.03, 10.0 + i as f32 * 0.03, 8.0, throttle, brake)
                })
                .collect()
        };
        let c = Config::with_gain(1.0);
        let grip = wheels::Slip::default();
        assert_eq!(peak(&with(grip, 1.0, 0.0), &c), (0.0, 0.0));
        let spin = with(wheels::Slip { drive: 0.8, ..grip }, 1.0, 0.0);
        let slide = with(wheels::Slip { side: 0.8, ..grip }, 0.3, 0.0);
        let lock = with(wheels::Slip { brake: 1.0, ..grip }, 0.0, 1.0);
        for (samples, right) in [(&spin, true), (&slide, true), (&lock, false)] {
            let (l, r) = peak(samples, &c);
            assert!(if right { r > 0.15 && l == 0.0 } else { l > 0.25 && r == 0.0 }, "{l} {r}");
        }
        // The brake hum is its own gain, not the wheels'.
        let off = Config { wheel_drive_gain: 0.0, wheel_side_gain: 0.0, wheel_abs_gain: 0.0, brake_gain: 0.0, ..c };
        for samples in [&spin, &slide, &lock] {
            assert_eq!(peak(samples, &off), (0.0, 0.0));
        }
    }
}
#[cfg(test)]
mod tuning_tests {
    use super::*;
    #[test]
    fn packaged_config_matches_darner() {
        let c = Config::parse(include_str!("../XboxRumble.ini"));
        assert_eq!(
            [
                c.gain,
                c.brake_gain,
                c.abs_gain,
                c.launch_gain,
                c.drift_gain,
                c.shift_gain,
                c.damage_gain,
                c.impact_gain,
                c.landing_gain
            ],
            [1., 0.14, 0.25, 0.45, 0.55, 0.28, 0.22, 0.60, 0.55]
        );
    }
    #[test]
    fn adjust_gains_independently() {
        let w = Config::parse("WHEEL_DRIVE_GAIN=0.9\nWHEEL_ABS_GAIN=2\nWHEELS=0");
        assert_eq!([w.wheel_drive_gain, w.wheel_side_gain, w.wheel_abs_gain], [0.9, 0.35, 1.]);
        assert!(!w.by_wheels && Config::parse("").by_wheels);
        assert_eq!(Config::parse("").shoot_gain, 0.7);
        assert_eq!(Config::parse("SHOOT_GAIN = 2").shoot_gain, 1.0);
        assert_eq!(Config::parse("SHOOT_GAIN=0").shoot_gain, 0.0);
        let c = Config::parse("BRAKE_GAIN=0.1\nABS_GAIN=-1\nDRIFT_GAIN=nan\nVEHICLE_GAIN=3");
        assert_eq!(
            [c.brake_gain, c.abs_gain, c.drift_gain, c.gain],
            [0.1, 0., 0.55, 2.]
        );
    }
}
#[cfg(test)]
pub fn current_brake() -> f32 {
    CONFIG.read().unwrap().unwrap().brake_gain
}
