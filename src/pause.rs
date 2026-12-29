//! Whether the game is paused (the pause menu or the map). The script update keeps
//! running there and LT/RT zoom the map, so those pulls must not count as braking or
//! throttle: while paused the triggers get no driving feedback.
//!
//! From ImpulseTriggersVI (okone1995, GPL-3.0; commit 00aeb62 "Fix pause/map LT
//! haptics", `src/wheel_telemetry.cpp`): build 1.0.2.1's "is paused" function at
//! 0x4F7B6A0 is `cmp byte [rip+disp32], 0; setne al; ret`, so the flag it tests is at
//! the end of that first instruction plus its displacement. The bytes are checked
//! first; with any others there is no pause check and nothing else changes.

use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

/// The function's code, displacement included, as in build 1.0.2.1.
const IS_PAUSED: usize = 0x4F7_B6A0;
const IS_PAUSED_CODE: [u8; 11] = [0x80, 0x3d, 0xd1, 0xab, 0x4c, 0x02, 0x00, 0x0f, 0x95, 0xc0, 0xc3];
/// `cmp byte [rip+disp32], imm8` is 7 bytes, its displacement at 2.
const CMP_LEN: usize = 7;
const DISP_AT: usize = 2;

/// The flag's address once found; 0 before.
static FLAG: AtomicUsize = AtomicUsize::new(0);
/// For the log: 0 not looked yet, 1 found, 2 not this build's code.
pub(crate) static STATE: AtomicU8 = AtomicU8::new(0);
const FOUND: u8 = 1;
const NOT_FOUND: u8 = 2;

pub(crate) fn state_text() -> &'static str {
    match STATE.load(Ordering::Relaxed) {
        FOUND => "on",
        NOT_FOUND => "off (the pause function is not build 1.0.2.1's here)",
        _ => "not looked yet",
    }
}

/// The flag's address in the image at `base`, checked once.
fn flag(base: usize) -> Option<usize> {
    match FLAG.load(Ordering::Relaxed) {
        0 if STATE.load(Ordering::Relaxed) == NOT_FOUND => return None,
        0 => {}
        at => return Some(at),
    }
    let code: Option<[u8; 11]> = crate::vehicle::peek((base + IS_PAUSED) as u64);
    if code != Some(IS_PAUSED_CODE) {
        STATE.store(NOT_FOUND, Ordering::Relaxed);
        return None;
    }
    let disp = i32::from_le_bytes([
        IS_PAUSED_CODE[DISP_AT],
        IS_PAUSED_CODE[DISP_AT + 1],
        IS_PAUSED_CODE[DISP_AT + 2],
        IS_PAUSED_CODE[DISP_AT + 3],
    ]);
    let at = (base + IS_PAUSED + CMP_LEN).checked_add_signed(disp as isize)?;
    FLAG.store(at, Ordering::Relaxed);
    STATE.store(FOUND, Ordering::Relaxed);
    Some(at)
}

/// Whether the game is paused; false when that cannot be told.
pub(crate) fn paused(base: usize) -> bool {
    if base == 0 {
        return false;
    }
    flag(base).and_then(|at| crate::vehicle::peek::<u8>(at as u64)).is_some_and(|v| v != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_flag_is_at_the_end_of_the_compare_plus_its_displacement() {
        let disp = 0x024c_abd1usize;
        assert_eq!(0x1_4000_0000 + IS_PAUSED + CMP_LEN + disp, 0x1_4000_0000 + 0x744_6278);
        // No title, no pause.
        assert!(!paused(0));
    }
}
