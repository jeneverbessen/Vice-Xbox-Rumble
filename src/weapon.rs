//! Whether the player just fired a shot, for a kick in the right trigger.
//!
//! The functions and offsets are build 1.0.2.1's, from Darner's co-op
//! (`crates/darner-coop/rvas-1.0.2.1.json` and `detect_weapon_shot_rising_edge` in
//! `src/hook.rs`, GPL-3.0-or-later, TrustNo1): a shot is seen when the clip of the weapon
//! in hand loses a round (once for each round, automatic weapons too; its
//! `should_detect_coop_clip_shot_edge` and `read_weapon_clip_counts`), when the weapon's
//! "next shot at" time moves on, or when the game's own `is_ped_shooting` starts to
//! answer yes.
//!
//! Only used on the title's script thread after `crate::scripthook` verified the build.
//! A function is only called when its address holds committed, executable code, and
//! every read of the game's memory is a checked one (see `crate::vehicle`).

/// `is_ped_shooting(ped) -> bool`.
const IS_PED_SHOOTING: usize = 0x214_4960;
/// `get_ped_weapons(entity id) -> weapons`.
const GET_PED_WEAPONS: usize = 0x4f3_a1d0;
/// `get_current_weapon(weapons + ACTIVE_SLOT, 0) -> weapon`.
const GET_CURRENT_WEAPON: usize = 0x509_75b0;
/// `get_ped_weapon_mgr(entity id) -> manager`: the weapon in hand whose clip is read.
const GET_PED_WEAPON_MGR: usize = 0x51c_ada0;
/// In the weapon: a flag byte (bit 1: it has clips), the clips, their count and the one in use.
const CLIP_FLAGS: u64 = 0x11cb;
const CLIPS: u64 = 0x328;
const CLIP_COUNT: u64 = 0x330;
const CLIP_IN_USE: u64 = 0x338;
/// Each clip is 20 bytes, its rounds at 0x0c.
const CLIP_SIZE: u64 = 20;
const CLIP_ROUNDS: u64 = 0x0c;
/// The active slot within the ped's weapons.
const ACTIVE_SLOT: u64 = 0x1410;
/// The weapon's clock and the time its next shot may come, in ms.
const WEAPON_NOW_MS: u64 = 0x30c;
const WEAPON_NEXT_MS: u64 = 0x310;

/// Pointers below this are taken for none, as Darner does.
const LOWEST: u64 = 0x1_0000;

use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};
/// How far the last look got, for the log: see [`stage_text`].
pub(crate) static STAGE: AtomicU8 = AtomicU8::new(0);
/// Shots seen this session, by the weapon's timer and by `is_ped_shooting`.
pub(crate) static BY_CLIP: AtomicU32 = AtomicU32::new(0);
pub(crate) static BY_TIMER: AtomicU32 = AtomicU32::new(0);
pub(crate) static BY_FLAG: AtomicU32 = AtomicU32::new(0);
const NOT_LOOKED: u8 = 0;
const NO_PLAYER: u8 = 1;
const NO_CODE: u8 = 2;
const NO_WEAPONS: u8 = 3;
const NO_WEAPON_IN_HAND: u8 = 4;
const WEAPON_IN_HAND: u8 = 5;
const CLIP_READ: u8 = 6;
/// The furthest stage reached so far, so the log keeps the most telling one.
fn reached(stage: u8) {
    STAGE.fetch_max(stage, Ordering::Relaxed);
}
pub(crate) fn stage_text() -> &'static str {
    match STAGE.load(Ordering::Relaxed) {
        NOT_LOOKED => "not looked yet (SHOOT_GAIN 0, or no verified title)",
        NO_PLAYER => "no player found",
        NO_CODE => "the weapon functions are not code here",
        NO_WEAPONS => "the player's weapons not found",
        NO_WEAPON_IN_HAND => "weapons found, none in hand yet",
        WEAPON_IN_HAND => "a weapon in hand seen, its clip not read",
        _ => "a weapon in hand and its clip read",
    }
}

/// What was seen at the last tick.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Detector {
    weapon: u64,
    next_ms: u32,
    shooting: bool,
    clip_weapon: u64,
    /// Rounds in the clip at the last look; negative when none was read.
    rounds: i32,
}

impl Detector {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Whether the player fired since the last call.
    ///
    /// # Safety
    /// On the title's script thread, with `base` the verified 1.0.2.1 image.
    pub(crate) unsafe fn fired(&mut self, base: usize) -> bool {
        // SAFETY: the caller's promise; checked reads.
        let Some((ped, entity_id)) = (unsafe { crate::vehicle::local_ped(base) }) else {
            reached(NO_PLAYER);
            self.reset();
            return false;
        };
        // SAFETY: the caller's promise.
        let by_clip = unsafe { self.clip_lost_a_round(base, entity_id) };
        // SAFETY: the caller's promise.
        let by_timer = unsafe { self.next_shot_moved(base, entity_id) };
        let shooting = match code::<extern "system" fn(u64) -> u8>(base, IS_PED_SHOOTING) {
            Some(is_ped_shooting) => is_ped_shooting(ped) != 0,
            None => false,
        };
        let by_flag = shooting && !self.shooting;
        self.shooting = shooting;
        if by_clip {
            BY_CLIP.fetch_add(1, Ordering::Relaxed);
        }
        if by_timer {
            BY_TIMER.fetch_add(1, Ordering::Relaxed);
        }
        if by_flag {
            BY_FLAG.fetch_add(1, Ordering::Relaxed);
        }
        // The clip sees each round; the start of shooting is a fallback for weapons
        // without a clip, but not when the clip already counted that shot.
        by_clip || by_timer || (by_flag && self.rounds < 0)
    }

    /// The weapon in hand is the same as last time and its clip has fewer rounds:
    /// a reload or another weapon is no shot.
    ///
    /// # Safety
    /// As [`Self::fired`].
    unsafe fn clip_lost_a_round(&mut self, base: usize, entity_id: u32) -> bool {
        let (Some(get_ped_weapon_mgr), Some(get_current_weapon)) = (
            code::<extern "system" fn(u32) -> u64>(base, GET_PED_WEAPON_MGR),
            code::<extern "system" fn(u64, u32) -> u64>(base, GET_CURRENT_WEAPON),
        ) else {
            self.rounds = -1;
            return false;
        };
        let manager = if entity_id == 0 { 0 } else { get_ped_weapon_mgr(entity_id) };
        let weapon = if manager < LOWEST { 0 } else { get_current_weapon(manager + ACTIVE_SLOT, 0) };
        let rounds = if weapon < LOWEST { -1 } else { rounds_in_clip(weapon) };
        if rounds >= 0 {
            reached(CLIP_READ);
        }
        let shot = weapon >= LOWEST && weapon == self.clip_weapon && self.rounds > 0 && rounds >= 0 && rounds < self.rounds;
        self.clip_weapon = weapon;
        self.rounds = rounds;
        shot
    }

    /// The weapon in hand is the same as last time and its next shot moved later.
    ///
    /// # Safety
    /// As [`Self::fired`].
    unsafe fn next_shot_moved(&mut self, base: usize, entity_id: u32) -> bool {
        let (Some(get_ped_weapons), Some(get_current_weapon)) = (
            code::<extern "system" fn(u32) -> u64>(base, GET_PED_WEAPONS),
            code::<extern "system" fn(u64, u32) -> u64>(base, GET_CURRENT_WEAPON),
        ) else {
            reached(NO_CODE);
            return false;
        };
        if entity_id == 0 {
            reached(NO_WEAPONS);
            return false;
        }
        let weapons = get_ped_weapons(entity_id);
        if weapons < LOWEST {
            reached(NO_WEAPONS);
            self.weapon = 0;
            return false;
        }
        let weapon = get_current_weapon(weapons + ACTIVE_SLOT, 0);
        if weapon < LOWEST {
            reached(NO_WEAPON_IN_HAND);
            self.weapon = 0;
            return false;
        }
        reached(WEAPON_IN_HAND);
        let now_ms = crate::vehicle::peek::<u32>(weapon + WEAPON_NOW_MS).unwrap_or(0);
        let next_ms = crate::vehicle::peek::<u32>(weapon + WEAPON_NEXT_MS).unwrap_or(0);
        let same = self.weapon == weapon;
        let moved = same && next_ms != self.next_ms && next_ms > now_ms;
        self.weapon = weapon;
        self.next_ms = next_ms;
        moved
    }
}

/// The rounds in the clip in use of `weapon`; -1 when it has none or it cannot be read.
fn rounds_in_clip(weapon: u64) -> i32 {
    use crate::vehicle::peek;
    let read = || -> Option<i32> {
        if peek::<u8>(weapon + CLIP_FLAGS)? & 2 == 0 {
            return None;
        }
        let clips: u64 = peek(weapon + CLIPS)?;
        let count: u16 = peek(weapon + CLIP_COUNT)?;
        let in_use: u32 = peek(weapon + CLIP_IN_USE)?;
        if clips < LOWEST || in_use >= u32::from(count) {
            return None;
        }
        peek::<i32>(clips + u64::from(in_use) * CLIP_SIZE + CLIP_ROUNDS).filter(|n| (0..=9999).contains(n))
    };
    read().unwrap_or(-1)
}

/// The function at `rva` as an `F`, if committed executable code is there.
fn code<F: Copy>(base: usize, rva: usize) -> Option<F> {
    let at = base.checked_add(rva)?;
    if !crate::scripthook::is_code(at) {
        return None;
    }
    const { assert!(size_of::<F>() == size_of::<usize>()) };
    // SAFETY: `F` is a function pointer type of the same size; the address holds code.
    Some(unsafe { std::mem::transmute_copy::<usize, F>(&at) })
}
