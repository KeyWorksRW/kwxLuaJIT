//! The embedded Lua module table, for the non-LuaJIT path.
//!
//! The generated `wx/` tree and the hand-written `lua/wx/` modules ship inside
//! this binary: `build.rs` walks those directories and emits `MODULES` as
//! `(name, source-bytes)` pairs. Registering them in `package.preload` is enough
//! for `require("wx")` to resolve with no `.lua` file on disk.
//!
//! A preload entry is a compiled chunk, not a C function: `luaL_loadbuffer`
//! leaves the chunk function on the stack and `lua_setfield(-2, name)` pops it
//! into the table. The module body does not run until the first `require`, so
//! startup only compiles each module to a closure and never executes it.

use lua_host::LuaState;

include!(concat!(env!("OUT_DIR"), "/embedded_modules.rs"));

/// Registers every embedded module in `package.preload`.
///
/// Call once per state, after `open_libs` and after `kwx_ffi::install`, and
/// before any user chunk runs. Leaves the stack empty (`set_top(0)`), which at
/// the startup call site is the height it was called at.
///
/// A module that fails to compile is skipped with a warning rather than
/// aborting the install, so one malformed generated file cannot cost the host
/// every other module.
pub fn install(state: &LuaState) {
    state.get_global("package");
    if !state.is_table(-1) {
        state.set_top(0);
        return;
    }
    state.get_field(-1, "preload");
    if !state.is_table(-1) {
        state.set_top(0);
        return;
    }

    for (name, source) in MODULES {
        // The `@` prefix makes a runtime error report a name instead of a raw
        // source line.
        let chunk_name = format!("@{name}");
        if state.load_buffer(source, &chunk_name).is_ok() {
            // Pops the chunk function into `package.preload[name]`.
            state.set_field(-2, name);
        } else {
            let message = state
                .to_string(-1)
                .unwrap_or_else(|| String::from("(unknown error)"));
            eprintln!("Warning: embedded module {name} did not compile: {message}");
            state.pop(1);
        }
    }

    state.set_top(0);
}
