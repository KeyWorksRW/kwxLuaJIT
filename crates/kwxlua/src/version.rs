//! `-v`: what this binary is and which Lua ABIs it carries.
//!
//! `src/main.cpp` printed the LuaJIT version and copyright. The replacement has
//! five ABIs to describe instead, so it reports the selected one in full and
//! lists every release the archive contains.

use lua_host::Runtime;

/// Writes the version report to stdout.
pub fn print_version(runtime: &Runtime) {
    let (major, minor, patch) = runtime.patch_level();
    println!("kwxlua - Lua runtime host for wxWidgets scripting");
    println!("selected ABI: {} ({major}.{minor}.{patch})", runtime.tag());
    println!("Lua release:  {}", runtime.abi_tag());
    println!("compiled-in:  {}", crate::versions::compiled_in());
}
