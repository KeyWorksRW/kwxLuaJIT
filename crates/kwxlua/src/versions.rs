//! Mapping a detection result onto a compiled-in ABI.
//!
//! [`crate::detect`] answers "which release does the script need"; this module
//! answers "can this binary provide it". The two are separate because a script
//! can be perfectly detected and still be un-runnable when `KWXLUA_LUA_IMPL`
//! built a subset of the five releases.

use lua_host::{Runtime, Version};

use crate::detect::Detection;

/// Resolves `detection` to a runtime, or explains which releases exist.
///
/// The error names the release the script needs, the rule that chose it, and
/// every release the archive actually contains, so a build configured for a
/// single ABI produces an actionable message rather than a parse failure.
pub fn resolve(detection: &Detection) -> Result<&'static Runtime, String> {
    if let Some(runtime) = Runtime::select(detection.version) {
        return Ok(runtime);
    }
    Err(format!(
        "the script needs Lua {} (chosen by {}: {}), but this binary contains only {}",
        detection.version,
        detection.signal.as_str(),
        detection.detail,
        compiled_in()
    ))
}

/// The compiled-in releases as `5.1.5 5.2.4 …`, oldest first.
pub fn compiled_in() -> String {
    Runtime::available()
        .iter()
        .filter_map(|version| Runtime::select(*version))
        .map(|runtime| {
            let (major, minor, patch) = runtime.patch_level();
            format!("{major}.{minor}.{patch}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The highest compiled-in release, for a run with no script to detect from.
pub fn highest() -> Option<&'static Runtime> {
    Runtime::available()
        .iter()
        .filter_map(|version| Runtime::select(*version))
        .max_by_key(|runtime| runtime.version())
}

/// Whether `version` is one of the releases this build carries.
pub fn is_compiled_in(version: Version) -> bool {
    Runtime::select(version).is_some()
}

#[cfg(test)]
mod tests {
    use super::{compiled_in, highest, is_compiled_in};
    use lua_host::{Runtime, Version};

    #[test]
    fn reports_one_patch_level_per_compiled_release() {
        assert_eq!(
            compiled_in().split_whitespace().count(),
            Runtime::available().len()
        );
    }

    #[test]
    fn highest_is_the_last_available_release() {
        let highest = highest().expect("at least one release is linked");
        assert_eq!(
            highest.version(),
            *Runtime::available().last().expect("non-empty")
        );
    }

    #[test]
    fn a_release_is_compiled_in_exactly_when_it_selects() {
        for version in Version::ALL {
            assert_eq!(is_compiled_in(version), Runtime::select(version).is_some());
        }
    }
}
