//! An entry hook on the script update (`0x144f677a0`) takes its return; when
//! it returns, on the title's script thread, each feature's tick runs. A
//! script function is called by its RVA in 1.0.2.1 after the hash its
//! argument-count guard names was checked ([`check`]).
//!
//! Moved here from `crate::impulse` (credited in CREDITS.md): the call
//! context layout and the way handlers are recognised.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use larp_loader::callhook::{self, Regs};

/// The full hash of build 1.0.2.1's BLAKE3 hash.
pub(crate) const BUILD_1_0_2_1: &str =
    "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// The script update (`rcx` = the thread collection), and its first
/// instructions: `push r15; push r14; push rsi; push rdi; push rbp; push rbx;
/// sub rsp, 0x28`.
const UPDATE_ALL: usize = 0x4f6_77a0;
const UPDATE_ALL_PROLOGUE: [u8; 12] = [
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28,
];

/// A script function: its RVA in 1.0.2.1 and the hash it is known by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Native {
    pub rva: usize,
    pub hash: u64,
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static AFTER: AtomicUsize = AtomicUsize::new(0);
static HOOKED: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Return addresses of the script updates being run on this thread.
    static RETURNS: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

/// Whether the script update is hooked (its ticks run).
/// The verified title image's base, 0 until it is hooked.
pub(crate) fn base() -> usize {
    BASE.load(Ordering::Acquire)
}
pub(crate) fn hooked() -> bool {
    HOOKED.load(Ordering::Acquire)
}

/// Hooks the script update of build 1.0.2.1; another build is left alone.
///
/// # Safety
/// `base` is the mapped title image and stays loaded for the session.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    if !cfg!(windows) || hooked() {
        return;
    }
    if !blake3_hex.eq_ignore_ascii_case(BUILD_1_0_2_1) {
        tracing::info!(
            "script update: not hooked (the script functions are known for build 1.0.2.1)"
        );
        return;
    }
    if !verified_title(base) {
        return;
    }
    let stub = match callhook::after_stub(updated) {
        Ok(stub) => stub,
        Err(e) => {
            tracing::warn!(error = %e, "script update: not hooked (after_stub failed)");
            return;
        }
    };
    AFTER.store(stub, Ordering::Relaxed);
    BASE.store(base, Ordering::Release);
    // SAFETY: the caller's promise; `hook_entry` compares the prologue first.
    match unsafe { callhook::hook_entry(base + UPDATE_ALL, &UPDATE_ALL_PROLOGUE, updating) } {
        Ok(()) => {
            HOOKED.store(true, Ordering::Release);
            tracing::info!("script update: hooked");
        }
        Err(e) => tracing::warn!(error = %e, "script update: not hooked"),
    }
}

// Only inspect the fixed script update and six vehicle handlers from the
// supported game. An old log must never be treated as proof of a live title.
#[cfg(windows)]
fn title_code(start: usize, count: usize) -> bool {
    use windows_sys::Win32::System::Memory::*;
    let mut info = MEMORY_BASIC_INFORMATION::default();
    let queried = unsafe {
        VirtualQuery(
            start as *const _,
            &mut info,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    queried == size_of::<MEMORY_BASIC_INFORMATION>()
        && info.State == MEM_COMMIT
        && matches!(
            info.Protect,
            PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY
        )
        && start
            .checked_add(count)
            .is_some_and(|end| end <= (info.BaseAddress as usize).saturating_add(info.RegionSize))
}
/// Whether committed, executable code is at `at` (16 bytes of it), so that a
/// function of the verified title may be called there.
pub(crate) fn is_code(at: usize) -> bool {
    #[cfg(windows)]
    return hooked() && title_code(at, 16);
    #[cfg(not(windows))]
    return { let _ = at; false };
}
/// Whether `base` holds build 1.0.2.1's code: the script update's entry bytes and six
/// function signatures where that build has them. Reads only committed code, so any
/// address is safe to ask about. Used to find a title whose image has another size.
pub(crate) fn is_title(base: usize) -> bool {
    cfg!(windows) && verified_title(base)
}
fn verified_title(base: usize) -> bool {
    // All these game functions are within the first 96 MiB of build 1.0.2.1.
    const CODE_LIMIT: usize = 96 * 1024 * 1024;
    if base < 65536 || base % 65536 != 0 || base.checked_add(CODE_LIMIT).is_none() {
        return false;
    }
    if !title_code(base + UPDATE_ALL, UPDATE_ALL_PROLOGUE.len()) {
        return false;
    }
    let entry = unsafe {
        std::slice::from_raw_parts((base + UPDATE_ALL) as *const u8, UPDATE_ALL_PROLOGUE.len())
    };
    entry == UPDATE_ALL_PROLOGUE
        && crate::impulse::NATIVES
            .iter()
            .all(|n| unsafe { stub_hash(base, CODE_LIMIT, base + n.rva) == Some(n.hash) })
}
/// The hash a script function's argument-count guard names: at its start
/// `cmp dword [rcx+0x10], 0` and a `js`, whose target loads the hash with
/// `mov r64, imm64`. `None` for anything else.
///
/// # Safety
/// `[base, base + size)` is the mapped image.
pub(crate) unsafe fn stub_hash(base: usize, size: usize, at: usize) -> Option<u64> {
    let end = base + size;
    let read = |from: usize, len: usize| -> Option<&[u8]> {
        #[cfg(not(test))]
        if !title_code(from, len) {
            return None;
        }
        // SAFETY: bounded to a readable region in the live game or a test buffer.
        (from >= base && from.checked_add(len)? <= end)
            .then(|| unsafe { std::slice::from_raw_parts(from as *const u8, len) })
    };
    let code = read(at, 64)?;
    let guard = (0..code.len() - 10).find(|&i| code[i..i + 4] == [0x83, 0x79, 0x10, 0x00])?;
    let mut target = None;
    for j in guard + 4..(guard + 16).min(code.len() - 1) {
        if code[j] == 0x78 {
            target = Some((at + j + 2).wrapping_add_signed(isize::from(code[j + 1] as i8)));
            break;
        }
        if j + 6 <= code.len() && code[j] == 0x0f && code[j + 1] == 0x88 {
            let rel = i32::from_le_bytes([code[j + 2], code[j + 3], code[j + 4], code[j + 5]]);
            target = Some((at + j + 6).wrapping_add_signed(rel as isize));
            break;
        }
    }
    let branch = read(target?, 26)?;
    (0..16)
        .find(|&j| branch[j] == 0x48 && (0xb8..=0xbf).contains(&branch[j + 1]))
        .map(|j| u64::from_le_bytes(branch[j + 2..j + 10].try_into().unwrap()))
        .filter(|&h| h != 0)
}

/// Before the script update: its return is taken so [`updated`] runs after it.
unsafe extern "C" fn updating(regs: *mut Regs) {
    // SAFETY: `callhook`'s saved registers and stack return slot.
    let regs = unsafe { &mut *regs };
    RETURNS.with(|r| r.borrow_mut().push(regs.ret));
    regs.ret = AFTER.load(Ordering::Relaxed) as u64;
}

unsafe extern "C" fn updated(_rax: u64, slot: *mut u64) {
    let Some(ret) = RETURNS.with(|r| r.borrow_mut().pop()) else {
        std::process::abort();
    };
    // SAFETY: the after stub's return-address slot on the stack.
    unsafe { *slot = ret };
    let _ = std::panic::catch_unwind(crate::impulse::tick);
}

/// The call context script functions take: argument and return slots, and
/// the argument count the guard checks (+0x10).
#[repr(C, align(16))]
struct Context {
    args_at: *mut u64,
    ret_at: *mut u64,
    count: i32,
    reserved: u32,
    _pad: u64,
    args: [u64; 32],
    ret: [u64; 4],
}

const _: () = {
    assert!(std::mem::offset_of!(Context, count) == 0x10);
    assert!(std::mem::offset_of!(Context, args) == 0x20);
    assert!(std::mem::offset_of!(Context, ret) == 0x120);
};

/// Calls `native` with `args` (16-byte handles take two slots) and returns
/// its return slots.
///
/// # Safety
/// On the title's script thread, in a tick, with `native` passed by [`check`].
pub(crate) unsafe fn call(native: Native, args: &[u64]) -> [u64; 4] {
    let mut c = Context {
        args_at: std::ptr::null_mut(),
        ret_at: std::ptr::null_mut(),
        count: args.len().min(32) as i32,
        reserved: 0,
        _pad: 0,
        args: [0; 32],
        ret: [0; 4],
    };
    let n = args.len().min(32);
    c.args[..n].copy_from_slice(&args[..n]);
    c.args_at = c.args.as_mut_ptr();
    c.ret_at = c.ret.as_mut_ptr();
    let handler: extern "system" fn(*mut Context) =
        // SAFETY: a script function's entry, checked by its hash.
        unsafe { std::mem::transmute(BASE.load(Ordering::Acquire) + native.rva) };
    handler(&mut c);
    c.ret
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guard_stub_names_its_hash() {
        // cmp dword [rcx+0x10], 0; js +2; ret; ret; mov rax, imm64
        let mut code = vec![0x83, 0x79, 0x10, 0x00, 0x78, 0x02, 0xc3, 0xc3, 0x48, 0xb8];
        code.extend(0x1122_3344_5566_7788u64.to_le_bytes());
        code.resize(128, 0xcc);
        let base = code.as_ptr() as usize;
        // SAFETY: the buffer is the "image".
        assert_eq!(
            unsafe { stub_hash(base, code.len(), base) },
            Some(0x1122_3344_5566_7788)
        );
        // SAFETY: as above; a plain return has no guard.
        let other = vec![0xc3u8; 128];
        let b = other.as_ptr() as usize;
        assert_eq!(unsafe { stub_hash(b, other.len(), b) }, None);
    }
}
