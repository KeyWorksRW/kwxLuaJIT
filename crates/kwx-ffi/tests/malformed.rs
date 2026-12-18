//! Malformed input at the `ffi` boundary is rejected, never fatal.
//!
//! Phase 10's contract: the bridge is the part of this architecture that can
//! actually be hardened, so an input it cannot honour must become a **catchable
//! Lua error**.  A process abort here would be a defect even though the
//! interpreter itself (upstream C) makes no such promise.
//!
//! The cases are the four the plan names — an unparseable ctype, a read past a
//! cdata's declared size, `ffi.string` on a non-pointer, and a callback invoked
//! after `release` — plus the per-state cap opt-in that `ffi.limits` exposes.
//!
//! The harness matches `compat.rs`: one state per compiled-in ABI, the same
//! `eval` shape, so both suites exercise all five releases in one run.

use lua_host::{LuaState, Runtime, Version};

/// Opens a fresh state for `version` with `ffi` installed, or `None` when that
/// release is not compiled into the build.
fn state_for(version: Version) -> Option<LuaState> {
    let runtime = Runtime::select(version)?;
    let state = LuaState::open(runtime).expect("luaL_newstate");
    state.open_libs();
    kwx_ffi::install(state.stack());
    Some(state)
}

/// Runs `chunk`, which must raise, and returns the error message.
///
/// The call is protected (`lua_pcall` from Rust), so a rejected input that
/// aborted the process instead would fail the test binary outright — which is
/// exactly the assertion this suite exists to make.
fn eval_error(state: &LuaState, chunk: &str) -> String {
    let source = format!("local ffi = require('ffi')\n{chunk}");
    let status = state.load_buffer(source.as_bytes(), "=(malformed)");
    assert!(
        status.is_ok(),
        "{chunk}: the chunk itself must load, only the call may raise"
    );
    let status = state.pcall(0, 0, 0);
    assert!(
        !status.is_ok(),
        "{chunk}: expected a Lua error, got success"
    );
    let message = state
        .to_string(-1)
        .unwrap_or_else(|| String::from("(non-string error)"));
    state.pop(1);
    message
}

/// Runs `chunk`, which must succeed, and returns the string form of its first
/// result (`"nil"` when it returns nothing).
fn eval_ok(state: &LuaState, chunk: &str) -> String {
    let source = format!("local ffi = require('ffi')\n{chunk}");
    let status = state.load_buffer(source.as_bytes(), "=(malformed)");
    if !status.is_ok() {
        let message = state.to_string(-1).unwrap_or_default();
        panic!("chunk failed to load: {message}\nchunk: {chunk}");
    }
    let status = state.pcall(0, 1, 0);
    if !status.is_ok() {
        let message = state.to_string(-1).unwrap_or_default();
        panic!("chunk raised: {message}\nchunk: {chunk}");
    }
    let value = state.to_string(-1).unwrap_or_else(|| String::from("nil"));
    state.pop(1);
    value
}

/// Asserts that the error `message` names the rejected construct.
///
/// Matching a stable fragment rather than the whole text keeps the suite from
/// breaking on wording, while still proving the failure is the one under test
/// and not an unrelated error that happened to occur first.
fn assert_mentions(message: &str, fragment: &str, case: &str) {
    assert!(
        message.contains(fragment),
        "{case}: expected an error mentioning {fragment:?}, got {message:?}"
    );
}

#[test]
fn malformed_input_is_rejected_on_every_compiled_in_abi() {
    let available = Runtime::available();
    assert!(
        !available.is_empty(),
        "no Lua ABI is compiled into the test binary"
    );
    for version in available {
        let Some(state) = state_for(*version) else {
            continue;
        };
        run_case(&state, *version);
        // The per-state `ffi` bookkeeping is keyed by the raw `lua_State*`, and
        // this test deliberately mutates the caps.  `luaL_newstate` may hand the
        // next version the same allocator address, so the entry has to be dropped
        // exactly as the host drops it on shutdown — otherwise the next ABI would
        // silently inherit this one's `"unlimited"` allocation cap.
        kwx_ffi::forget_state(state.raw_state());
    }
}

fn run_case(state: &LuaState, version: Version) {
    unparseable_ctype(state, version);
    read_past_a_cdatas_size(state, version);
    string_on_a_non_pointer(state, version);
    callback_after_release(state, version);
    limits_opt_in_is_explicit(state, version);
}

/// (a) A ctype string the parser cannot resolve is an error, not a panic.
fn unparseable_ctype(state: &LuaState, version: Version) {
    let message = eval_error(state, "ffi.new('not_a_real_c_type_t')");
    assert_mentions(
        &message,
        "expected a C type name",
        &format!("{version}: unknown type"),
    );

    // A type string with a stray token must be rejected rather than silently
    // truncated to a prefix.
    let message = eval_error(state, "ffi.new('int[1] trailing')");
    assert_mentions(
        &message,
        "trailing tokens",
        &format!("{version}: trailing type tokens"),
    );

    // An unbound array without the length initializer cannot be sized.
    let message = eval_error(state, "ffi.new('char[?]')");
    assert_mentions(
        &message,
        "unbound array type needs a length initializer",
        &format!("{version}: unbound array without a count"),
    );

    // A ctype/-value argument of the wrong kind.
    let message = eval_error(state, "ffi.new(42)");
    assert_mentions(
        &message,
        "expected a ctype or a C type string",
        &format!("{version}: numeric ctype"),
    );
}

/// (b) A read past the bytes a cdata declares is rejected.
fn read_past_a_cdatas_size(state: &LuaState, version: Version) {
    // Explicit over-read.
    let message = eval_error(
        state,
        "local b = ffi.new('char[4]'); return ffi.string(b, 5)",
    );
    assert_mentions(
        &message,
        "exceeds the 4 bytes",
        &format!("{version}: ffi.string bound past the array"),
    );

    // An unbounded read stops at the array's end instead of walking into the
    // bytes that follow it. Fill all four slots so no NUL terminates early.
    let length = eval_ok(
        state,
        "local b = ffi.new('char[4]'); ffi.fill(b, 4, 0x41); return tostring(#ffi.string(b))",
    );
    assert_eq!(
        length, "4",
        "{version}: an unbounded ffi.string must not read past the array"
    );

    // A fill past the declared size is rejected for the same reason.
    let message = eval_error(state, "local b = ffi.new('char[4]'); ffi.fill(b, 8, 0)");
    assert_mentions(
        &message,
        "exceeds the 4 bytes",
        &format!("{version}: ffi.fill past the array"),
    );
}

/// (c) `ffi.string` on something that is not a pointer, array or struct.
fn string_on_a_non_pointer(state: &LuaState, version: Version) {
    // A plain Lua number is not a cdata at all.
    let message = eval_error(state, "return ffi.string(42)");
    assert_mentions(
        &message,
        "expected a cdata",
        &format!("{version}: ffi.string on a number"),
    );

    // A NULL pointer is `nil` under the D3.3 representation, so this is the same
    // rejection as a non-cdata: an error, never a dereference of 0.
    let message = eval_error(state, "return ffi.string(ffi.cast('void*', 0))");
    assert_mentions(
        &message,
        "expected a cdata",
        &format!("{version}: ffi.string on a NULL pointer"),
    );

    // A record *is* a buffer in LuaJIT: `ffi.string` reads its declared size.  Only
    // a value with no buffer at all is rejected, and under the D3.3
    // representation every scalar cdata is a Lua number, so a number is the case
    // a program can actually reach.
    let struct_text = eval_ok(
        state,
        "local s = ffi.new('struct { char a; char b; }'); s.a = 65; s.b = 66; \
         return ffi.string(s, 2)",
    );
    assert_eq!(
        struct_text, "AB",
        "{version}: ffi.string on a struct must read its declared bytes"
    );
}

/// (d) A trampoline invoked after `release` raises, from inside the `pcall` the
/// stale pointer is used in.
///
/// The stale address has to be invoked by C, so `qsort` is the smallest real
/// entry point that calls back synchronously — the same vehicle `compat.rs`
/// uses.  When the C runtime does not expose it, the case is skipped with a
/// message rather than failed: that is an environment fact, not an `ffi` defect.
fn callback_after_release(state: &LuaState, version: Version) {
    let prepared = eval_ok(
        state,
        "\
ffi.cdef[[ void qsort(void* base, size_t n, size_t sz, \
          int(*cmp)(const void*, const void*)); ]]
local ok, lib = pcall(ffi.load, 'ucrtbase')
if not ok then return 'skip' end
local ok2 = pcall(function() return lib.qsort end)
if not ok2 then return 'skip' end
_G.qsort_lib = lib
local cmp = ffi.cast('int(*)(const void*, const void*)', function() return 0 end)
_G.released_cmp = cmp
ffi.release(cmp)
return 'ready'",
    );
    if prepared != "ready" {
        eprintln!("{version}: callback-after-release case skipped (no usable qsort)");
        return;
    }

    // `_G.released_cmp` still holds the trampoline address; qsort calls it, the
    // router finds the slot released, and the raise must surface here.
    let message = eval_error(
        state,
        "\
local buf = ffi.new('int[2]')
_G.qsort_lib.qsort(buf, 2, 4, _G.released_cmp)
return 'returned'",
    );
    assert_mentions(
        &message,
        "after release",
        &format!("{version}: a released trampoline must raise"),
    );

    // The module must remain usable afterwards: the raise crossed a C frame, and
    // a stranded guard would surface as every later call failing.
    let probe = eval_ok(
        state,
        "local p = ffi.new('int[1]'); p[0] = 41; return tostring(p[0] + 1)",
    );
    assert_eq!(
        probe, "42",
        "{version}: the module must survive a stale-callback raise"
    );
}

/// The caps default to the capped configuration and are raised only by naming
/// the field, so a program cannot opt out by accident.
fn limits_opt_in_is_explicit(state: &LuaState, version: Version) {
    // Reporting without an argument leaves the default: the cap is the 64 MiB
    // constant, never `"unlimited"`.
    let reported = eval_ok(
        state,
        "local l = ffi.limits(); return tostring(l.max_allocation) .. ',' .. tostring(l.max_callbacks) .. ',' .. tostring(l.max_libraries)",
    );
    assert_eq!(
        reported, "67108864,512,64",
        "{version}: a state that never opted out must report the capped defaults"
    );

    // Lower the allocation cap, and show it is enforced immediately.
    let enforced = eval_ok(
        state,
        "\
ffi.limits{ max_allocation = 4 }
local ok = pcall(ffi.new, 'char[8]')
return ok and 'allowed' or 'rejected'",
    );
    assert_eq!(
        enforced, "rejected",
        "{version}: a lowered cap must be enforced on the next allocation"
    );

    // A non-positive value cannot mean \"uncapped\".
    let message = eval_error(state, "ffi.limits{ max_allocation = 0 }");
    assert_mentions(
        &message,
        "not positive",
        &format!("{version}: zero must not disable a cap"),
    );

    // A misspelt field is rejected rather than ignored, so a program cannot
    // believe it raised a cap it did not.
    let message = eval_error(state, "ffi.limits{ max_alloc = 1024 }");
    assert_mentions(
        &message,
        "unknown limit",
        &format!("{version}: a misspelt field must be rejected"),
    );

    // A rejected table must not apply any of its entries: a typo alongside a
    // valid field leaves the caps exactly as they were.
    let unchanged = eval_ok(
        state,
        "\
local before = ffi.limits().max_callbacks
local ok = pcall(ffi.limits, { max_callbacks = 8, max_alloc = 1024 })
local after = ffi.limits().max_callbacks
return tostring(ok) .. ',' .. tostring(before == after)",
    );
    assert_eq!(
        unchanged, "false,true",
        "{version}: a rejected limit table must not be half-applied"
    );

    // The deliberate opt-out works, and only for the field named.
    let opted_out = eval_ok(
        state,
        "\
ffi.limits{ max_allocation = 'unlimited' }
local big = ffi.new('char[?]', 1048576)
local l = ffi.limits()
return tostring(big ~= nil) .. ',' .. tostring(l.max_allocation) .. ',' .. tostring(l.max_callbacks)",
    );
    assert_eq!(
        opted_out, "true,unlimited,512",
        "{version}: opting out must raise exactly the named cap"
    );
}
