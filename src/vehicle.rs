//! The vehicle the player is in, read from build 1.0.2.1's own tables, for the
//! wheel slip in `crate::impulse::wheels`. Only used once `crate::scripthook` has
//! verified the title's live code, so every address below is that build's.
//!
//! Ported from Darner 49ed215 (`crates/darner-hle/src/vehicle.rs`, GPL-3.0-or-later,
//! TrustNo1): only the parts the wheels need. See CREDITS.md.
//!
//! Every read goes through `ReadProcessMemory` (as the wheels' own reads do), not a
//! plain load: a pointer to a vehicle that has just gone away then only fails the
//! read, where a load would crash the game on its script thread.

// The functions keep their `unsafe` contract (a 1.0.2.1 base) though their reads
// are safe ones now.
#![allow(unused_unsafe)]
const ENTITY_TYPE_VEHICLE: u8 = 2;
const ENTITY_TYPE_PED: u8 = 3;
const INVALID_HANDLE_IDX: u32 = 0x0001_ffff;
const LOCAL_PLAYER: usize = 0x0ab5_6e38;
const PED_COMP_STRIDE: usize = 0x0abb_eecc;
const PED_COMP_MAP: usize = 0x0abb_eed8;
const PED_COMP_POOLS: usize = 0x0abb_eee8;
const PED_COMP_VEH_ALT: usize = 0x46;
const PED_COMP_VEHICLE: usize = 0x47;
const PED_IN_VEHICLE_BIT: u32 = 0x20;

/// A `T` at `at` in our own process; none for an address that is not there.
#[cfg(windows)]
pub(crate) fn peek<T: Copy>(at: u64) -> Option<T> {
    use windows_sys::Win32::System::{Diagnostics::Debug::ReadProcessMemory, Threading::GetCurrentProcess};
    let mut out = std::mem::MaybeUninit::<T>::uninit();
    let mut got = 0;
    // SAFETY: reads into `out`; a bad address only fails.
    let ok = unsafe {
        ReadProcessMemory(GetCurrentProcess(), at as *const _, out.as_mut_ptr().cast(), size_of::<T>(), &mut got)
    };
    // SAFETY: all of `T`'s bytes were written; only plain integers are read.
    (ok != 0 && got == size_of::<T>()).then(|| unsafe { out.assume_init() })
}
#[cfg(not(windows))]
pub(crate) fn peek<T: Copy>(_at: u64) -> Option<T> {
    None
}

fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

fn ptr_ok_u16(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 1) == 0
}

/// # Safety
/// `map` and `pools` may be any values.
unsafe fn ecs_slot_ptr_with_size(
    ent_idx: usize,
    stride: usize,
    map: u64,
    pools: u64,
    comp_id: usize,
) -> Option<(u64, u64)> {
    if ent_idx == INVALID_HANDLE_IDX as usize
        || !(1..=512).contains(&stride)
        || comp_id >= stride
        || !ptr_ok_u16(map)
        || !ptr_ok(pools)
    {
        return None;
    }
    // SAFETY: pointer-shaped tables, the component below the stride.
    unsafe {
        let slot: u16 = peek(map + ((ent_idx * stride + comp_id) * 2) as u64)?;
        if slot == 0xffff {
            return None;
        }
        let pool_base: u64 = peek(pools + (comp_id * 16) as u64)?;
        let elem_size: u64 = peek(pools + (comp_id * 16 + 8) as u64)?;
        if !ptr_ok(pool_base) || !(1..=0x4_0000).contains(&elem_size) {
            return None;
        }
        let comp = pool_base.checked_add(u64::from(slot).checked_mul(elem_size)?)?;
        ptr_ok(comp).then_some((comp, elem_size))
    }
}

/// # Safety
/// `base` is the 1.0.2.1 image.
unsafe fn ped_comp_with_size(base: usize, ped_handle: u32, comp_id: usize) -> Option<(u64, u64)> {
    if (ped_handle & 0x003e_0000) != 0x0006_0000 {
        return None;
    }
    // SAFETY: `.data` globals of the image.
    unsafe {
        let stride = peek::<u32>((base + PED_COMP_STRIDE) as u64)? as usize;
        let map: u64 = peek((base + PED_COMP_MAP) as u64)?;
        let pools: u64 = peek((base + PED_COMP_POOLS) as u64)?;
        ecs_slot_ptr_with_size(
            (ped_handle & INVALID_HANDLE_IDX) as usize,
            stride,
            map,
            pools,
            comp_id,
        )
    }
}

/// # Safety
/// `base` is the 1.0.2.1 image.
unsafe fn ped_comp(base: usize, ped_handle: u32, comp_id: usize) -> Option<u64> {
    // SAFETY: forwarded to `ped_comp_with_size`.
    unsafe { ped_comp_with_size(base, ped_handle, comp_id).map(|(ptr, _)| ptr) }
}

/// # Safety
/// `base` is the 1.0.2.1 image; `player` a checked pointer.
unsafe fn vehicle_ped_is_in(base: usize, player: u64, ped_handle: u32) -> Option<u64> {
    // SAFETY: the player checked a ped, then its vehicle components.
    unsafe {
        if peek::<u8>(player + 0x30)? != ENTITY_TYPE_PED {
            return None;
        }
        if let Some(comp) = ped_comp(base, ped_handle, PED_COMP_VEHICLE) {
            let flags: u32 = peek(comp + 0x10)?;
            let veh: u64 = peek(comp + 0x898)?;
            if flags & PED_IN_VEHICLE_BIT != 0
                && ptr_ok(veh)
                && peek::<u8>(veh + 0x30) == Some(ENTITY_TYPE_VEHICLE)
            {
                return Some(veh);
            }
        }
        if let Some(comp) = ped_comp(base, ped_handle, PED_COMP_VEH_ALT)
            && peek::<u8>(comp + 0xdb2)? & 1 != 0
        {
            let veh: u64 = peek(comp + 0xda0)?;
            if ptr_ok(veh) && peek::<u8>(veh + 0x30) == Some(ENTITY_TYPE_VEHICLE) {
                return Some(veh);
            }
        }
        None
    }
}

/// The local player's ped and its entity id; none when there is no player yet.
///
/// # Safety
/// `base` is the 1.0.2.1 image.
pub(crate) unsafe fn local_ped(base: usize) -> Option<(u64, u32)> {
    let player: u64 = peek((base + LOCAL_PLAYER) as u64)?;
    if !ptr_ok(player) || peek::<u8>(player + 0x30)? != ENTITY_TYPE_PED {
        return None;
    }
    Some((player, peek(player + 0x9c)?))
}

/// The vehicle the local player is in, with its handle; none on foot.
///
/// # Safety
/// `base` is the 1.0.2.1 image.
pub(crate) unsafe fn players_vehicle(base: usize) -> Option<(u64, u32)> {
    // SAFETY: `.data` globals of the image, each pointer checked before it is read through.
    unsafe {
        let player: u64 = peek((base + LOCAL_PLAYER) as u64)?;
        if !ptr_ok(player) {
            return None;
        }
        let ped_handle: u32 = peek(player + 0x9c)?;
        let vehicle = vehicle_ped_is_in(base, player, ped_handle)? & !0x0f;
        Some((vehicle, peek(vehicle + 0x9c)?))
    }
}

/// Component `comp_id` of a vehicle and its size, by the vehicles' table whose stride, map and
/// pools are the globals at `table`.
///
/// # Safety
/// `base` is the 1.0.2.1 image and `table` that table's globals.
pub(crate) unsafe fn vehicle_component(base: usize, handle: u32, table: [usize; 3], comp_id: usize) -> Option<(u64, u64)> {
    if (handle & 0x003e_0000) != 0x0004_0000 {
        return None;
    }
    // SAFETY: `.data` globals of the image.
    unsafe {
        let stride = peek::<u32>((base + table[0]) as u64)? as usize;
        let map: u64 = peek((base + table[1]) as u64)?;
        let pools: u64 = peek((base + table[2]) as u64)?;
        ecs_slot_ptr_with_size((handle & INVALID_HANDLE_IDX) as usize, stride, map, pools, comp_id)
    }
}
