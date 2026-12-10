//! Native link line for `kwx-ffi`.
//!
//! The only native dependency is the system `libffi` from the MSYS2 clang64
//! tree, linked statically.  See `src/ffi.rs` for why the `libffi-sys` crate is
//! not used.

use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/ffi.rs");

    // The same tree the C/C++ side is built with.  An override exists so a
    // different MSYS2 root does not need a source edit.
    let clang64 =
        env::var("KWX_FFI_LIBFFI_DIR").unwrap_or_else(|_| String::from("C:/msys64/clang64/lib"));
    let clang64 = PathBuf::from(clang64);
    if clang64.join("libffi.a").is_file() {
        println!("cargo:rustc-link-search=native={}", clang64.display());
        println!("cargo:rustc-link-lib=static=ffi");
    } else {
        // Without libffi the crate cannot build.  Say so plainly instead of
        // failing later with an undefined `ffi_prep_cif`.
        panic!(
            "kwx-ffi: libffi.a not found in {}; set KWX_FFI_LIBFFI_DIR to the \
             directory that holds it",
            clang64.display()
        );
    }
}
