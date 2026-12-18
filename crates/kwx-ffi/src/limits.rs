//! Hard caps on the resources a `ffi` program can consume.
//!
//! Why they exist: an unbounded `ffi.new` is a denial-of-service primitive, and
//! an unbounded number of live callbacks exhausts the static trampoline pool.
//! Every allocation, every trampoline slot and every `ffi.load` handle therefore
//! goes through this struct rather than through a bare constant at the call site.
//!
//! # Defaults stay capped; raising one is an explicit opt-in
//!
//! [`Limits::default`] is the capped configuration and is what every state gets
//! at first use.  A program that genuinely needs more calls the `ffi.limits`
//! extension (there is no such entry in LuaJIT, so no existing program can reach
//! it by accident) and names the field it is raising:
//!
//! ```lua
//! ffi.limits{ max_allocation = 256 * 1024 * 1024 }  -- 256 MiB, this cap only
//! ffi.limits{ max_callbacks = "unlimited" }          -- remove that cap alone
//! ffi.limits()                                       -- report the current caps
//! ```
//!
//! Removal is spelled as the string `"unlimited"` rather than as `0`, so a
//! computed value that arrives as zero raises an error instead of silently
//! disabling the check.

/// The caps one state enforces.
#[derive(Clone, Debug)]
pub struct Limits {
    /// Largest single `ffi.new` allocation, in bytes.
    pub max_allocation: usize,
    /// Largest number of live trampoline slots across every family.
    pub max_callbacks: usize,
    /// Largest number of `ffi.load` handles a state may hold.
    pub max_libraries: usize,
}

/// A cap value as a program supplies it to `ffi.limits`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Setting {
    /// A positive limit.
    Finite(usize),
    /// No limit: the check is skipped for that field.
    Unlimited,
}

impl Limits {
    /// The default single-allocation cap: [`Limits::MAX_ALLOCATION`].
    ///
    /// 64 MiB is far above any buffer this repository's samples allocate (the
    /// largest is a 4 KiB DnD payload) yet small enough that a runaway
    /// `ffi.new("char[?]", huge)` fails cleanly instead of driving the process
    /// into swap.  Phase 10 makes it opt-out per state.
    pub const MAX_ALLOCATION: usize = 64 * 1024 * 1024;

    /// 512 live callbacks: `wx/events.lua` pools one per (handler, event type),
    /// and the widest sample connects a few dozen.
    pub const MAX_CALLBACKS: usize = 512;

    /// 64 loaded libraries; `ffi.load` is used twice in this repository.
    pub const MAX_LIBRARIES: usize = 64;

    /// The stored value that means "no cap".  Not a number a program can pass:
    /// only the string `"unlimited"` produces it.
    pub const UNLIMITED: usize = usize::MAX;

    /// The three field names `ffi.limits` accepts, in report order.
    pub const FIELDS: [&'static str; 3] = ["max_allocation", "max_callbacks", "max_libraries"];

    /// True when `limit` is [`Limits::UNLIMITED`].
    pub fn is_unlimited(limit: usize) -> bool {
        limit == Limits::UNLIMITED
    }

    /// Applies one `ffi.limits` entry.
    ///
    /// `field` must be one of [`Limits::FIELDS`]; an unknown name is an error
    /// rather than a silently ignored typo, because a misspelt field would leave
    /// the program believing it had raised a cap it had not.
    pub fn set(&mut self, field: &str, setting: Setting) -> Result<(), String> {
        let slot = match field {
            "max_allocation" => &mut self.max_allocation,
            "max_callbacks" => &mut self.max_callbacks,
            "max_libraries" => &mut self.max_libraries,
            other => {
                return Err(format!(
                    "ffi: unknown limit '{other}'; expected one of {}",
                    Limits::FIELDS.join(", ")
                ))
            }
        };
        *slot = match setting {
            Setting::Finite(value) => value,
            Setting::Unlimited => Limits::UNLIMITED,
        };
        Ok(())
    }

    /// The current value of `field`, or `None` for an unknown name.
    pub fn get(&self, field: &str) -> Option<usize> {
        match field {
            "max_allocation" => Some(self.max_allocation),
            "max_callbacks" => Some(self.max_callbacks),
            "max_libraries" => Some(self.max_libraries),
            _ => None,
        }
    }

    /// Parses the Lua value a program passed for one field.
    ///
    /// Accepts a positive integer, or the string `"unlimited"`.  A zero, a
    /// negative, a float with a fraction, or any other string is rejected: the
    /// no-cap state must be requested by name.
    pub fn parse_setting(integer: Option<i64>, text: Option<&str>) -> Result<Setting, String> {
        if let Some(text) = text {
            return match text {
                "unlimited" => Ok(Setting::Unlimited),
                other => Err(format!(
                    "ffi: limit value '{other}' is not recognised; pass a positive integer \
                     or the string \"unlimited\""
                )),
            };
        }
        match integer {
            Some(value) if value > 0 => Ok(Setting::Finite(value as usize)),
            Some(value) => Err(format!(
                "ffi: limit {value} is not positive; pass a positive integer or the string \
                 \"unlimited\""
            )),
            None => Err(String::from(
                "ffi: a limit must be a positive integer or the string \"unlimited\"",
            )),
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_allocation: Limits::MAX_ALLOCATION,
            max_callbacks: Limits::MAX_CALLBACKS,
            max_libraries: Limits::MAX_LIBRARIES,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Limits, Setting};

    /// The regression this guards: a state that never calls `ffi.limits` must
    /// stay capped, whatever the opt-in path does.
    #[test]
    fn defaults_are_capped() {
        let limits = Limits::default();
        assert_eq!(limits.max_allocation, Limits::MAX_ALLOCATION);
        assert_eq!(limits.max_callbacks, Limits::MAX_CALLBACKS);
        assert_eq!(limits.max_libraries, Limits::MAX_LIBRARIES);
        for field in Limits::FIELDS {
            let value = limits.get(field).expect("known field");
            assert!(!Limits::is_unlimited(value), "{field} must start capped");
        }
    }

    #[test]
    fn raising_one_field_leaves_the_others_capped() {
        let mut limits = Limits::default();
        limits
            .set("max_allocation", Setting::Finite(128 * 1024 * 1024))
            .expect("known field");
        assert_eq!(limits.max_allocation, 128 * 1024 * 1024);
        assert_eq!(limits.max_callbacks, Limits::MAX_CALLBACKS);
        assert_eq!(limits.max_libraries, Limits::MAX_LIBRARIES);
    }

    #[test]
    fn unlimited_is_spelled_by_name_only() {
        let mut limits = Limits::default();
        limits
            .set("max_callbacks", Setting::Unlimited)
            .expect("known field");
        assert!(Limits::is_unlimited(limits.max_callbacks));
        // The opt-out is not reachable by passing an integer, including zero.
        assert_eq!(
            Limits::parse_setting(Some(0), None),
            Err(String::from(
                "ffi: limit 0 is not positive; pass a positive integer or the string \"unlimited\""
            ))
        );
        assert_eq!(
            Limits::parse_setting(None, Some("unlimited")),
            Ok(Setting::Unlimited)
        );
    }

    #[test]
    fn a_misspelt_field_is_rejected() {
        let mut limits = Limits::default();
        let error = limits
            .set("max_alloc", Setting::Finite(1))
            .expect_err("unknown field");
        assert!(error.contains("unknown limit 'max_alloc'"), "{error}");
    }
}
