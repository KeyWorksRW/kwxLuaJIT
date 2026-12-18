//! A thin, safe state wrapper over one ABI's `kwxlua_rt_*` entries.
//!
//! The methods do not validate stack indices: they expose the C API's own
//! contract. A caller must respect it — an index is valid only while the value
//! it names is on the stack, and the state is closed exactly once, when the
//! [`LuaState`] drops.

use std::ffi::{CStr, CString};
use std::os::raw::c_int;

use crate::raw::{self, State};
use crate::Runtime;

/// `LUA_MULTRET`: return every result the function produces.
pub const MULTRET: i32 = -1;

/// `LUA_OK` — the status every entry point reports on success.
const LUA_OK: i32 = 0;

/// A Lua C API status code (`LUA_OK`, `LUA_ERRSYNTAX`, `LUA_ERRRUN`, …).
///
/// The numeric values differ between 5.1 and 5.2+ for some codes, so this
/// preserves the ABI's own number rather than normalising it. Compare against
/// [`Status::OK`] and treat anything else as an error.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Status(c_int);

impl Status {
    /// Success.
    pub const OK: Status = Status(LUA_OK);

    /// Wraps the raw integer this ABI returned.
    pub fn from_raw(code: c_int) -> Status {
        Status(code)
    }

    /// The raw integer, as the ABI defines it.
    pub fn code(self) -> c_int {
        self.0
    }

    /// True for [`Status::OK`].
    pub fn is_ok(self) -> bool {
        self.0 == LUA_OK
    }
}

/// An owned `lua_State` for one compiled-in ABI.
///
/// One state belongs to one runtime; mixing states across ABIs is undefined
/// because the `lua_State` layouts differ. The host keeps at most one live at a
/// time on production paths.
pub struct LuaState {
    state: State,
}

impl LuaState {
    /// `luaL_newstate()` for `runtime`, or `None` if allocation failed.
    pub fn open(runtime: &'static Runtime) -> Option<LuaState> {
        runtime.entry().open().map(|state| LuaState { state })
    }

    /// `luaL_openlibs()`: the standard library set of this ABI.
    pub fn open_libs(&self) {
        self.state.open_libs();
    }

    /// `luaL_loadfile(filename)`.
    pub fn load_file(&self, filename: &str) -> Status {
        match CString::new(filename) {
            Ok(name) => Status(self.state.load_file(&name)),
            // An interior NUL cannot be a valid path; report it as a load failure
            // without touching the state.
            Err(_) => Status(-1),
        }
    }

    /// `luaL_loadbuffer(chunk, #chunk, name)`.
    ///
    /// The length is passed explicitly, so the chunk need not be NUL-terminated
    /// and may contain embedded zeros.
    pub fn load_buffer(&self, chunk: &[u8], name: &str) -> Status {
        match CString::new(name) {
            Ok(chunk_name) => Status(self.state.load_buffer(chunk, &chunk_name)),
            Err(_) => Status(-1),
        }
    }

    /// `lua_pcall(nargs, nresults, errfunc)`.
    pub fn pcall(&self, nargs: i32, nresults: i32, errfunc: i32) -> Status {
        Status(self.state.pcall(nargs, nresults, errfunc))
    }

    /// `lua_tostring(index)`, or `None` when the value is not convertible.
    ///
    /// Invalid UTF-8 is replaced rather than rejected: the value is only ever
    /// surfaced in diagnostics.
    pub fn to_string(&self, index: i32) -> Option<String> {
        self.state.to_string(index)
    }

    /// `lua_pop(count)`; a convenience for `set_top(-count - 1)`.
    pub fn pop(&self, count: i32) {
        self.state.set_top(-count - 1);
    }

    /// `lua_getglobal(name)`.
    pub fn get_global(&self, name: &str) {
        with_cstr(name, |key| self.state.get_global(key));
    }

    /// `lua_setglobal(name)`; pops the value.
    pub fn set_global(&self, name: &str) {
        with_cstr(name, |key| self.state.set_global(key));
    }

    /// `lua_getfield(index, key)`.
    pub fn get_field(&self, index: i32, key: &str) {
        with_cstr(key, |field| self.state.get_field(index, field));
    }

    /// `lua_setfield(index, key)`; pops the value.
    pub fn set_field(&self, index: i32, key: &str) {
        with_cstr(key, |field| self.state.set_field(index, field));
    }

    /// `lua_pushstring(value)`.
    pub fn push_string(&self, value: &str) {
        with_cstr(value, |text| self.state.push_string(text));
    }

    /// `lua_createtable(narray, nrecord)`.
    pub fn create_table(&self, narray: i32, nrecord: i32) {
        self.state.create_table(narray, nrecord);
    }

    /// `lua_rawseti(index, value)`; pops the value.
    pub fn raw_set_i(&self, index: i32, value: i64) {
        self.state.raw_set_i(index, value);
    }

    /// `lua_settop(index)`; a negative index pops relative to the top.
    pub fn set_top(&self, index: i32) {
        self.state.set_top(index);
    }

    /// `lua_istable(index)`.
    pub fn is_table(&self, index: i32) -> bool {
        self.state.is_table(index)
    }

    /// `lua_isfunction(index)`.
    pub fn is_function(&self, index: i32) -> bool {
        self.state.is_function(index)
    }

    /// `kwxlua_rt_register_module(name, factory)`: publishes a module factory's
    /// result in `package.loaded` (and the globals table on 5.1).
    pub fn register_module(&self, name: &str, factory: raw::CFunction) {
        with_cstr(name, |module| self.state.register_module(module, factory));
    }

    /// A borrowed [`raw::StackApi`] over this state.
    ///
    /// This is the handle `kwx-ffi` works through: it exposes the `ffi` surface
    /// of the shim (allocation, metatables, registry references, the trampoline
    /// tables) without `kwx-ffi` ever naming an `ABI`, and without a second
    /// `unsafe` block outside `raw.rs`.
    pub fn stack(&self) -> raw::StackApi {
        self.state.stack()
    }

    /// The raw `lua_State*`, for handing to [`kwx_ffi`]'s teardown.
    ///
    /// Exposed as an opaque pointer: it is a key for per-state bookkeeping, never
    /// something a caller may dereference.
    pub fn raw_state(&self) -> *mut std::os::raw::c_void {
        self.state.stack().raw_state()
    }
}

/// Runs `body` with a NUL-terminated copy of `text`, or does nothing when `text`
/// contains an interior NUL (which no Lua name or string literal can carry).
fn with_cstr(text: &str, body: impl FnOnce(&CStr)) {
    if let Ok(cstring) = CString::new(text) {
        body(&cstring);
    }
}
