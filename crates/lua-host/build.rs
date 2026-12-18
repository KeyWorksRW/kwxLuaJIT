//! Links `libkwxlua_rt_static.a`, which CMake built from the vendored Lua
//! releases and their per-version compilation of `src/rt_shim.c`.
//!
//! Two rules for this script:
//!
//! 1. Never invoke a C compiler. CMake owns every C translation unit in this
//!    repository; compiling `rt_shim.c` a second time from Cargo would diverge
//!    from the flags (and the generated rename header) the archive was built
//!    with.
//! 2. Fail the build when `src/rt_shim.h`'s `KWXLUA_RT_ABI_VERSION` disagrees
//!    with `raw::ABI_VERSION`. The struct layout is shared by name and position;
//!    a silent mismatch would be an out-of-bounds function-pointer call.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Mirrors `raw::ABI_VERSION` and is checked against `src/rt_shim.h`.
const EXPECTED_ABI_VERSION: i32 = 2;

/// Locates the repository root (the folder holding `kwxgen.config.json`).
fn repo_root(start: &Path) -> Option<PathBuf> {
    let mut dir = Some(start);
    while let Some(current) = dir {
        if current.join("kwxgen.config.json").is_file() {
            return Some(current.to_path_buf());
        }
        dir = current.parent();
    }
    None
}

/// Reads a plain `#define <name> <integer>` from a header.
fn read_define(header: &str, name: &str) -> Option<i32> {
    for line in header.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("#define") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        if parts.next() != Some(name) {
            continue;
        }
        return parts.next().and_then(|value| value.parse().ok());
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let Some(repo) = repo_root(&manifest_dir) else {
        panic!("lua-host: kwxgen.config.json not found above the crate; cannot locate the repository root");
    };

    // ---- ABI handshake -----------------------------------------------------
    let header_path = repo.join("src").join("rt_shim.h");
    println!("cargo:rerun-if-changed={}", header_path.display());
    let header = fs::read_to_string(&header_path)
        .unwrap_or_else(|error| panic!("lua-host: cannot read {}: {error}", header_path.display()));
    let Some(header_version) = read_define(&header, "KWXLUA_RT_ABI_VERSION") else {
        panic!(
            "lua-host: {} does not define KWXLUA_RT_ABI_VERSION",
            header_path.display()
        );
    };
    if header_version != EXPECTED_ABI_VERSION {
        panic!(
            "lua-host: src/rt_shim.h declares KWXLUA_RT_ABI_VERSION {header_version}, \
             but crates/lua-host expects {EXPECTED_ABI_VERSION}; update both together"
        );
    }

    // ---- native library ----------------------------------------------------
    // Cargo's profile names Debug/Release exactly like CMake's configurations.
    let config = if env::var("PROFILE").as_deref() == Ok("release") {
        "Release"
    } else {
        "Debug"
    };
    let lib_dir = repo.join("build").join("lib").join(config);
    let archive = lib_dir.join("libkwxlua_rt_static.a");

    if !archive.is_file() {
        panic!(
            "lua-host: {} is missing; build it first with \
             `cmake --build build --config {config} --target kwxlua_rt_static`",
            archive.display()
        );
    }

    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    println!("cargo:rustc-link-lib=static=kwxlua_rt_static");
}
