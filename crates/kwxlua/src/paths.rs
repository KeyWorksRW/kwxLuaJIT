//! The `package.path` construction from `src/main.cpp:99-151`.
//!
//! Scripts depend on this list, including its order and its unresolved `..`
//! segments: the entries are concatenated, never canonicalised, so a build tree
//! and an installed tree both resolve. Reproduce it exactly.

use lua_host::LuaState;

/// Prepends the search path to `package.path`.
pub fn setup_lua_paths(state: &LuaState) {
    let exe_dir = executable_directory();

    let mut lua_path = String::new();

    // 1. Paths relative to the executable, three levels up.
    for suffix in ["/lua/?.lua;", "/lua/?/init.lua;"] {
        lua_path.push_str(&exe_dir);
        lua_path.push_str(suffix);
    }
    for prefix in ["/../", "/../../"] {
        for suffix in ["lua/?.lua;", "lua/?/init.lua;"] {
            lua_path.push_str(&exe_dir);
            lua_path.push_str(prefix);
            lua_path.push_str(suffix);
        }
    }

    // Generated wx modules (kwxgen output lives in wx/), same three levels.
    for prefix in ["/wx/?.lua;", "/../wx/?.lua;", "/../../wx/?.lua;"] {
        lua_path.push_str(&exe_dir);
        lua_path.push_str(prefix);
    }

    // 2. Current working directory.
    for entry in [
        "./lua/?.lua;",
        "./lua/?/init.lua;",
        "./?.lua;",
        "./?/init.lua;",
        "./wx/?.lua;",
    ] {
        lua_path.push_str(entry);
    }

    // Append the existing package.path, then replace it.
    state.get_global("package");
    state.get_field(-1, "path");
    let old_path = state.to_string(-1).unwrap_or_default();
    state.pop(1);

    lua_path.push_str(&old_path);
    state.push_string(&lua_path);
    state.set_field(-2, "path");
    state.pop(1);
}

/// The executable's directory, rendered the way `std::filesystem::path::string()`
/// did in `src/main.cpp:121` — native separators, unresolved `..` segments and
/// all. The entries, their order and the relative tails matter; the separator
/// itself does not, because the loader opens every candidate through `fopen`.
/// Falls back to `.` when the OS cannot report the path, which keeps the
/// relative entries usable.
fn executable_directory() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|parent| parent.to_path_buf()))
        .map(|parent| parent.to_string_lossy().into_owned())
        .unwrap_or_else(|| String::from("."))
}
