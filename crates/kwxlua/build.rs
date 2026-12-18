//! Native link line and embedded Lua modules for the `kwxlua` binary.
//!
//! The `MODULES` table generated below is what makes `require("wx")` work with
//! no `.lua` file on disk on the non-LuaJIT path; the rest of this script passes
//! link arguments.
//!
//! `kwxApp_*` lives in `libkwxFFI.a`, which in turn needs the wxWidgets static
//! modules. The archive list, its order, the C++ runtime arguments and the
//! Windows system libraries are transcribed from
//! `kwxRust/samples/minimal/build.rs`, the working reference for this toolchain.
//!
//! The Lua ABIs are NOT linked here: `lua-host/build.rs` emits
//! `-l static=kwxlua_rt_static`, and Cargo passes that to this final link. CMake
//! owns all C compilation in this repository, so this script only passes link
//! arguments and never invokes a compiler.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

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

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let Some(repo) = repo_root(&manifest_dir) else {
        panic!("kwxlua: kwxgen.config.json not found above the crate; cannot locate the repository root");
    };

    embed_lua_modules(&repo);

    let debug = env::var("PROFILE").as_deref() != Ok("release");
    let kwx_config = if debug { "Debug" } else { "Release" };

    let kwx_lib_dir = repo.join("lib").join(kwx_config);
    let kwx_ffi_archive = kwx_lib_dir.join("libkwxFFI.a");
    let wx_lib_dir = repo
        .join("build")
        .join("_deps")
        .join("wxwidgets-build")
        .join("lib")
        .join("clang_x64_lib");

    if !kwx_ffi_archive.is_file() {
        panic!(
            "kwxlua: {} is missing; build the C side first with \
             `cmake --build build --config {kwx_config}`",
            kwx_ffi_archive.display()
        );
    }

    println!("cargo:rerun-if-changed={}", kwx_ffi_archive.display());
    println!("cargo:rustc-link-search=native={}", kwx_lib_dir.display());
    println!("cargo:rustc-link-search=native={}", wx_lib_dir.display());

    // Archives are passed by path, as link arguments, so they are scanned after
    // the Rust rlibs that reference them. The search path also holds stale
    // `lib`-prefixed copies that a `-l` lookup could otherwise prefer.
    println!("cargo:rustc-link-arg={}", kwx_ffi_archive.display());

    // Export the kwxFFI symbols from the executable's dynamic export table, so
    // `ffi.C.wxButton_Create` (and every other `wx*`/`kwxApp_*` entry) resolves
    // through `GetProcAddress(GetModuleHandleW(NULL), name)`. This is the same
    // `.def` the CMake target applies (CMakeLists.txt:156-170); without it only
    // the statically referenced symbols exist and `ffi.C` cannot see them.
    let export_def = repo.join("wx").join("kwxffi_exports.def");
    if export_def.is_file() {
        println!("cargo:rerun-if-changed={}", export_def.display());
        // MinGW lld recognises a `.def` path as a direct linker input.
        println!("cargo:rustc-link-arg={}", export_def.display());
    } else {
        println!(
            "cargo:warning=kwxlua: {} is missing; ffi.C will not see kwxFFI symbols",
            export_def.display()
        );
    }

    // wxWidgets modules the generated bindings reference, in dependency order:
    // the GUI libraries build on `core`, which builds on `base`; the bundled
    // image/codec libraries satisfy `core`. CMake inserts a `d` before the module
    // name in the debug archives. `wxqa` supplies `wxDebugReport`, which
    // wxWidgets 3.3 compiles into the QA module and `libkwxFFI.a` references.
    let wx_libs = [
        ("wxmsw33ud_qa", "wxmsw33u_qa"),
        ("wxmsw33ud_adv", "wxmsw33u_adv"),
        ("wxmsw33ud_aui", "wxmsw33u_aui"),
        ("wxmsw33ud_html", "wxmsw33u_html"),
        ("wxmsw33ud_media", "wxmsw33u_media"),
        ("wxmsw33ud_propgrid", "wxmsw33u_propgrid"),
        ("wxmsw33ud_ribbon", "wxmsw33u_ribbon"),
        ("wxmsw33ud_richtext", "wxmsw33u_richtext"),
        ("wxmsw33ud_stc", "wxmsw33u_stc"),
        ("wxmsw33ud_webview", "wxmsw33u_webview"),
        ("wxmsw33ud_xrc", "wxmsw33u_xrc"),
        ("wxmsw33ud_gl", "wxmsw33u_gl"),
        ("wxmsw33ud_core", "wxmsw33u_core"),
        ("wxbase33ud", "wxbase33u"),
        ("wxbase33ud_net", "wxbase33u_net"),
        ("wxbase33ud_xml", "wxbase33u_xml"),
        ("wxpngd", "wxpng"),
        ("wxjpegd", "wxjpeg"),
        ("wxtiffd", "wxtiff"),
        ("wxzlibd", "wxzlib"),
        ("wxregexud", "wxregexu"),
        ("wxexpatd", "wxexpat"),
        ("wxwebpd", "wxwebp"),
        ("wxwebpdemuxd", "wxwebpdemux"),
        ("wxsharpyuvd", "wxsharpyuv"),
        ("wxlunasvgd", "wxlunasvg"),
        ("wxscintillad", "wxscintilla"),
        ("wxlexillad", "wxlexilla"),
    ];
    for (debug_name, release_name) in wx_libs {
        let name = if debug { debug_name } else { release_name };
        println!(
            "cargo:rustc-link-arg={}",
            wx_lib_dir.join(format!("{name}.a")).display()
        );
    }

    // The native libraries are C++ (LLVM-MinGW / libc++). This toolchain's
    // libc++.a and libc++abi.a both define the standard exception classes, so the
    // duplicate definitions are tolerated instead of failing the link.
    println!("cargo:rustc-link-arg=-Wl,--allow-multiple-definition");
    println!("cargo:rustc-link-arg=-lc++");
    println!("cargo:rustc-link-arg=-lc++abi");

    // Windows system libraries required by wxWidgets.
    for lib in [
        "comctl32", "uxtheme", "rpcrt4", "ole32", "oleaut32", "oleacc", "uuid", "winmm", "ws2_32",
        "shell32", "shlwapi", "comdlg32", "gdi32", "gdiplus", "msimg32", "winspool", "version",
        "advapi32", "user32", "kernel32", "winhttp", "opengl32", "urlmon", "wininet", "dwmapi",
    ] {
        println!("cargo:rustc-link-arg=-l{lib}");
    }

    embed_manifest(&repo);
}

/// Embeds every `.lua` module under `wx/`, `wx_capi/` and `lua/wx/`.
///
/// The shipped binary is Cargo's `kwxlua`. CMake's `kwxlua` target still builds
/// the replaced `src/main.cpp`, so the bytecode embedding at
/// `CMakeLists.txt:192-208` cannot make `require("wx")` work in the binary users
/// run. This table is the non-LuaJIT path's answer: plain source text, compiled
/// into a chunk by `package.preload` only when a module is first required.
///
/// Module names come from the path relative to its source directory:
/// `wx/foo_gen.lua` is `wx.foo_gen`, `lua/wx/debug_agent.lua` is
/// `wx.debug_agent`. A generator run can emit a module from either tree, so
/// identical names are collapsed with the later directory winning rather than
/// producing a duplicate-key table.
fn embed_lua_modules(repo: &Path) {
    // Order matters: `wx_capi/` overrides `wx/` for the same module name once
    // Phase 6 emits it, and `lua/wx/` holds the hand-written entry points.
    let sources = [
        ("wx", repo.join("wx")),
        ("wx", repo.join("wx_capi")),
        ("wx", repo.join("lua").join("wx")),
    ];

    let mut modules: BTreeMap<String, PathBuf> = BTreeMap::new();
    for (prefix, dir) in sources {
        match fs::metadata(&dir) {
            Ok(metadata) if metadata.is_dir() => {
                println!("cargo:rerun-if-changed={}", dir.display());
                collect_lua_files(&dir, &dir, prefix, &mut modules);
            }
            // Absent until Phase 6 emits `wx_capi/`; an absent tree is not an
            // error, so a build without it still embeds the rest. No
            // `rerun-if-changed` is emitted for it: Cargo reruns a build script
            // on every build when the path does not exist, and watching the
            // repository root instead would rerun on `target/` churn. The
            // warning exists because the consequence of missing that first
            // rebuild is silent: the modules would come from the old tree.
            _ => println!(
                "cargo:warning=kwxlua: {} does not exist; no modules embedded from it. \
                 Rebuild after it is created (Cargo cannot watch an absent directory).",
                dir.display()
            ),
        }
    }

    // The generated tree is required both by its dotted name (`wx.events`, from
    // `lua/wx/init.lua`) and by its bare stem (`kwxffi_gen`, from
    // `kwxffi_helpers_gen.lua`). The LuaJIT bytecode path registered every
    // `wx/*_gen.lua` under the bare stem, so both names must be preloaded or
    // `require` falls through to the file system. Only `*_gen.lua` is aliased:
    // `app.lua` and `events.lua` are required as `wx.app`/`wx.events` only, and
    // a bare `app` alias would shadow a user module of that name.
    for (name, path) in modules.clone() {
        if !name.starts_with("wx.") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if !stem.ends_with("_gen") {
            continue;
        }
        let in_generated_tree = path.parent() == Some(repo.join("wx").as_path())
            || path.parent() == Some(repo.join("wx_capi").as_path());
        if in_generated_tree {
            modules.insert(stem.to_string(), path);
        }
    }

    let mut generated = String::from(
        "// @generated by crates/kwxlua/build.rs — do not edit.\n\
         pub static MODULES: &[(&str, &[u8])] = &[\n",
    );
    for (name, path) in &modules {
        generated.push_str(&format!(
            "    ({name:?}, include_bytes!({path:?})),\n",
            path = path.display().to_string()
        ));
    }
    generated.push_str("];\n");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let target = out_dir.join("embedded_modules.rs");
    // Write only on change: `include!` of an identical file still recompiles the
    // crate, and this table holds ~8 MB of source text.
    if fs::read_to_string(&target).ok().as_deref() != Some(generated.as_str()) {
        fs::write(&target, generated).expect("write embedded_modules.rs");
    }
}

/// Recursively collects `*.lua` under `dir` into `modules`.
///
/// `base` is the source directory the module name is relative to, so a nested
/// file becomes `wx.foo.bar` rather than losing its directory segment.
fn collect_lua_files(
    base: &Path,
    dir: &Path,
    prefix: &str,
    modules: &mut BTreeMap<String, PathBuf>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|e| e.path())
        .collect();
    // Deterministic order, so the generated table is stable between builds.
    entries.sort();

    for path in entries {
        if path.is_dir() {
            collect_lua_files(base, &path, prefix, modules);
            continue;
        }
        if path.extension().and_then(|extension| extension.to_str()) != Some("lua") {
            continue;
        }
        let Ok(relative) = path.strip_prefix(base) else {
            continue;
        };
        let mut name = String::from(prefix);
        for segment in relative.with_extension("").components() {
            let text = segment.as_os_str().to_string_lossy();
            // `init.lua` names its directory, so `wx/init.lua` is `wx`, not
            // `wx.init` — the same convention `package.path`'s `?/init.lua` entry
            // uses.
            if text == "init" {
                continue;
            }
            name.push('.');
            name.push_str(&text);
        }
        modules.insert(name, path.clone());
    }
}

/// Embeds the repository's Common Controls 6.0 / DPI-awareness manifest.
///
/// `src/kwxlua.manifest` is the same file the CMake target embeds, so the Rust
/// binary gets theming and per-monitor DPI behaviour identical to `kwxlua.exe`.
fn embed_manifest(repo: &Path) {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest_path = repo.join("src").join("kwxlua.manifest");
    if !manifest_path.exists() {
        println!(
            "cargo:warning=kwxlua: {} is missing; building without a manifest",
            manifest_path.display()
        );
        return;
    }
    println!("cargo:rerun-if-changed={}", manifest_path.display());

    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg=/MANIFESTINPUT:{}",
            manifest_path.display()
        );
        return;
    }

    // GNU ABI (gnullvm): compile the manifest into a resource object.
    let Ok(out_dir) = env::var("OUT_DIR") else {
        return;
    };
    let out_dir = PathBuf::from(out_dir);
    let rc_path = out_dir.join("kwxlua_manifest.rc");
    let obj_path = out_dir.join("kwxlua_manifest.o");
    let manifest = manifest_path.display().to_string().replace('\\', "/");

    if fs::write(&rc_path, format!("1 24 \"{manifest}\"\n")).is_err() {
        println!(
            "cargo:warning=kwxlua: could not write {}",
            rc_path.display()
        );
        return;
    }

    let windres = env::var("WINDRES").unwrap_or_else(|_| "llvm-windres".to_string());
    let status = Command::new(&windres)
        .arg("-i")
        .arg(&rc_path)
        .arg("-o")
        .arg(&obj_path)
        .status();

    match status {
        Ok(status) if status.success() => {
            println!("cargo:rustc-link-arg={}", obj_path.display());
        }
        _ => println!(
            "cargo:warning=kwxlua: could not compile the Windows manifest with {windres}; \
             building without it"
        ),
    }
}
