use minhook::MinHook;
use std::{
    ffi::{OsString, c_void},
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HMODULE,
    System::{
        LibraryLoader::{
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW, GetProcAddress,
        },
        ProcessStatus::{K32EnumProcessModules, K32GetModuleInformation, MODULEINFO},
        Memory::{
            MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
            PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY,
            VirtualQuery,
        },
        Threading::GetCurrentProcess,
    },
    UI::Input::XboxController::{XINPUT_STATE, XINPUT_VIBRATION},
};
/// SizeOfImage of the 1.0.2.1 title (the same test x3GPS uses).
const TITLE_1_0_2_1_SIZE: u32 = 0xB06D000;
/// Whether an image of `size` at `base` is the 1.0.2.1 title. Of that exact size, or
/// larger with that build's code where it belongs: the native versions of LMB 0.9 and
/// Tequila 0.7 run a converted copy with sections added behind it, so the size differs
/// while the code stays put (x3GPS 0.4.0 does the same; found by igorfradi).
fn is_title(base: usize, size: u32) -> bool {
    size == TITLE_1_0_2_1_SIZE || (size > TITLE_1_0_2_1_SIZE && crate::scripthook::is_title(base))
}

fn module_path(h: HMODULE) -> Option<PathBuf> {
    let mut buf = vec![0u16; 32768];
    let n = unsafe { GetModuleFileNameW(h, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    (n > 0 && n < buf.len()).then(|| PathBuf::from(OsString::from_wide(&buf[..n])))
}
/// The folder this DLL was loaded from: the launcher's mods folder, whichever launcher it is.
pub fn own_folder() -> Option<PathBuf> {
    let mut h: HMODULE = std::ptr::null_mut();
    let ok = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            own_folder as *const () as *const u16,
            &mut h,
        )
    };
    if ok == 0 {
        return None;
    }
    module_path(h)?.parent().map(Path::to_path_buf)
}
/// A found game title: base, whether it is taken for build 1.0.2.1, where it was found, size.
type Title = (usize, bool, String, u32);

/// SizeOfImage from a PE header in committed, readable memory at `base`, if there is one.
fn image_size(base: usize) -> Option<u32> {
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { VirtualQuery(base as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
        return None;
    }
    let readable = PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READ
        | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    let left = (info.BaseAddress as usize + info.RegionSize).checked_sub(base)?;
    if info.State != MEM_COMMIT || info.Protect & readable == 0 || info.Protect & PAGE_GUARD != 0 || left < 0x400 {
        return None;
    }
    let p = base as *const u8;
    unsafe {
        if std::ptr::read_unaligned(p as *const u16) != 0x5A4D {
            return None;
        }
        let pe = std::ptr::read_unaligned(p.add(0x3C) as *const u32) as usize;
        // PE signature, file header (0x14), then SizeOfImage at 0x38 in the optional header.
        if pe > 0x800 || pe + 0x18 + 0x3C > left || std::ptr::read_unaligned(p.add(pe) as *const u32) != 0x4550 {
            return None;
        }
        Some(std::ptr::read_unaligned(p.add(pe + 0x18 + 0x38) as *const u32))
    }
}

/// A title a launcher mapped by itself, in no module list: every committed allocation
/// is checked for a PE header of the 1.0.2.1 title.
fn scan_memory() -> Option<usize> {
    let mut at = 0x10000usize;
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    while unsafe { VirtualQuery(at as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } != 0 {
        let base = info.BaseAddress as usize;
        if base == info.AllocationBase as usize && image_size(base).is_some_and(|n| is_title(base, n)) {
            return Some(base);
        }
        match base.checked_add(info.RegionSize) {
            Some(next) if next > at => at = next,
            _ => break,
        }
    }
    None
}

fn module_name(m: HMODULE) -> String {
    module_path(m)
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "?".into())
}

/// The game title in this process, found by its size or its code and never by a file
/// name or hash: a module that is the 1.0.2.1 title (see `is_title`), then such an image
/// anywhere in memory. The error says what was tried, for the log.
fn find_title() -> Result<Title, String> {
    let process = unsafe { GetCurrentProcess() };
    let mut modules: Vec<HMODULE> = vec![std::ptr::null_mut(); 2048];
    let mut bytes = 0u32;
    let listed = unsafe {
        K32EnumProcessModules(
            process,
            modules.as_mut_ptr(),
            (modules.len() * size_of::<HMODULE>()) as u32,
            &mut bytes,
        )
    } != 0;
    let count = if listed { (bytes as usize / size_of::<HMODULE>()).min(modules.len()) } else { 0 };
    for &m in &modules[..count] {
        let mut info: MODULEINFO = unsafe { std::mem::zeroed() };
        if unsafe { K32GetModuleInformation(process, m, &mut info, size_of::<MODULEINFO>() as u32) } != 0
            && is_title(info.lpBaseOfDll as usize, info.SizeOfImage)
        {
            return Ok((info.lpBaseOfDll as usize, true, module_name(m), info.SizeOfImage));
        }
    }
    if let Some(base) = scan_memory() {
        let size = image_size(base).unwrap_or(0);
        return Ok((base, true, format!("image mapped by the launcher at {base:#X}"), size));
    }
    Err("no module or mapped image of the 1.0.2.1 title".into())
}
type Rumble = unsafe extern "C" fn(*mut c_void, u16, u16, u32) -> bool;
static START: OnceLock<Instant> = OnceLock::new();
static UNTIL: AtomicU64 = AtomicU64::new(0);
fn now() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}
pub fn grip() -> u32 {
    if now() < UNTIL.load(Ordering::Acquire) {
        super::GRIP.load(Ordering::Acquire)
    } else {
        0
    }
}
static TITLE_TRIGGERS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static TRIGGERS_UNTIL: AtomicU64 = AtomicU64::new(0);
/// Set once the game asked for trigger rumble, for the log.
pub static TRIGGERS_SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The game's own trigger levels now, 0 to 1 (Darner 49ed215 sends these to the
/// trigger motors as well, together with the vehicle feedback).
pub fn title_triggers() -> (f64, f64) {
    if now() >= TRIGGERS_UNTIL.load(Ordering::Acquire) {
        return (0., 0.);
    }
    let both = TITLE_TRIGGERS.load(Ordering::Acquire);
    (f64::from((both >> 16) as u16) / 65535., f64::from(both as u16) / 65535.)
}
/// How often the game asked SDL for grip and for trigger rumble, for the log.
pub static GRIP_CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static TRIGGER_CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Grip rumble, from either SDL function. Keeps it for the output loop and answers for
/// SDL; `native` is the hooked function's own code for another pad.
unsafe fn on_grip(native: &OnceLock<Rumble>, p: *mut c_void, l: u16, r: u16, ms: u32) -> bool {
    GRIP_CALLS.fetch_add(1, Ordering::Relaxed);
    if !p.is_null() && super::READY.load(Ordering::Acquire) {
        UNTIL.store(now() + u64::from(ms), Ordering::Release);
        if super::output(l, r, true) {
            return true;
        }
    }
    unsafe { (native.get().unwrap())(p, l, r, ms) }
}
/// Trigger rumble, from either SDL function.
unsafe fn on_triggers(native: &OnceLock<Rumble>, p: *mut c_void, l: u16, r: u16, ms: u32) -> bool {
    TRIGGER_CALLS.fetch_add(1, Ordering::Relaxed);
    if !p.is_null() && super::READY.load(Ordering::Acquire) {
        TITLE_TRIGGERS.store(u32::from(l) << 16 | u32::from(r), Ordering::Release);
        TRIGGERS_UNTIL.store(now() + u64::from(ms), Ordering::Release);
        if l != 0 || r != 0 {
            TRIGGERS_SEEN.store(true, Ordering::Relaxed);
        }
        // The output loop drives all four motors of this pad.
        return true;
    }
    unsafe { (native.get().unwrap())(p, l, r, ms) }
}
// SDL3 passes its own calls between functions inside the DLL (its dynapi table), so
// SDL_RumbleGamepad never runs the exported SDL_RumbleJoystick. A launcher can call
// either, so both exports are hooked; one request always passes exactly one of them.
static GAMEPAD: OnceLock<Rumble> = OnceLock::new();
static JOYSTICK: OnceLock<Rumble> = OnceLock::new();
static GAMEPAD_TRIGGERS: OnceLock<Rumble> = OnceLock::new();
static JOYSTICK_TRIGGERS: OnceLock<Rumble> = OnceLock::new();
unsafe extern "C" fn rumble_gamepad(p: *mut c_void, l: u16, r: u16, ms: u32) -> bool {
    unsafe { on_grip(&GAMEPAD, p, l, r, ms) }
}
unsafe extern "C" fn rumble_joystick(p: *mut c_void, l: u16, r: u16, ms: u32) -> bool {
    unsafe { on_grip(&JOYSTICK, p, l, r, ms) }
}
unsafe extern "C" fn rumble_gamepad_triggers(p: *mut c_void, l: u16, r: u16, ms: u32) -> bool {
    unsafe { on_triggers(&GAMEPAD_TRIGGERS, p, l, r, ms) }
}
unsafe extern "C" fn rumble_joystick_triggers(p: *mut c_void, l: u16, r: u16, ms: u32) -> bool {
    unsafe { on_triggers(&JOYSTICK_TRIGGERS, p, l, r, ms) }
}
// The launcher reads the pad with these two (LMB 0.9 polls them each frame). While the
// settings menu is open they answer "not pressed" and "centred", so the D-pad and B
// that work the menu do not also steer, shoot or open things in the game.
type Button = unsafe extern "C" fn(*mut c_void, i32) -> bool;
type Axis = unsafe extern "C" fn(*mut c_void, i32) -> i16;
static BUTTON: OnceLock<Button> = OnceLock::new();
static AXIS: OnceLock<Axis> = OnceLock::new();
unsafe extern "C" fn gamepad_button(p: *mut c_void, button: i32) -> bool {
    if crate::menu::BLOCK_INPUT.load(Ordering::Acquire) {
        return false;
    }
    unsafe { (BUTTON.get().unwrap())(p, button) }
}
unsafe extern "C" fn gamepad_axis(p: *mut c_void, axis: i32) -> i16 {
    if crate::menu::BLOCK_INPUT.load(Ordering::Acquire) {
        return 0;
    }
    unsafe { (AXIS.get().unwrap())(p, axis) }
}
/// Hooks one export of `module`; gives the trampoline to `store` before the hook goes live.
fn hook_raw(module: usize, name: &'static std::ffi::CStr, detour: *mut c_void, store: impl FnOnce(*mut c_void) -> bool) -> bool {
    unsafe {
        let Some(target) = GetProcAddress(module as _, name.as_ptr().cast()) else {
            return false;
        };
        let target = target as *mut c_void;
        let Ok(old) = MinHook::create_hook(target, detour) else {
            return false;
        };
        store(old) && MinHook::enable_hook(target).is_ok()
    }
}
/// Hooks one SDL rumble export.
fn hook(sdl: usize, name: &'static std::ffi::CStr, detour: Rumble, native: &'static OnceLock<Rumble>) -> bool {
    hook_raw(sdl, name, detour as *mut c_void, |old| {
        native.set(unsafe { std::mem::transmute::<*mut c_void, Rumble>(old) }).is_ok()
    })
}
fn module(name: &str, until: Instant) -> Option<usize> {
    let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
    loop {
        let h = unsafe { GetModuleHandleW(wide.as_ptr()) };
        if !h.is_null() {
            return Some(h as usize);
        }
        if Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
/// The title search's state, for the log; `TITLE_CHANGES` counts its changes.
static TITLE_STATUS: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
pub static TITLE_CHANGES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
fn set_title_status(text: String) {
    *TITLE_STATUS.lock().unwrap_or_else(|e| e.into_inner()) = text;
    TITLE_CHANGES.fetch_add(1, Ordering::Release);
}
pub fn title_status() -> String {
    TITLE_STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Looks for the game title for up to ten minutes (as x3GPS does), on its own thread:
/// the launcher loads its mods before it maps the title. Then scripthook checks the
/// title's code (entry bytes and six function signatures) and leaves any other build
/// alone; the code can still be being prepared when it is mapped, so that is tried for
/// a minute. Grip rumble does not wait for any of this.
fn find_title_later() {
    set_title_status("Game title: searching.".into());
    let started = Instant::now();
    let (base, title, size) = loop {
        match find_title() {
            Ok((base, _, title, size)) => break (base, title, size),
            Err(why) if started.elapsed() > Duration::from_secs(600) => {
                set_title_status(format!("Game title: not found ({why}). Grip rumble only, no vehicle effects."));
                return;
            }
            // Often at first, then once a second: a full memory scan is not free.
            Err(_) => std::thread::sleep(Duration::from_millis(
                if started.elapsed() < Duration::from_secs(30) { 250 } else { 1000 },
            )),
        }
    };
    set_title_status(format!("Game title: {title} ({size:#X} bytes), checking its code."));
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        // The title stays mapped for the session.
        unsafe { crate::scripthook::install(crate::scripthook::BUILD_1_0_2_1, base) }
        if crate::scripthook::hooked() {
            set_title_status(format!("Game title: {title} ({size:#X} bytes), build 1.0.2.1: vehicle effects on."));
            return;
        }
        if Instant::now() >= until {
            set_title_status(format!(
                "Game title: {title} ({size:#X} bytes), but not build 1.0.2.1's code: grip rumble only, no vehicle effects."
            ));
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

// XInput, for launchers that read an Xbox pad through it rather than SDL3 (Vodka 1.1:
// "host pads: from XInput"). XInput has no duration: a request lasts until the next.
type SetState = unsafe extern "system" fn(u32, *mut XINPUT_VIBRATION) -> u32;
type GetState = unsafe extern "system" fn(u32, *mut XINPUT_STATE) -> u32;
static SET_STATE: OnceLock<SetState> = OnceLock::new();
static GET_STATE: OnceLock<GetState> = OnceLock::new();
/// How often the game asked XInput for rumble, for the log.
pub static XINPUT_CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
unsafe extern "system" fn xinput_set_state(index: u32, v: *mut XINPUT_VIBRATION) -> u32 {
    // Slot 0 is the one pad the mod drives (see `single_pad`).
    if index == 0 && !v.is_null() {
        XINPUT_CALLS.fetch_add(1, Ordering::Relaxed);
        if super::READY.load(Ordering::Acquire) {
            let v = unsafe { *v };
            UNTIL.store(u64::MAX, Ordering::Release);
            if super::output(v.wLeftMotorSpeed, v.wRightMotorSpeed, true) {
                return 0; // ERROR_SUCCESS: the output loop drives this pad.
            }
        }
    }
    unsafe { (SET_STATE.get().unwrap())(index, v) }
}
/// The menu keeps its input from the game here too; the pad stays connected.
unsafe extern "system" fn xinput_get_state(index: u32, state: *mut XINPUT_STATE) -> u32 {
    let result = unsafe { (GET_STATE.get().unwrap())(index, state) };
    if result == 0 && !state.is_null() && crate::menu::BLOCK_INPUT.load(Ordering::Acquire) {
        unsafe { (*state).Gamepad = std::mem::zeroed() };
    }
    result
}

/// What is hooked so far, for the log; changes count in `TITLE_CHANGES` too.
static HOOKED: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
fn hooked_now(names: &[(&'static str, bool)]) {
    let mut list = HOOKED.lock().unwrap_or_else(|e| e.into_inner());
    list.extend(names.iter().filter(|(_, ok)| *ok).map(|(n, _)| *n));
    TITLE_CHANGES.fetch_add(1, Ordering::Release);
}
pub fn hooks_status() -> String {
    let list = HOOKED.lock().unwrap_or_else(|e| e.into_inner());
    let sdl = list.iter().any(|n| n.starts_with("SDL_"));
    format!(
        "Hooked: {}.{}",
        if list.is_empty() { "nothing yet".into() } else { list.join(", ") },
        if sdl { "" } else { " SDL3 not loaded (yet): the launcher reads the pad through XInput." }
    )
}

/// SDL3's rumble and pad reads, once the launcher loads it: at start when it reads
/// the pad through SDL3, never when it uses XInput.
fn hook_sdl_later() {
    let Some(sdl) = module("SDL3.dll", Instant::now() + Duration::from_secs(600)) else {
        return;
    };
    hooked_now(&[
        ("SDL_RumbleGamepad", hook(sdl, c"SDL_RumbleGamepad", rumble_gamepad, &GAMEPAD)),
        ("SDL_RumbleJoystick", hook(sdl, c"SDL_RumbleJoystick", rumble_joystick, &JOYSTICK)),
        // The game's trigger rumble, where the launcher sends it.
        ("SDL_RumbleGamepadTriggers", hook(sdl, c"SDL_RumbleGamepadTriggers", rumble_gamepad_triggers, &GAMEPAD_TRIGGERS)),
        ("SDL_RumbleJoystickTriggers", hook(sdl, c"SDL_RumbleJoystickTriggers", rumble_joystick_triggers, &JOYSTICK_TRIGGERS)),
        // So the settings menu can keep its controller input from the game.
        ("SDL_GetGamepadButton", hook_raw(sdl, c"SDL_GetGamepadButton", gamepad_button as *mut c_void, |old| {
            BUTTON.set(unsafe { std::mem::transmute::<*mut c_void, Button>(old) }).is_ok()
        })),
        ("SDL_GetGamepadAxis", hook_raw(sdl, c"SDL_GetGamepadAxis", gamepad_axis as *mut c_void, |old| {
            AXIS.set(unsafe { std::mem::transmute::<*mut c_void, Axis>(old) }).is_ok()
        })),
    ]);
}

/// Hooks XInput at once (this DLL loads it itself), SDL3 whenever the launcher loads
/// it, and starts the title search.
pub fn connect() -> Result<&'static str, &'static str> {
    let _ = std::thread::Builder::new().name("XboxRumble title".into()).spawn(find_title_later);
    let _ = std::thread::Builder::new().name("XboxRumble SDL3".into()).spawn(hook_sdl_later);
    let xinput = module("xinput1_4.dll", Instant::now()).ok_or("xinput1_4.dll not loaded")?;
    let set = hook_raw(xinput, c"XInputSetState", xinput_set_state as *mut c_void, |old| {
        SET_STATE.set(unsafe { std::mem::transmute::<*mut c_void, SetState>(old) }).is_ok()
    });
    let get = hook_raw(xinput, c"XInputGetState", xinput_get_state as *mut c_void, |old| {
        GET_STATE.set(unsafe { std::mem::transmute::<*mut c_void, GetState>(old) }).is_ok()
    });
    hooked_now(&[("XInputSetState", set), ("XInputGetState", get)]);
    Ok("Connected.")
}
#[cfg(not(test))]
unsafe extern "system" fn worker(_: *mut c_void) -> u32 {
    crate::run();
    0
}
#[cfg(not(test))]
#[unsafe(no_mangle)]
unsafe extern "system" fn DllMain(_: *mut c_void, reason: u32, _: *mut c_void) -> i32 {
    if reason == 1 {
        unsafe {
            let h = windows_sys::Win32::System::Threading::CreateThread(
                std::ptr::null(),
                0,
                Some(worker),
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
            );
            if !h.is_null() {
                windows_sys::Win32::Foundation::CloseHandle(h);
            }
        }
    }
    1
}

#[test]
#[ignore = "requires a local launcher and its prepared title image, run separately"]
fn official_modules() {
    use std::{os::windows::ffi::OsStrExt, path::PathBuf};
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;
    let root = PathBuf::from(std::env::var_os("LMB_ROOT").unwrap());
    let images = PathBuf::from(std::env::var_os("LMB_IMAGES").unwrap());
    let load = |path: PathBuf| {
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let h = unsafe { LoadLibraryW(wide.as_ptr()) };
        assert!(!h.is_null());
        h
    };
    let worker = std::thread::spawn(connect);
    load(images.join("larp-image-b99f876b74d4a77f.dll"));
    let sdl = load(root.join("bin/SDL3.dll"));
    assert!(worker.join().unwrap().is_ok());
    // The title is found on its own thread, at most every 250 ms at first.
    std::thread::sleep(Duration::from_millis(1000));
    assert!(crate::scripthook::hooked());
    let call = unsafe { GetProcAddress(sdl, c"SDL_RumbleJoystick".as_ptr().cast()).unwrap() };
    let send = unsafe { std::mem::transmute::<_, Rumble>(call) };
    super::READY.store(true, Ordering::Release);
    // Only the adapter sees this opaque token. No physical device opened.
    let token = std::ptr::dangling_mut::<c_void>();
    assert!(unsafe { send(token, 123, 456, 1000) });
    assert_eq!(grip(), (123 << 16) | 456);
    assert!(unsafe { send(token, 0, 0, 0) });
    assert_eq!(grip(), 0);
    assert!(unsafe { send(token, 123, 456, 10) });
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(grip(), 0);
}
