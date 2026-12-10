//! Direct bindings to the system `libffi`, plus the Win32 loader.
//!
//! Why not the `libffi-sys` crate: on this toolchain its build script cannot run
//! (`chmod` and autotools are not on `PATH`), so the library is linked from the
//! MSYS2 clang64 tree instead (see `build.rs`).  The declarations below are
//! transcribed from `C:/msys64/clang64/include/ffi.h` and `ffitarget.h`.
//!
//! **Measured detail:** the ABI passed to `ffi_prep_cif` must be
//! [`FFI_GNUW64`] (2) on the gnullvm target.  `0` is rejected with
//! `FFI_BAD_ABI` and `1` is `FFI_WIN64` (the MSVC long-double ABI).
//!
//! A secondary reason to bind libffi ourselves: `ffi.load` also needs Win32
//! `LoadLibraryW`/`GetProcAddress`.  Linking one dependency for the dynamic
//! loader (`libloading`) would add a second crate for two calls, so the loader
//! is bound directly here too.

use std::ffi::c_void;
use std::os::raw::{c_char, c_int, c_uint};
use std::ptr;

/// `FFI_GNUW64`: the GNU x64 ABI this toolchain uses.  Passing 0 fails.
pub const FFI_GNUW64: c_uint = 2;

/// `ffi_status`: `FFI_OK` is 0, anything else is a failure.
pub type FfiStatus = c_uint;

/// Layout-identical to `ffi_type` in `ffi.h`.
#[repr(C)]
pub struct FfiType {
    pub size: usize,
    pub alignment: u16,
    pub type_code: u16,
    pub elements: *mut *mut FfiType,
}

/// Layout-identical to `ffi_cif` in `ffi.h` for x86_64 without
/// `FFI_EXTRA_CIF_FIELDS`.
#[repr(C)]
pub struct FfiCif {
    pub abi: c_uint,
    pub nargs: c_uint,
    pub arg_types: *mut *mut FfiType,
    pub rtype: *mut FfiType,
    pub bytes: c_uint,
    pub flags: c_uint,
}

extern "C" {
    pub static mut ffi_type_void: FfiType;
    pub static mut ffi_type_uint8: FfiType;
    pub static mut ffi_type_sint8: FfiType;
    pub static mut ffi_type_uint16: FfiType;
    pub static mut ffi_type_sint16: FfiType;
    pub static mut ffi_type_uint32: FfiType;
    pub static mut ffi_type_sint32: FfiType;
    pub static mut ffi_type_uint64: FfiType;
    pub static mut ffi_type_sint64: FfiType;
    pub static mut ffi_type_float: FfiType;
    pub static mut ffi_type_double: FfiType;
    pub static mut ffi_type_pointer: FfiType;

    fn ffi_prep_cif(
        cif: *mut FfiCif,
        abi: c_uint,
        nargs: c_uint,
        rtype: *mut FfiType,
        arg_types: *mut *mut FfiType,
    ) -> FfiStatus;

    fn ffi_call(
        cif: *mut FfiCif,
        function: *mut c_void,
        rvalue: *mut c_void,
        args: *mut *mut c_void,
    );

    // Win32 loader, from kernel32 (linked by std on windows-gnu).
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> c_int;
}

/// One prepared call site.  Owns the argument-type array, which `ffi_cif`
/// borrows, so it must stay alive for as long as the `FfiCif` is used.
pub struct PreparedCall {
    cif: FfiCif,
    arg_types: Vec<*mut FfiType>,
}

/// Why [`prepare`] failed.
#[derive(Debug)]
pub struct PrepareError(pub String);

impl PreparedCall {
    /// Prepares a call with `return_type` and `arg_types` (both `ffi_type*`).
    pub fn new(
        return_type: *mut FfiType,
        arg_types: Vec<*mut FfiType>,
    ) -> Result<PreparedCall, PrepareError> {
        let mut call = PreparedCall {
            cif: FfiCif {
                abi: FFI_GNUW64,
                nargs: 0,
                arg_types: ptr::null_mut(),
                rtype: ptr::null_mut(),
                bytes: 0,
                flags: 0,
            },
            arg_types,
        };
        // SAFETY: every pointer is either null-with-zero-count or points at a
        // live libffi type static; `call.arg_types` outlives the `FfiCif`.
        let status = unsafe {
            ffi_prep_cif(
                &mut call.cif,
                FFI_GNUW64,
                call.arg_types.len() as c_uint,
                return_type,
                if call.arg_types.is_empty() {
                    ptr::null_mut()
                } else {
                    call.arg_types.as_mut_ptr()
                },
            )
        };
        if status != 0 {
            return Err(PrepareError(format!(
                "ffi_prep_cif failed with status {status} (FFI_BAD_ARITY or FFI_BAD_ARGTYPE)"
            )));
        }
        Ok(call)
    }

    /// Calls `function`, writing the result into `return_slot` (at least 16
    /// bytes, suitably aligned) from `arg_slots`, one pointer per argument,
    /// each pointing at that argument's value.
    pub fn call(
        &mut self,
        function: *mut c_void,
        return_slot: *mut c_void,
        arg_slots: &mut [*mut c_void],
    ) {
        // SAFETY: the caller supplies one slot per prepared argument and a
        // return slot large enough for the prepared return type.
        unsafe {
            ffi_call(
                &mut self.cif,
                function,
                return_slot,
                if arg_slots.is_empty() {
                    ptr::null_mut()
                } else {
                    arg_slots.as_mut_ptr()
                },
            )
        }
    }
}

/// A function address resolved in a module (or the executable).
///
/// Holding one of these does not own the module: [`Library`] does, and it must
/// outlive every address taken from it.
#[derive(Copy, Clone)]
pub struct Symbol(pub *mut c_void);

/// An open dynamic library.  Dropping it closes the module.
pub struct Library {
    handle: *mut c_void,
}

impl Library {
    /// `ffi.load(name)`: the name gets `.dll` appended when it has no extension,
    /// which is what LuaJIT does on Windows.
    pub fn open(name: &str) -> Result<Library, String> {
        let mut wide: Vec<u16> = name.encode_utf16().collect();
        if !name.contains('.') {
            wide.extend(".dll".encode_utf16());
        }
        wide.push(0);
        // SAFETY: `wide` is NUL-terminated for the duration of the call.
        let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
        if handle.is_null() {
            return Err(format!("cannot load library '{name}'"));
        }
        Ok(Library { handle })
    }

    /// `GetProcAddress(handle, name)`.
    pub fn symbol(&self, name: &str) -> Option<Symbol> {
        let Ok(cname) = std::ffi::CString::new(name) else {
            return None;
        };
        // SAFETY: the handle is live because `self` owns it; `cname` is
        // NUL-terminated.
        let pointer = unsafe { GetProcAddress(self.handle, cname.as_ptr()) };
        (!pointer.is_null()).then_some(Symbol(pointer))
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: this is the only owner and `Drop` runs once.
        unsafe {
            FreeLibrary(self.handle);
        }
    }
}

/// `GetProcAddress(GetModuleHandleW(NULL), name)`: a symbol exported by the
/// executable.  This is where kwxFFI's `wx*` and `kwxApp_*` entries are found,
/// because `CMakeLists.txt` links `wx/kwxffi_exports.def` into the image.
pub fn executable_symbol(name: &str) -> Option<Symbol> {
    let Ok(cname) = std::ffi::CString::new(name) else {
        return None;
    };
    // SAFETY: `GetModuleHandleW(NULL)` names the executable itself; the call
    // returns null only if the process has no image, which cannot happen here.
    let module = unsafe { GetModuleHandleW(ptr::null()) };
    if module.is_null() {
        return None;
    }
    let pointer = unsafe { GetProcAddress(module, cname.as_ptr()) };
    (!pointer.is_null()).then_some(Symbol(pointer))
}
