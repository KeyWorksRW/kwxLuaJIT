//! The four-step teardown, in the order `src/main.cpp:352-401` established.
//!
//! The order is load-bearing:
//!
//! 1. Stop the debug agent — closes its TCP socket and removes its hooks.
//! 2. Disconnect the Lua event handlers while the Lua state and its FFI
//!    callbacks are still alive. `wxClosure::~wxClosure()` calls `m_fun(nullptr)`,
//!    so the callback the closure holds must still exist.
//! 3. `kwxApp_Shutdown()` — destroys windows and the remaining event data.
//! 4. `lua_close` — **not performed here**. [`LuaState`] owns the pointer and
//!    closes it on `Drop`, which runs after this function returns. Reordering 3
//!    and 4 calls a freed FFI callback.
//!
//! So the caller must let the state outlive the call to [`run`] and drop it
//! afterwards.

use lua_host::LuaState;

use crate::app;

/// Steps 1–3. The caller closes the Lua state by dropping it afterwards.
///
/// `stop_debug_agent` is true when `--debug` enabled the agent; the C host only
/// stops it in that case, because `require` is never asked for the module
/// otherwise.
pub fn run(state: &LuaState, stop_debug_agent: bool) {
    // Step 1: stop the debug agent if it was started.
    if stop_debug_agent {
        call_module_function(state, "wx.debug_agent", "stop");
        state.set_top(0);
    }

    // Step 2: disconnect all Lua event handlers.
    call_module_function(state, "wx.events", "shutdown");
    state.set_top(0);

    // Step 3: destroy wxWidgets state. Every stack value was cleared above, so the
    // state is quiescent when the windows are torn down.
    app::shutdown();
}

/// `require(name)[function]()` when that module resolves to a table carrying a
/// function of that name; a no-op otherwise, matching the C host's guarded call.
///
/// A failure anywhere in the chain is silent on purpose: by this point the script
/// has finished, and a module that was never loaded must not turn shutdown into
/// an error path.
fn call_module_function(state: &LuaState, module: &str, function: &str) {
    state.get_global("require");
    state.push_string(module);

    let status = state.pcall(1, 1, 0);
    if status.is_ok() && state.is_table(-1) {
        state.get_field(-1, function);
        if state.is_function(-1) {
            state.pcall(0, 0, 0);
        } else {
            state.pop(1);
        }
    }
}
