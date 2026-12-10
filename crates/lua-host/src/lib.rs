//! Version-neutral host over the Lua ABIs compiled into the kwxLuaJIT binary.
//!
//! All five vendored upstream releases (5.1.5 … 5.5.1) live in one archive,
//! `libkwxlua_rt_static.a`, each built with its global symbols renamed and its
//! own compilation of `src/rt_shim.c`. That archive defines a NULL-terminated
//! table of `struct kwxlua_rt` entries — one per compiled-in ABI — and this
//! crate selects one entry by [`Version`]. Nothing is loaded at run time: the
//! table is a link-time symbol.
//!
//! ```no_run
//! use lua_host::{LuaState, Version};
//!
//! let runtime = lua_host::Runtime::select(Version::Lua55).expect("5.5 is compiled in");
//! let state = LuaState::open(runtime).expect("luaL_newstate failed");
//! state.open_libs();
//! ```
//!
//! # Safety boundary
//!
//! `unsafe` is confined to [`raw`]. Every other module here, and every caller,
//! works through safe wrappers whose contracts are the stack discipline of the
//! Lua C API: an index is valid only while the value it names is on the state's
//! stack, and a [`LuaState`] must not outlive the runtime it was opened from.

mod raw;
mod state;
mod version;

pub use raw::CFunction;
pub use raw::{CallbackFn, FfiInvoke, StackApi};
pub use state::{LuaState, Status, MULTRET};
pub use version::Version;

/// Must equal `KWXLUA_RT_ABI_VERSION` in `src/rt_shim.h`.
///
/// The crate's `build.rs` reads that header and fails the build when the two
/// disagree, because the `struct kwxlua_rt` layout is shared by field order rather
/// than by a name-mangled type. A mismatch would silently call the wrong pointer.
pub const ABI_VERSION: i32 = 2;

use std::sync::OnceLock;

/// One compiled-in ABI, selected by [`Version`].
///
/// Obtained from [`Runtime::select`]; it borrows the static table entry and
/// carries no state of its own, so it is cheap to copy and safe to share.
#[derive(Copy, Clone)]
pub struct Runtime {
    entry: &'static raw::Rt,
}

/// The compiled-in entries, scanned once.
fn entries() -> &'static [&'static raw::Rt] {
    static ENTRIES: OnceLock<Vec<&'static raw::Rt>> = OnceLock::new();
    ENTRIES.get_or_init(raw::entries)
}

impl Runtime {
    /// The compiled-in runtime for `version`.
    ///
    /// Returns `None` when that release was not part of this build: CMake's
    /// `KWXLUA_LUA_IMPL` can select a single release, so a valid [`Version`] is
    /// not necessarily present. [`Runtime::available`] reports what is.
    pub fn select(version: Version) -> Option<&'static Runtime> {
        // The table is scanned once; the `OnceLock` owns the resulting array, so
        // the returned reference is genuinely `'static` and no scan repeats.
        static SELECTED: OnceLock<[Option<Runtime>; 5]> = OnceLock::new();
        let selected = SELECTED.get_or_init(|| {
            let mut slots: [Option<Runtime>; 5] = [None; 5];
            for entry in entries() {
                let Some(found) =
                    Version::from_parts(entry.version_fields().0, entry.version_fields().1)
                else {
                    continue;
                };
                let index = found.minor() as usize - 1;
                slots[index] = Some(Runtime { entry });
            }
            slots
        });

        let index = version.minor() as usize - 1;
        selected[index].as_ref()
    }

    /// The ABI tag from the table, `"v51"` .. `"v55"`.
    pub fn tag(&self) -> &'static str {
        self.entry.tag()
    }

    /// `major`, `minor`, `patch` as recorded in the table entry.
    pub fn patch_level(&self) -> (i32, i32, i32) {
        self.entry.version_fields()
    }

    /// `major*10000 + minor*100 + patch`, the value upstream's `LUA_VERSION_NUM`
    /// callers expect.
    pub fn version_number(&self) -> i32 {
        self.entry.version_number()
    }

    /// The upstream `LUA_RELEASE` string of this ABI, e.g. `"Lua 5.4.9"`.
    pub fn abi_tag(&self) -> &'static str {
        self.entry.abi_tag()
    }

    /// The [`Version`] this runtime implements.
    pub fn version(&self) -> Version {
        let (major, minor, _) = self.patch_level();
        Version::from_parts(major, minor).unwrap_or(Version::Lua51)
    }

    /// Every release compiled into this build, oldest first.
    ///
    /// The slice is derived from the linked table, not from [`Version::ALL`], so
    /// a single-version build reports exactly the one release it contains.
    pub fn available() -> &'static [Version] {
        static AVAILABLE: OnceLock<Vec<Version>> = OnceLock::new();
        AVAILABLE.get_or_init(|| {
            let mut found: Vec<Version> = entries()
                .iter()
                .filter_map(|entry| {
                    let (major, minor, _) = entry.version_fields();
                    Version::from_parts(major, minor)
                })
                .collect();
            found.sort();
            found
        })
    }

    /// The table entry this runtime borrows. Used by [`LuaState`].
    pub(crate) fn entry(self) -> &'static raw::Rt {
        self.entry
    }
}

#[cfg(test)]
mod tests {
    use super::Runtime;
    use crate::Version;

    #[test]
    fn reports_the_versions_the_archive_contains() {
        let available = Runtime::available();
        assert!(
            !available.is_empty(),
            "no Lua ABI is linked into the test binary"
        );
        for version in available {
            let runtime = Runtime::select(*version).expect("an available version must select");
            assert_eq!(runtime.version(), *version);
        }
    }

    #[test]
    fn selects_only_what_is_available() {
        for version in Version::ALL {
            if Runtime::available().contains(&version) {
                assert!(Runtime::select(version).is_some());
            } else {
                assert!(Runtime::select(version).is_none());
            }
        }
    }
}
