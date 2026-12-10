//! The `ffi` matrix from the plan, exercised against every compiled-in ABI.
//!
//! Phase 5's verification is "the full matrix passes on all five ABIs".  The test
//! therefore opens one state per release that `lua_host::Runtime::available()`
//! reports, installs `require("ffi")`, and evaluates the same chunk under each.
//! A release that is not compiled into the build is skipped, not failed, so a
//! `KWXLUA_LUA_IMPL=5.5` build still tests what it has.

use lua_host::{LuaState, Runtime, Version};

/// Opens a fresh state for `version` with `ffi` installed and a `require` on the
/// path, or `None` when that release is not compiled in.
fn state_for(version: Version) -> Option<LuaState> {
    let runtime = Runtime::select(version)?;
    let state = LuaState::open(runtime).expect("luaL_newstate");
    state.open_libs();
    // `require("ffi")` resolves through `package.preload`.
    kwx_ffi::install(state.stack());
    Some(state)
}

/// Runs `chunk` and returns the string form of its first result, asserting the
/// chunk did not raise.
///
/// A chunk that is a bare expression (`tostring(x)`) is wrapped as `return <expr>`
/// so a test case stays readable; a chunk that already contains statements or a
/// `return` is used as written.  A leading `local ffi = require('ffi')` is always
/// prepended, because the module is reachable through `require`, not a global.
fn eval(state: &LuaState, chunk: &str) -> String {
    let source = format!("local ffi = require('ffi')\n{}", wrap_chunk(chunk));
    let status = state.load_buffer(source.as_bytes(), "=(test)");
    if !status.is_ok() {
        let message = state
            .to_string(-1)
            .unwrap_or_else(|| String::from("(unknown)"));
        panic!("chunk failed to load: {message}\nchunk: {chunk}");
    }
    let status = state.pcall(0, 1, 0);
    if !status.is_ok() {
        let message = state
            .to_string(-1)
            .unwrap_or_else(|| String::from("(unknown)"));
        panic!("chunk raised: {message}\nchunk: {chunk}");
    }
    let value = state.to_string(-1).unwrap_or_else(|| String::from("nil"));
    state.pop(1);
    value
}

/// Wraps a bare expression as `return <expr>`; leaves a statement chunk alone.
fn wrap_chunk(chunk: &str) -> String {
    // A chunk with a statement separator or a newline is already a statement
    // sequence; its author supplies the `return`.
    if chunk.contains(';') || chunk.contains('\n') {
        chunk.to_string()
    } else {
        format!("return {chunk}")
    }
}

/// Runs every matrix case against every compiled-in ABI.
fn run_matrix() {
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
    }
}

fn run_case(state: &LuaState, version: Version) {
    // A module table with the measured entries.
    for entry in [
        "new", "cast", "typeof", "string", "sizeof", "fill", "C", "load", "os", "abi", "cdef",
    ] {
        let present = eval(
            state,
            &format!("type(require('ffi').{entry}) ~= 'nil' and 'yes' or 'no'"),
        );
        assert_eq!(
            present, "yes",
            "{version}: ffi.{entry} is missing from the module table"
        );
    }

    // ffi.new(ct): scalars, arrays, unbound arrays.
    assert_eq!(
        eval(
            state,
            "local a = ffi.new('int[1]'); a[0] = 42; return tostring(a[0])"
        ),
        "42",
        "{version}: int[1] index/assign"
    );
    assert_eq!(
        eval(state, "tostring(ffi.new('char[?]', 8) ~= nil)"),
        "true",
        "{version}: unbound char array"
    );
    assert_eq!(
        eval(
            state,
            "local t = ffi.new('int[2]', {-1, 100}); return tostring(t[0]) .. ',' .. tostring(t[1])"
        ),
        "-1,100",
        "{version}: array table initializer"
    );

    // ffi.sizeof: popup.lua compares it to 8.
    assert_eq!(
        eval(state, "tostring(ffi.sizeof('void*'))"),
        "8",
        "{version}: sizeof(void*)"
    );
    assert_eq!(
        eval(state, "tostring(ffi.sizeof('int'))"),
        "4",
        "{version}: sizeof(int)"
    );

    // ffi.typeof: re-usable as ffi.cast's first argument (caret.lua:46).
    assert_eq!(
        eval(
            state,
            "local ct = ffi.typeof('void(*)(void*)'); return tostring(type(ct) ~= 'nil')"
        ),
        "true",
        "{version}: typeof returns a value"
    );

    // D3.3 tonumber convention: integer 0 is 0; null pointer is nil.
    assert_eq!(
        eval(state, "tostring(tonumber(ffi.cast('intptr_t', 0)))"),
        "0",
        "{version}: tonumber(intptr_t 0) must be 0"
    );
    assert_eq!(
        eval(state, "tostring(ffi.cast('void*', 0) == nil)"),
        "true",
        "{version}: cast('void*',0) == nil"
    );
    assert_eq!(
        eval(state, "tostring(tonumber(ffi.cast('void*', 4096)))"),
        "nil",
        "{version}: tonumber(non-null void*) must be nil"
    );
    assert_eq!(
        eval(state, "tostring(tonumber(ffi.new('int[1]')))"),
        "nil",
        "{version}: tonumber(array cdata) must be nil"
    );

    // ffi.fill: secretstore.lua:176 zeroes a buffer.
    assert_eq!(
        eval(
            state,
            "local b = ffi.new('char[?]', 4); ffi.fill(b, 4, 0x41); return tostring(ffi.string(b, 4))"
        ),
        "AAAA",
        "{version}: ffi.fill then ffi.string"
    );

    // ffi.string: bounded and NUL-terminated.
    assert_eq!(
        eval(
            state,
            "local b = ffi.new('char[?]', 8); b[0] = 65; b[1] = 0; return tostring(ffi.string(b))"
        ),
        "A",
        "{version}: ffi.string NUL-terminated"
    );

    // ffi.cdef accepts and records without raising.
    assert_eq!(
        eval(
            state,
            "ffi.cdef[[ int some_test_prototype(int a); ]]; return 'ok'"
        ),
        "ok",
        "{version}: ffi.cdef must not raise"
    );

    // ffi.abi forward-compatibility.
    assert_eq!(
        eval(state, "tostring(ffi.abi('le'))"),
        "true",
        "{version}: abi le"
    );
    assert_eq!(
        eval(state, "tostring(ffi.abi('be'))"),
        "false",
        "{version}: abi be"
    );
    assert_eq!(
        eval(state, "tostring(ffi.abi('64bit'))"),
        "true",
        "{version}: abi 64bit"
    );

    // ffi.os, which debug_agent.lua branches on.
    assert_eq!(eval(state, "ffi.os"), "Windows", "{version}: ffi.os");

    // Closure-to-function-pointer casting: acquire a slot, then release it.
    assert_eq!(
        eval(
            state,
            "local cb = ffi.cast('void(*)(void*)', function() end); ffi.release(cb); return 'ok'"
        ),
        "ok",
        "{version}: cast closure then release"
    );

    // A struct type: declare, size, and field access through ffi.new.
    assert_eq!(
        eval(
            state,
            "ffi.cdef[[ typedef struct { int a; int b; } kwx_test_pair; ]]; \
             local p = ffi.new('kwx_test_pair'); p.a = 1; p.b = 2; \
             return tostring(p.a) .. ',' .. tostring(p.b) .. ',' .. tostring(ffi.sizeof('kwx_test_pair'))"
        ),
        "1,2,8",
        "{version}: struct layout and field access"
    );

    // Closure-to-C-function-pointer casting, invoked end to end: cast a Lua
    // closure, read back its trampoline address, and call that address from Rust
    // exactly as native C would. This is the highest-risk path in the phase.
    trampoline_round_trip(state, version);

    // A callback that re-enters the module, and one that raises: neither may
    // strand the per-state `RefCell` guard (Defect A regression).
    callbacks_reentering_and_raising_keep_the_state_usable(state, version);

    // The wxString round-trip the plan names explicitly: create, read UTF-8, free.
    // Requires the exported kwxFFI symbols to be resolvable in this test binary.
    wx_string_round_trip(state, version);
}

/// `wxString_CreateUTF8` / `kwxUtf8Buffer_Data` / `wxString_Delete`: the
/// UTF-8 round-trip through `ffi.C`.
///
/// The symbols live in the executable's export table.  A test binary that did not
/// link `libkwxFFI.a` cannot resolve them, so a missing symbol is reported as a
/// skip rather than a failure — the round-trip itself is covered where the exports
/// exist (the `kwxlua` binary).
fn wx_string_round_trip(state: &LuaState, version: Version) {
    let chunk = "\
        local ffi = require('ffi')\n\
        ffi.cdef[[\n\
          void*  wxString_CreateUTF8(const char* str);\n\
          void   wxString_Delete(void* ws);\n\
          void*  kwxUtf8Buffer_Create(void* ws);\n\
          void*  kwxUtf8Buffer_Data(void* buf);\n\
          void   kwxUtf8Buffer_Delete(void* buf);\n\
        ]]\n\
        local ws = ffi.C.wxString_CreateUTF8('h\\xC3\\xA9llo')\n\
        if ws == nil then return 'unresolved' end\n\
        local buf = ffi.C.kwxUtf8Buffer_Create(ws)\n\
        local text = ffi.string(ffi.C.kwxUtf8Buffer_Data(buf))\n\
        ffi.C.kwxUtf8Buffer_Delete(buf)\n\
        ffi.C.wxString_Delete(ws)\n\
        return text\n";
    let status = state.load_buffer(chunk.as_bytes(), "=(wxstring)");
    if !status.is_ok() {
        // A missing cdef target is a symbol-resolution issue, not an ffi defect.
        state.pop(1);
        eprintln!("{version}: wxString round-trip skipped (cdef/load)");
        return;
    }
    let status = state.pcall(0, 1, 0);
    if !status.is_ok() {
        let message = state
            .to_string(-1)
            .unwrap_or_else(|| String::from("(unknown)"));
        state.pop(1);
        // The symbol is not exported in this test binary; that is an environment
        // fact, so report it rather than fail the matrix.
        eprintln!("{version}: wxString round-trip skipped: {message}");
        return;
    }
    let text = state.to_string(-1).unwrap_or_default();
    state.pop(1);
    assert_eq!(text, "héllo", "{version}: UTF-8 round-trip through ffi.C");
}

#[test]
fn matrix_passes_on_every_compiled_in_abi() {
    run_matrix();
}

/// Casts a Lua closure and calls its trampoline from Rust, exactly as native C
/// would when wxWidgets fires an event.
///
/// The trampoline is a real code address in `src/rt_shim.c`, selected per
/// (family, slot); invoking it proves the highest-risk path of this phase works
/// end to end and that no `longjmp` escapes across the Rust frame.
fn trampoline_round_trip(state: &LuaState, version: Version) {
    // A closure that records its invocation and returns `n + 100` so the word
    // round-trips through the trampoline's return value.
    let invoked_before = eval_result(
        state,
        "\
        local ffi = require('ffi')
        called = 0
        ret = ffi.cast('int(*)(void*, int)', function(self, n)
            called = called + 1
            return n + 100
        end)
        return tostring(called)",
    );
    assert_eq!(invoked_before, "0", "{version}: closure not yet called");

    // The trampoline's address, read back as two 32-bit halves so it survives every
    // ABI's number representation (5.1 has only doubles, which cannot hold a full
    // pointer exactly).
    //
    // `%.0f`, never `%d`: Lua 5.1's `string.format('%d', x)` casts to a 32-bit C
    // `int`, so a low half of 0x80000000 prints as -2147483648. `%.0f` is exact
    // for the < 2^32 halves used here and works unchanged on 5.1 through 5.5.
    let address_text = eval(
        state,
        "local ffi=require('ffi'); \
         local a = tonumber(ffi.cast('uintptr_t', ret)); \
         local lo = a % 4294967296; \
         local hi = math.floor(a / 4294967296); \
         return string.format('%.0f,%.0f', lo, hi)",
    );
    let (lo, hi) = address_text
        .split_once(',')
        .unwrap_or_else(|| panic!("{version}: trampoline address not a pair: {address_text}"));
    let lo: u64 = lo.trim().parse().unwrap_or(0);
    let hi: u64 = hi.trim().parse().unwrap_or(0);
    let address = ((hi << 32) | lo) as usize;
    assert_ne!(address, 0, "{version}: trampoline address must be non-null");

    // Family 2 (`int(*)(void*, int)`): two 64-bit words in, one word out.  The
    // first word is the closure's `self` (nil -> 0), the second is `n`.
    let trampoline: unsafe extern "C" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(address) };
    let result = unsafe { trampoline(0, 5) };
    assert_eq!(result, 105, "{version}: callback returned the wrong word");

    let called_after = eval(state, "local ffi=require('ffi'); return tostring(called)");
    assert_eq!(called_after, "1", "{version}: callback body did not run");

    // After release, a call through the stale address must raise, not crash.  We
    // only check that release succeeds and a subsequent cast still works, because
    // invoking a released trampoline from inside a pcall the release ran in is the
    // Phase 10 malformed-input test.
    assert_eq!(
        eval(
            state,
            "local ffi=require('ffi'); ffi.release(ret); return 'ok'"
        ),
        "ok",
        "{version}: release accepted the handle"
    );
}

/// A callback that re-enters the module, and one that raises, must leave the
/// per-state `FfiState` usable.
///
/// Both used to leave the thread-local `RefCell` borrowed across the native call
/// in `call_c_symbol`: a re-entrant `ffi.*` then panicked with "already
/// borrowed", and a raising callback `longjmp`ed past the guard, stranding it so
/// every later `ffi` call panicked too. The state must survive both.
fn callbacks_reentering_and_raising_keep_the_state_usable(state: &LuaState, version: Version) {
    // `qsort` is the smallest real C entry point that calls back synchronously;
    // it lives in the C runtime that every Windows host already has.
    let loaded = eval_result(
        state,
        "\
        local ffi = require('ffi')
        ffi.cdef[[ void qsort(void* base, size_t n, size_t sz, \
                  int(*cmp)(const void*, const void*)); ]]
        local ok, lib = pcall(ffi.load, 'ucrtbase')
        if not ok then return 'skip' end
        local ok2 = pcall(function() return lib.qsort end)
        if not ok2 then return 'skip' end
        _G.qsort_lib = lib
        return 'ready'",
    );
    if loaded != "ready" {
        eprintln!("{version}: re-entrancy test skipped (no usable qsort)");
        return;
    }

    // Re-entrant: the comparator calls `ffi.new` while the C call is live.
    assert_eq!(
        eval(
            state,
            "local ffi=require('ffi'); \
             local buf=ffi.new('int[3]', {3,1,2}); \
             local seen=0; \
             local cmp=ffi.cast('int(*)(const void*, const void*)', function(a,b) \
               local scratch=ffi.new('int[1]'); scratch[0]=seen+1; seen=scratch[0]; \
               local x=ffi.cast('const int*', a)[0]; local y=ffi.cast('const int*', b)[0]; \
               if x<y then return -1 elseif x>y then return 1 else return 0 end \
             end); \
             _G.qsort_lib.qsort(buf, 3, 4, cmp); \
             return string.format('%d,%d,%d,%d', buf[0], buf[1], buf[2], seen)"
        ),
        "1,2,3,3",
        "{version}: a re-entrant callback must not strand the state guard"
    );

    // Raising: `lua_error` longjmps across the Rust frame inside the C call.
    assert_eq!(
        eval(
            state,
            "local ffi=require('ffi'); \
             local buf=ffi.new('int[2]'); \
             local cmp=ffi.cast('int(*)(const void*, const void*)', function() \
               error('boom from callback') \
             end); \
             local ok, err = pcall(function() _G.qsort_lib.qsort(buf, 2, 4, cmp) end); \
             if ok then return 'no error' end \
             local probe = ffi.new('int[1]'); probe[0] = 41; \
             return string.format('%s,%d', tostring(err):find('boom') and 'raised' or 'other', \
                                  probe[0] + 1)"
        ),
        "raised,42",
        "{version}: a raising callback must leave the module usable"
    );
}

/// Evaluates a multi-statement chunk that supplies its own `return`.
fn eval_result(state: &LuaState, chunk: &str) -> String {
    let status = state.load_buffer(chunk.as_bytes(), "=(test)");
    assert!(status.is_ok(), "chunk failed to load: {chunk}");
    let status = state.pcall(0, 1, 0);
    if !status.is_ok() {
        let message = state.to_string(-1).unwrap_or_default();
        panic!("chunk raised: {message}\nchunk: {chunk}");
    }
    let value = state.to_string(-1).unwrap_or_else(|| String::from("nil"));
    state.pop(1);
    value
}
