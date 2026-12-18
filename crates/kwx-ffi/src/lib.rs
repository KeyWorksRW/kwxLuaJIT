//! `require("ffi")` for the kwxLua host: a LuaJIT-compatible `ffi` module.
//!
//! # What this is
//!
//! A Rust implementation of the `ffi` subset this repository uses (measured in
//! `.private/luaport/feasibility.md` D3.1): `new`, `cast`, `typeof`, `string`,
//! `sizeof`, `fill`, `C`, `load`, `os`, `abi`, and a `cdef` that records without
//! raising.  It runs on the five unmodified upstream Lua releases, so it depends
//! only on the version-neutral shim in `src/rt_shim.c`, never on LuaJIT.
//!
//! # Entry points and the no-`longjmp` rule
//!
//! The shim exposes one C closure per Lua-visible function; the function's `op`
//! is an upvalue and the body calls [`invoke`].  [`invoke`] returns a result
//! count, or `-1` after pushing an error string; `lua_error` then runs in C,
//! **after the Rust frame has returned**.  Every entry point is wrapped in
//! [`std::panic::catch_unwind`], so a Rust bug becomes a catchable Lua error
//! instead of a process abort.
//!
//! # Per-state data
//!
//! [`FfiState`] (type arena, `cdef` history, callback pool, limits) lives in a
//! thread-local map keyed by the raw `lua_State*`.  The host keeps at most one
//! live state per process on production paths, and a state is single-threaded,
//! so a thread-local keyed by the pointer is exact.

mod callback;
mod cdata;
mod cdef;
mod ctype;
mod dynlib;
mod entries;
mod ffi;
mod limits;

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::raw::{c_int, c_void};
use std::panic::{catch_unwind, AssertUnwindSafe};

use lua_host::{CallbackFn, FfiInvoke, StackApi};

pub use limits::Limits;

use callback::CallbackPool;
use cdata::TypeArena;
use cdef::Cdefs;

/// The `op` operands baked into each C closure's upvalue.
///
/// These numbers are the module's internal ABI with the shim.  They must stay
/// stable: a state that already holds `ffi.new`'s closure cannot renumber it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(i32)]
pub(crate) enum Op {
    New = 1,
    Cast = 2,
    Typeof = 3,
    String = 4,
    Sizeof = 5,
    Fill = 6,
    Cdef = 7,
    Load = 8,
    Abi = 9,
    IsType = 10,
    Gc = 11,
    Offsetof = 12,
    Metatype = 13,
    /// Phase 10 extension: report or raise this state's resource caps.  No
    /// LuaJIT program can call this (LuaJIT has no such entry), so reaching it
    /// is always a deliberate opt-in.
    Limits = 14,
    Index = 20,
    NewIndex = 21,
    Eq = 22,
    ToString = 23,
    Call = 24,
    Tonumber = 25,
    Release = 40,
    PreloadFfi = 50,
}

impl Op {
    pub(crate) fn from_i32(value: c_int) -> Option<Op> {
        Some(match value {
            1 => Op::New,
            2 => Op::Cast,
            3 => Op::Typeof,
            4 => Op::String,
            5 => Op::Sizeof,
            6 => Op::Fill,
            7 => Op::Cdef,
            8 => Op::Load,
            9 => Op::Abi,
            10 => Op::IsType,
            11 => Op::Gc,
            12 => Op::Offsetof,
            13 => Op::Metatype,
            14 => Op::Limits,
            20 => Op::Index,
            21 => Op::NewIndex,
            22 => Op::Eq,
            23 => Op::ToString,
            24 => Op::Call,
            25 => Op::Tonumber,
            40 => Op::Release,
            50 => Op::PreloadFfi,
            _ => return None,
        })
    }
}

thread_local! {
    /// The `FfiState` of every live state, keyed by its raw pointer.
    ///
    /// A state is single-threaded here, so a thread-local keyed by the pointer is
    /// exact; the module never touches a state from another thread.
    static STATES: RefCell<HashMap<usize, FfiState>> = RefCell::new(HashMap::new());
}

/// Everything one Lua state owns for this module.
#[derive(Default)]
pub(crate) struct FfiState {
    pub types: TypeArena,
    pub cdefs: Cdefs,
    pub callbacks: CallbackPool,
    pub limits: Limits,
    pub libraries: Vec<dynlib::LoadedLibrary>,
}

/// Runs `body` with the [`FfiState`] for `api`'s state, creating it on first use.
pub(crate) fn with_state<R>(api: StackApi, body: impl FnOnce(&mut FfiState, StackApi) -> R) -> R {
    let key = api.raw_state() as usize;
    STATES.with(|states| {
        let mut states = states.borrow_mut();
        let state = states.entry(key).or_default();
        body(state, api)
    })
}

/// Drops the state entry when the host closes a state, so a recycled
/// `lua_State*` cannot inherit a stale arena.
pub fn forget_state(raw_state: *mut c_void) {
    STATES.with(|states| {
        states.borrow_mut().remove(&(raw_state as usize));
    });
}

// ---------------------------------------------------------------------------
// Public installation
// ---------------------------------------------------------------------------

/// Installs `require("ffi")` into `api`'s state.
///
/// Call once per state after `open_libs` and before user code runs.  The Rust
/// invoker and the callback router are process-global, so re-installing them for
/// a second state is harmless — they store the same function pointers, and each
/// call also publishes the live (table, state) pair the trampolines need.
pub fn install(api: StackApi) {
    api.ffi_set_invoker(invoke as FfiInvoke);
    api.set_callback_handler(callback_handler as CallbackFn);

    // `package.preload["ffi"] = <PreloadFfi closure>`.  The closure builds the
    // module table on first `require`; nothing per-state is frozen at install
    // time.
    api.get_global("package");
    if api.is_table(-1) {
        api.get_field(-1, "preload");
        if api.is_table(-1) {
            api.ffi_push_function(Op::PreloadFfi as c_int);
            api.set_field(-2, "ffi");
        }
        api.set_top(-1);
    }
    api.set_top(0);
}

/// Builds the `ffi` module table and leaves it on the stack.
///
/// Called from the preload closure.  Everything it installs is a shim closure or
/// a plain value; per-state data is looked up lazily by [`with_state`].
pub(crate) fn build_module(api: StackApi) {
    api.create_table(0, 24);
    for (op, name) in [
        (Op::New, "new"),
        (Op::Cast, "cast"),
        (Op::Typeof, "typeof"),
        (Op::String, "string"),
        (Op::Sizeof, "sizeof"),
        (Op::Fill, "fill"),
        (Op::Cdef, "cdef"),
        (Op::Load, "load"),
        (Op::Abi, "abi"),
        (Op::IsType, "istype"),
        (Op::Gc, "gc"),
        (Op::Offsetof, "offsetof"),
        (Op::Metatype, "metatype"),
        (Op::Limits, "limits"),
        (Op::Release, "release"),
    ] {
        api.ffi_push_function(op as c_int);
        api.set_field(-2, name);
    }

    // `ffi.os`: `lua/wx/debug_agent.lua:34` branches on `ffi.os == "Windows"`.
    api.push_str("Windows");
    api.set_field(-2, "os");

    // `ffi.C`: a table whose metatable `__index` resolves an exported symbol and
    // calls it through libffi with the signature `cdef` recorded.
    api.create_table(0, 0);
    api.push_boolean(true);
    api.set_field(-2, entries::KIND_C_FIELD);
    api.create_table(0, 1);
    api.ffi_push_function(Op::Index as c_int);
    api.set_field(-2, "__index");
    api.set_metatable(-2);
    api.set_field(-2, "C");
}

// ---------------------------------------------------------------------------
// The Rust invoker
// ---------------------------------------------------------------------------

/// The single `extern "C"` entry every `ffi.*` closure calls.
///
/// Returns the number of results left on the stack, or `-1` with an error string
/// on top.  A caught panic is converted to that error form, so no Rust unwind
/// ever reaches C.
///
/// # Safety
///
/// Called from C with a live `state` and the table entry for the ABI that owns
/// it.
unsafe extern "C" fn invoke(state: *mut c_void, rt: *const c_void, op: c_int) -> c_int {
    let api = StackApi::from_raw(state, rt);
    let Some(op) = Op::from_i32(op) else {
        return push_error(api, "ffi: unknown entry point");
    };

    match catch_unwind(AssertUnwindSafe(|| entries::dispatch(api, op))) {
        Ok(Ok(results)) => results,
        Ok(Err(message)) => push_error(api, &message),
        Err(payload) => push_error(
            api,
            &format!("ffi: internal error: {}", panic_message(&payload)),
        ),
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        String::from("panic")
    }
}

/// Pushes `message` and returns `-1`, the shim's error signal.
fn push_error(api: StackApi, message: &str) -> c_int {
    api.push_str(message);
    -1
}

/// The router every callback trampoline calls.
///
/// # Safety
///
/// Called from C with a live state and the owning ABI's table entry.
unsafe extern "C" fn callback_handler(
    rt: *const c_void,
    state: *mut c_void,
    family: c_int,
    slot: c_int,
    a0: u64,
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
) -> u64 {
    let api = StackApi::from_raw(state, rt);
    let words = [a0, a1, a2, a3, a4, a5];
    match catch_unwind(AssertUnwindSafe(|| {
        entries::run_callback(api, family, slot, &words)
    })) {
        Ok(Ok(value)) => value,
        Ok(Err(message)) => api.raise(&message),
        Err(payload) => api.raise(&format!(
            "ffi: internal error in callback: {}",
            panic_message(&payload)
        )),
    }
}
