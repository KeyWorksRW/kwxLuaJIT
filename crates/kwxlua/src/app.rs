//! `kwxApp_*` — the process-wide wxWidgets entry points exposed by kwxFFI.
//!
//! These are the C functions `src/main.cpp` called directly; kwxgen does not
//! generate bindings for them, so the host declares exactly the six it uses.
//! Signatures come from `../kwxFFI/include/kwxapp_host.h`.
//!
//! This module is the binary's FFI boundary: it holds the only `unsafe` outside
//! `lua-host`, and each wrapper is a one-line call whose SAFETY note states the
//! invariant the C header documents.

use std::ffi::c_char;
use std::ffi::c_void;
use std::ffi::CString;

extern "C" {
    fn kwxApp_Initialize(argc: i32, argv: *mut *mut c_char) -> i32;
    fn kwxApp_MainLoop() -> i32;
    fn kwxApp_Shutdown();
    fn kwxApp_SetAppName(name: *const c_char);
    fn kwxApp_GetTopWindow() -> *mut c_void;
    fn kwxApp_InitAllImageHandlers();
}

/// `kwxApp_Initialize(argc, argv)`: creates the one `wxApp` and calls its
/// `OnInit`. Returns non-zero on success.
///
/// `argc` is derived from the slice so the two can never disagree.
pub fn initialize(argv: &[CString]) -> i32 {
    let mut pointers: Vec<*mut c_char> = argv
        .iter()
        .map(|argument| argument.as_ptr() as *mut c_char)
        .collect();
    // SAFETY: the length passed is exactly `pointers.len()`, and `pointers` holds
    // one valid NUL-terminated string per element for the duration of the call.
    // The C header documents that `argc`/`argv` may be 0/null, so a valid pair is
    // always acceptable.
    unsafe { kwxApp_Initialize(pointers.len() as i32, pointers.as_mut_ptr()) }
}

/// `kwxApp_SetAppName(name)`.
pub fn set_app_name(name: &str) {
    let Ok(name) = CString::new(name) else {
        return;
    };
    // SAFETY: `name` is NUL-terminated and lives for the call; the C side copies it.
    unsafe { kwxApp_SetAppName(name.as_ptr()) }
}

/// `kwxApp_InitAllImageHandlers()`: registers the PNG/JPEG/etc. handlers.
pub fn init_all_image_handlers() {
    // SAFETY: takes no arguments and has no preconditions beyond a live app.
    unsafe { kwxApp_InitAllImageHandlers() }
}

/// `kwxApp_GetTopWindow()`; null when no top-level window exists.
pub fn top_window() -> *mut c_void {
    // SAFETY: takes no arguments; the pointer is only compared against null, never
    // dereferenced here.
    unsafe { kwxApp_GetTopWindow() }
}

/// `kwxApp_MainLoop()`: blocks until the application exits, returning its exit
/// code.
pub fn main_loop() -> i32 {
    // SAFETY: requires only that the app was initialized, which the caller has done.
    unsafe { kwxApp_MainLoop() }
}

/// `kwxApp_Shutdown()`: calls `OnExit()` and `wxEntryCleanup()`.
///
/// Must run before the Lua state is closed, because `wxClosure::~wxClosure()`
/// calls back into the FFI callback the Lua state owns.
pub fn shutdown() {
    // SAFETY: pairs with `initialize`; the caller guarantees exactly one call.
    unsafe { kwxApp_Shutdown() }
}
