//! The only `unsafe` surface in `lua-host`.
//!
//! Everything below mirrors `src/rt_table.h` and `src/rt_shim.h` from the C
//! side: the `struct kwxlua_rt` field order, the NULL-terminated
//! `kwxlua_rt_all[]` table and its count. The layout is shared by name and
//! position, so a field that is reordered or omitted here silently shifts every
//! later function-pointer offset. Change it only together with `rt_table.h`.
//!
//! No library is loaded at runtime. `kwxlua_rt_all` is a link-time symbol: the
//! archive that CMake built (`libkwxlua_rt_static.a`) defines it, and the
//! entries it points at are the per-version `v<NN>_kwxlua_rt` consts.

use std::ffi::CStr;
use std::os::raw::{c_char, c_int, c_longlong, c_void};

/// Matches `kwxlua_rt_ffi_invoke_fn` in `rt_shim.h`.
///
/// The Rust half of every Lua-visible `ffi` function.  It returns the number of
/// results pushed, or `-1` after pushing an error string; the C shim calls
/// `lua_error` only *after* this function has returned, so no `longjmp` ever
/// crosses a live Rust frame.
pub type FfiInvoke = unsafe extern "C" fn(*mut c_void, *const c_void, c_int) -> c_int;

/// Matches `kwxlua_rt_callback_fn` in `rt_shim.h`: the function every callback
/// trampoline routes through.  The table entry and live state identify the ABI
/// without the trampoline having to know it; the six words are the arguments.
pub type CallbackFn = unsafe extern "C" fn(
    *const c_void,
    *mut c_void,
    c_int,
    c_int,
    u64,
    u64,
    u64,
    u64,
    u64,
    u64,
) -> u64;

/// Matches `kwxlua_rt_cfunction` in `rt_shim.h`: `int (*)(struct lua_State *)`.
///
/// `lua_State` is opaque here, so it is represented as `*mut c_void`.
pub type CFunction = unsafe extern "C" fn(*mut c_void) -> c_int;

/// One ABI's table entry, layout-identical to `struct kwxlua_rt`.
#[repr(C)]
pub struct Rt {
    tag: *const c_char,
    major: c_int,
    minor: c_int,
    patch: c_int,
    open: unsafe extern "C" fn() -> *mut c_void,
    close: unsafe extern "C" fn(*mut c_void),
    loadfile: unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int,
    loadbuffer: unsafe extern "C" fn(*mut c_void, *const c_char, usize, *const c_char) -> c_int,
    pcall: unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int) -> c_int,
    tostring: unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char,
    pushstring: unsafe extern "C" fn(*mut c_void, *const c_char),
    settop: unsafe extern "C" fn(*mut c_void, c_int),
    getglobal: unsafe extern "C" fn(*mut c_void, *const c_char),
    setglobal: unsafe extern "C" fn(*mut c_void, *const c_char),
    getfield: unsafe extern "C" fn(*mut c_void, c_int, *const c_char),
    setfield: unsafe extern "C" fn(*mut c_void, c_int, *const c_char),
    createtable: unsafe extern "C" fn(*mut c_void, c_int, c_int),
    rawseti: unsafe extern "C" fn(*mut c_void, c_int, c_longlong),
    istable: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    isfunction: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    openlibs: unsafe extern "C" fn(*mut c_void),
    register_module: unsafe extern "C" fn(*mut c_void, *const c_char, CFunction),
    version: unsafe extern "C" fn() -> c_int,
    abi_tag: unsafe extern "C" fn() -> *const c_char,

    // ---- Phase 5: the `ffi` module's surface. Field order mirrors
    // `struct kwxlua_rt` in src/rt_table.h exactly; see the note at the top.
    ffi_invoke: FfiInvoke,
    ffi_set_invoker: unsafe extern "C" fn(FfiInvoke, *const c_void),
    ffi_push_function: unsafe extern "C" fn(*mut c_void, c_int),
    ffi_error: unsafe extern "C" fn(*mut c_void) -> c_int,
    set_callback_handler: unsafe extern "C" fn(CallbackFn, *const c_void, *mut c_void),
    callback_addr: unsafe extern "C" fn(c_int, c_int) -> *mut c_void,
    raise: unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int,

    gettop: unsafe extern "C" fn(*mut c_void) -> c_int,
    pushnil: unsafe extern "C" fn(*mut c_void),
    pushinteger: unsafe extern "C" fn(*mut c_void, c_longlong),
    pushnumber: unsafe extern "C" fn(*mut c_void, f64),
    pushboolean: unsafe extern "C" fn(*mut c_void, c_int),
    pushlightuserdata: unsafe extern "C" fn(*mut c_void, *mut c_void),
    pushvalue: unsafe extern "C" fn(*mut c_void, c_int),
    pushlstring: unsafe extern "C" fn(*mut c_void, *const c_char, usize),
    luatype: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    toboolean: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    tointeger: unsafe extern "C" fn(*mut c_void, c_int, *mut c_longlong) -> c_int,
    tonumber: unsafe extern "C" fn(*mut c_void, c_int, *mut f64) -> c_int,
    touserdata: unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void,
    rawlen: unsafe extern "C" fn(*mut c_void, c_int) -> u64,
    registry_index: unsafe extern "C" fn() -> c_int,
    rawgeti: unsafe extern "C" fn(*mut c_void, c_int, c_longlong),
    rawget: unsafe extern "C" fn(*mut c_void, c_int),
    rawset: unsafe extern "C" fn(*mut c_void, c_int),
    getmetatable: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    setmetatable: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    newuserdata: unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void,
    registry_ref: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    registry_unref: unsafe extern "C" fn(*mut c_void, c_int),
    insert: unsafe extern "C" fn(*mut c_void, c_int),
    next: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    remove: unsafe extern "C" fn(*mut c_void, c_int),
}

// SAFETY: an `Rt` is the read-only `struct kwxlua_rt` from the archive's `.rdata`.
// It is initialised once at load time, is never written, and the `&'static` it is
// reached through has no interior mutability. Rust cannot infer that across raw
// function pointers, so the two marker impls are stated here — next to the
// layout they defend — rather than at every sharing site.
unsafe impl Sync for Rt {}
// SAFETY: the same argument; a shared handle may cross a thread boundary.
unsafe impl Send for Rt {}

// The C declaration is `const struct kwxlua_rt *const kwxlua_rt_all[]`.
// Declaring an element type and taking the static's address yields the address
// of the array's first element, which is exactly this symbol's value. The table
// is NULL-terminated; `kwxlua_rt_all_count` repeats its length.
extern "C" {
    static kwxlua_rt_all: *const Rt;
    static kwxlua_rt_all_count: c_int;
}

/// Reads the compiled-in table into a vector of entry pointers.
pub(crate) fn entries() -> Vec<&'static Rt> {
    // SAFETY: the symbols come from the linked archive. `&kwxlua_rt_all` is the
    // address of the first element because the C object is an array of pointers;
    // `kwxlua_rt_all_count` bounds the valid range, and each pointer up to it was
    // written by the generator (`cmake/lua_upstream.cmake`) from a `v<NN>_kwxlua_rt`
    // const, so it is non-null and `'static`.
    unsafe {
        let base = &kwxlua_rt_all as *const *const Rt;
        let count = kwxlua_rt_all_count;
        if count <= 0 {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(count as usize);
        for index in 0..count as usize {
            let entry = *base.add(index);
            if entry.is_null() {
                break;
            }
            out.push(&*entry);
        }
        out
    }
}

impl Rt {
    /// `"v51"` .. `"v55"`, the tag the table was generated with.
    pub(crate) fn tag(&self) -> &'static str {
        // SAFETY: `tag` points at a string literal baked into the shim object.
        unsafe { CStr::from_ptr(self.tag) }
            .to_str()
            .unwrap_or("v??")
    }

    /// The `major`, `minor`, `patch` fields carried in the table entry.
    pub(crate) fn version_fields(&self) -> (i32, i32, i32) {
        (self.major, self.minor, self.patch)
    }

    /// Calls this ABI's `kwxlua_rt_version`, `major*10000 + minor*100 + patch`.
    pub(crate) fn version_number(&self) -> i32 {
        // SAFETY: a function pointer from the table, non-null by construction.
        unsafe { (self.version)() }
    }

    /// Calls this ABI's `kwxlua_rt_abi_tag`, the upstream `LUA_RELEASE` string.
    pub(crate) fn abi_tag(&self) -> &'static str {
        // SAFETY: returns a pointer to a string literal in the shim object.
        let pointer = unsafe { (self.abi_tag)() };
        if pointer.is_null() {
            return "unknown";
        }
        unsafe { CStr::from_ptr(pointer) }
            .to_str()
            .unwrap_or("unknown")
    }

    /// `luaL_newstate()`, or `None` if allocation failed.
    pub(crate) fn open(&'static self) -> Option<State> {
        // SAFETY: a function pointer from the table; it returns a fresh state or null.
        let state = unsafe { (self.open)() };
        if state.is_null() {
            None
        } else {
            Some(State { rt: self, state })
        }
    }
}

/// An owned `lua_State*` for exactly one ABI.
///
/// This is the sole owner of the pointer: `Drop` calls that ABI's
/// `kwxlua_rt_close` exactly once. Teardown order in the host must therefore
/// reach this object only after wxWidgets has been shut down, because
/// `lua_close` frees the FFI callback slots that live wxWidgets objects still
/// reference during destruction.
pub(crate) struct State {
    rt: &'static Rt,
    state: *mut c_void,
}

impl State {
    pub(crate) fn open_libs(&self) {
        // SAFETY: `state` is live for the lifetime of `self`.
        unsafe { (self.rt.openlibs)(self.state) }
    }

    pub(crate) fn load_file(&self, filename: &CStr) -> i32 {
        // SAFETY: `filename` is a valid NUL-terminated string; `state` is live.
        unsafe { (self.rt.loadfile)(self.state, filename.as_ptr()) }
    }

    pub(crate) fn load_buffer(&self, chunk: &[u8], name: &CStr) -> i32 {
        // SAFETY: `chunk` and `name` outlive the call; `state` is live. The length
        // is passed explicitly, so `chunk` need not be NUL-terminated.
        unsafe {
            (self.rt.loadbuffer)(
                self.state,
                chunk.as_ptr() as *const c_char,
                chunk.len(),
                name.as_ptr(),
            )
        }
    }

    pub(crate) fn pcall(&self, nargs: i32, nresults: i32, errfunc: i32) -> i32 {
        // SAFETY: `state` is live; argument counts are the caller's contract.
        unsafe { (self.rt.pcall)(self.state, nargs, nresults, errfunc) }
    }

    pub(crate) fn to_string(&self, index: i32) -> Option<String> {
        // SAFETY: `state` is live. The returned pointer is valid until the stack
        // value at `index` is removed or converted, which happens after this
        // borrow ends; the copy is made before returning.
        let pointer = unsafe { (self.rt.tostring)(self.state, index) };
        if pointer.is_null() {
            return None;
        }
        Some(
            unsafe { CStr::from_ptr(pointer) }
                .to_string_lossy()
                .into_owned(),
        )
    }

    pub(crate) fn push_string(&self, value: &CStr) {
        // SAFETY: `value` is NUL-terminated; `state` is live.
        unsafe { (self.rt.pushstring)(self.state, value.as_ptr()) }
    }

    /// `lua_settop(state, index)`. A negative index pops relative to the top.
    pub(crate) fn set_top(&self, index: i32) {
        // SAFETY: `state` is live; `index` is the caller's contract.
        unsafe { (self.rt.settop)(self.state, index) }
    }

    pub(crate) fn get_global(&self, name: &CStr) {
        // SAFETY: `name` is NUL-terminated; `state` is live.
        unsafe { (self.rt.getglobal)(self.state, name.as_ptr()) }
    }

    pub(crate) fn set_global(&self, name: &CStr) {
        // SAFETY: `name` is NUL-terminated; `state` is live.
        unsafe { (self.rt.setglobal)(self.state, name.as_ptr()) }
    }

    pub(crate) fn get_field(&self, index: i32, key: &CStr) {
        // SAFETY: `key` is NUL-terminated; `state` is live.
        unsafe { (self.rt.getfield)(self.state, index, key.as_ptr()) }
    }

    pub(crate) fn set_field(&self, index: i32, key: &CStr) {
        // SAFETY: `key` is NUL-terminated; `state` is live.
        unsafe { (self.rt.setfield)(self.state, index, key.as_ptr()) }
    }

    pub(crate) fn create_table(&self, narray: i32, nrecord: i32) {
        // SAFETY: `state` is live; sizes are the caller's contract.
        unsafe { (self.rt.createtable)(self.state, narray, nrecord) }
    }

    pub(crate) fn raw_set_i(&self, index: i32, value: i64) {
        // SAFETY: `state` is live; `index` must address a table on the stack.
        unsafe { (self.rt.rawseti)(self.state, index, value as c_longlong) }
    }

    pub(crate) fn is_table(&self, index: i32) -> bool {
        // SAFETY: `state` is live.
        unsafe { (self.rt.istable)(self.state, index) != 0 }
    }

    pub(crate) fn is_function(&self, index: i32) -> bool {
        // SAFETY: `state` is live.
        unsafe { (self.rt.isfunction)(self.state, index) != 0 }
    }

    pub(crate) fn register_module(&self, name: &CStr, factory: CFunction) {
        // SAFETY: `name` is NUL-terminated; `factory` has the C `lua_CFunction`
        // shape for this ABI; `state` is live.
        unsafe { (self.rt.register_module)(self.state, name.as_ptr(), factory) }
    }

    /// A [`StackApi`] borrowing this state.  Used by `kwx-ffi` and its tests.
    pub fn stack(&self) -> StackApi {
        StackApi {
            rt: self.rt,
            state: self.state,
        }
    }
}

/// A borrowed view of one ABI's table entry plus a live state.
///
/// This is what `kwx-ffi` receives at every Lua-visible entry point: the shim
/// hands it the state pointer and its own table entry, so the Rust side never
/// needs to know which ABI it is running under.  Nothing here is version
/// specific — the shim absorbed every difference.
///
/// The view is `Copy` and owns nothing.  It must not outlive the state.
#[derive(Copy, Clone)]
pub struct StackApi {
    rt: &'static Rt,
    state: *mut c_void,
}

impl StackApi {
    /// Wraps a state pointer and its table entry.
    ///
    /// # Safety
    ///
    /// `state` must be a live state created by ABI `entry`, and the caller must
    /// not use the view after that state is closed.
    pub unsafe fn from_raw(state: *mut c_void, entry: *const c_void) -> StackApi {
        // SAFETY: the caller guarantees `entry` points at one of the table's
        // `'static` entries, which the archive never frees.
        StackApi {
            rt: &*(entry as *const Rt),
            state,
        }
    }

    /// The raw state pointer, for the callback hand-off.
    pub fn raw_state(self) -> *mut c_void {
        self.state
    }

    pub fn rt(self) -> &'static Rt {
        self.rt
    }

    pub fn registry_index(self) -> c_int {
        // SAFETY: no arguments, no state access.
        unsafe { (self.rt.registry_index)() }
    }

    pub fn get_top(self) -> c_int {
        // SAFETY: the state is live (see `from_raw`).
        unsafe { (self.rt.gettop)(self.state) }
    }

    pub fn push_nil(self) {
        // SAFETY: the state is live.
        unsafe { (self.rt.pushnil)(self.state) }
    }

    pub fn push_integer(self, value: i64) {
        // SAFETY: the state is live.
        unsafe { (self.rt.pushinteger)(self.state, value as c_longlong) }
    }

    pub fn push_number(self, value: f64) {
        // SAFETY: the state is live.
        unsafe { (self.rt.pushnumber)(self.state, value) }
    }

    pub fn push_boolean(self, value: bool) {
        // SAFETY: the state is live.
        unsafe { (self.rt.pushboolean)(self.state, c_int::from(value)) }
    }

    /// `lua_pushlightuserdata`.  A light userdata carries no ownership, and the
    /// pointer is only stored, never dereferenced here.
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    pub fn push_light_userdata(self, pointer: *mut c_void) {
        // SAFETY: the state is live; light userdata carries no ownership.
        unsafe { (self.rt.pushlightuserdata)(self.state, pointer) }
    }

    pub fn push_value(self, index: c_int) {
        // SAFETY: the state is live; `index` is the caller's contract.
        unsafe { (self.rt.pushvalue)(self.state, index) }
    }

    pub fn push_lstring(self, bytes: &[u8]) {
        // SAFETY: `bytes` outlives the call and its length is explicit, so it
        // need not be NUL-terminated and may contain zeros.
        unsafe { (self.rt.pushlstring)(self.state, bytes.as_ptr() as *const c_char, bytes.len()) }
    }

    pub fn type_of(self, index: c_int) -> c_int {
        // SAFETY: the state is live.
        unsafe { (self.rt.luatype)(self.state, index) }
    }

    pub fn to_boolean(self, index: c_int) -> bool {
        // SAFETY: the state is live.
        unsafe { (self.rt.toboolean)(self.state, index) != 0 }
    }

    pub fn to_integer(self, index: c_int) -> Option<i64> {
        let mut out: c_longlong = 0;
        // SAFETY: `out` is writable for the call and the state is live; the shim
        // reports conversion success explicitly.
        let ok = unsafe { (self.rt.tointeger)(self.state, index, &mut out) };
        (ok != 0).then_some(out as i64)
    }

    pub fn to_number(self, index: c_int) -> Option<f64> {
        let mut out: f64 = 0.0;
        // SAFETY: as `to_integer`.
        let ok = unsafe { (self.rt.tonumber)(self.state, index, &mut out) };
        (ok != 0).then_some(out)
    }

    /// The bytes of the string at `index`, copied out before returning.
    pub fn to_bytes(self, index: c_int) -> Option<Vec<u8>> {
        // SAFETY: the pointer is valid until the value at `index` is removed or
        // converted; the copy is made before that, and the length comes from the
        // same value.
        let pointer = unsafe { (self.rt.tostring)(self.state, index) };
        if pointer.is_null() {
            return None;
        }
        let length = unsafe { (self.rt.rawlen)(self.state, index) } as usize;
        let bytes = unsafe { std::slice::from_raw_parts(pointer as *const u8, length) };
        Some(bytes.to_vec())
    }

    pub fn to_user_data(self, index: c_int) -> *mut c_void {
        // SAFETY: the state is live; the pointer borrows whatever the value names.
        unsafe { (self.rt.touserdata)(self.state, index) }
    }

    pub fn raw_len(self, index: c_int) -> u64 {
        // SAFETY: the state is live.
        unsafe { (self.rt.rawlen)(self.state, index) }
    }

    pub fn raw_get_i(self, index: c_int, key: i64) {
        // SAFETY: the state is live; `index` must address a table.
        unsafe { (self.rt.rawgeti)(self.state, index, key as c_longlong) }
    }

    pub fn raw_get(self, index: c_int) {
        // SAFETY: the state is live; the top value is the key.
        unsafe { (self.rt.rawget)(self.state, index) }
    }

    /// `lua_rawget` with a string key pushed for you: reads a table field bypassing
    /// any metatable.  Needed by an `__index` handler that must inspect its own
    /// markers without re-entering itself.
    pub fn raw_get_field(self, index: c_int, key: &str) {
        self.push_str(key);
        self.raw_get(index);
    }

    pub fn raw_set(self, index: c_int) {
        // SAFETY: the state is live; the top two values are key and value.
        unsafe { (self.rt.rawset)(self.state, index) }
    }

    pub fn get_metatable(self, index: c_int) -> bool {
        // SAFETY: the state is live.
        unsafe { (self.rt.getmetatable)(self.state, index) != 0 }
    }

    pub fn set_metatable(self, index: c_int) {
        // SAFETY: the state is live; the top value must be a table or nil.
        unsafe {
            (self.rt.setmetatable)(self.state, index);
        }
    }

    pub fn new_user_data(self, size: usize) -> *mut c_void {
        // SAFETY: the state is live; the allocation is owned by the collector.
        unsafe { (self.rt.newuserdata)(self.state, size) }
    }

    pub fn registry_ref(self, index: c_int) -> c_int {
        // SAFETY: the state is live; `index` is the caller's contract.
        unsafe { (self.rt.registry_ref)(self.state, index) }
    }

    pub fn registry_unref(self, reference: c_int) {
        // SAFETY: the state is live; `reference` came from `registry_ref`.
        unsafe { (self.rt.registry_unref)(self.state, reference) }
    }

    pub fn insert(self, index: c_int) {
        // SAFETY: the state is live; `index` is the caller's contract.
        unsafe { (self.rt.insert)(self.state, index) }
    }

    pub fn next(self, index: c_int) -> bool {
        // SAFETY: the state is live; the top value must be the previous key.
        unsafe { (self.rt.next)(self.state, index) != 0 }
    }

    pub fn set_top(self, index: c_int) {
        // SAFETY: the state is live; `index` is the caller's contract.
        unsafe { (self.rt.settop)(self.state, index) }
    }

    /// `lua_pushstring` from a Rust `&str`, ignoring an interior NUL (which no
    /// name or literal this module builds can hold).
    pub fn push_str(self, value: &str) {
        if let Ok(text) = std::ffi::CString::new(value) {
            self.push_cstr(&text);
        }
    }

    /// `lua_pushstring` from a NUL-terminated string.
    pub fn push_cstr(self, value: &std::ffi::CStr) {
        // SAFETY: `value` is NUL-terminated and the state is live.
        unsafe { (self.rt.pushstring)(self.state, value.as_ptr()) }
    }

    pub fn create_table(self, narray: c_int, nrecord: c_int) {
        // SAFETY: the state is live; sizes are the caller's contract.
        unsafe { (self.rt.createtable)(self.state, narray, nrecord) }
    }

    pub fn get_global(self, name: &str) {
        // SAFETY: `name` is NUL-terminated for the call and the state is live.
        if let Ok(text) = std::ffi::CString::new(name) {
            unsafe { (self.rt.getglobal)(self.state, text.as_ptr()) }
        }
    }

    pub fn set_global(self, name: &str) {
        // SAFETY: `name` is NUL-terminated for the call and the state is live.
        if let Ok(text) = std::ffi::CString::new(name) {
            unsafe { (self.rt.setglobal)(self.state, text.as_ptr()) }
        }
    }

    pub fn get_field(self, index: c_int, key: &str) {
        // SAFETY: `key` is NUL-terminated for the call and the state is live.
        if let Ok(text) = std::ffi::CString::new(key) {
            unsafe { (self.rt.getfield)(self.state, index, text.as_ptr()) }
        }
    }

    pub fn set_field(self, index: c_int, key: &str) {
        // SAFETY: `key` is NUL-terminated for the call and the state is live.
        if let Ok(text) = std::ffi::CString::new(key) {
            unsafe { (self.rt.setfield)(self.state, index, text.as_ptr()) }
        }
    }

    pub fn is_table(self, index: c_int) -> bool {
        // SAFETY: the state is live.
        unsafe { (self.rt.istable)(self.state, index) != 0 }
    }

    pub fn is_function(self, index: c_int) -> bool {
        // SAFETY: the state is live.
        unsafe { (self.rt.isfunction)(self.state, index) != 0 }
    }

    /// `lua_remove(index)`: remove the element at `index`, shifting down.
    pub fn remove(self, index: c_int) {
        // SAFETY: the state is live; `index` is the caller's contract.
        unsafe { (self.rt.remove)(self.state, index) }
    }

    /// `lua_pcall`: calls the function at the top with `nargs` arguments.
    pub fn pcall(self, nargs: c_int, nresults: c_int, errfunc: c_int) -> crate::Status {
        // SAFETY: the state is live; counts are the caller's contract.
        crate::Status::from_raw(unsafe { (self.rt.pcall)(self.state, nargs, nresults, errfunc) })
    }

    /// The raw bytes pointer `lua_tolstring` returns for the value at `index`.
    ///
    /// Unlike `to_bytes`, this does not copy: it is the address of the string's
    /// own storage, which stays valid while the value is on the stack.  Used for
    /// `ffi.cast('const char*', s)`.
    pub fn string_pointer(self, index: c_int) -> Option<*const u8> {
        // SAFETY: the state is live; the pointer is valid while the value is.
        let pointer = unsafe { (self.rt.tostring)(self.state, index) };
        (!pointer.is_null()).then_some(pointer as *const u8)
    }

    pub fn ffi_push_function(self, op: c_int) {
        // SAFETY: the state is live.
        unsafe { (self.rt.ffi_push_function)(self.state, op) }
    }

    pub fn ffi_set_invoker(self, invoke: FfiInvoke) {
        // SAFETY: the shim only stores both pointers.
        unsafe { (self.rt.ffi_set_invoker)(invoke, self.rt as *const Rt as *const c_void) }
    }

    pub fn set_callback_handler(self, handler: CallbackFn) {
        // SAFETY: the shim only stores the pointer and the two handles.
        unsafe {
            (self.rt.set_callback_handler)(
                handler,
                self.rt as *const Rt as *const c_void,
                self.state,
            )
        }
    }

    pub fn callback_addr(self, family: c_int, slot: c_int) -> *mut c_void {
        // SAFETY: reads two static tables, allocates nothing.
        unsafe { (self.rt.callback_addr)(family, slot) }
    }

    /// Raises `message` as a Lua error; never returns.
    pub fn raise(self, message: &str) -> ! {
        // An interior NUL cannot be passed to the C string; substitute a space
        // rather than refuse, because the message is diagnostic only.
        let cleaned = message.replace('\0', " ");
        let cstring = std::ffi::CString::new(cleaned)
            .unwrap_or_else(|_| std::ffi::CString::new("ffi error").expect("constant"));
        // SAFETY: `cstring` outlives the call, which never returns.
        unsafe {
            (self.rt.raise)(self.state, cstring.as_ptr());
        }
        unreachable!("kwxlua_rt_raise returned")
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // SAFETY: this is the single owner of the pointer; `Drop` runs exactly
        // once, so `lua_close` is called exactly once.
        unsafe { (self.rt.close)(self.state) }
    }
}
