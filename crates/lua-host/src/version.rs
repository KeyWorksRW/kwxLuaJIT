//! The five vendored Lua releases, named by the two numbers that distinguish
//! their ABIs.
//!
//! `Version` is the only thing the host uses to choose an ABI; it never carries
//! a path, a library handle or a runtime identifier. The mapping to a compiled
//! table entry happens in [`crate::Runtime::select`].

use std::fmt;

/// An upstream Lua release compiled into the executable.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Version {
    /// 5.1.5
    Lua51,
    /// 5.2.4
    Lua52,
    /// 5.3.6
    Lua53,
    /// 5.4.9
    Lua54,
    /// 5.5.1
    Lua55,
}

impl Version {
    /// Every version this crate knows about, oldest first.
    ///
    /// This is the *known* set, not the compiled-in set: a build selects a
    /// subset when `KWXLUA_LUA_IMPL` names one release. Use
    /// [`crate::Runtime::available`] for what the linked archive actually holds.
    pub const ALL: [Version; 5] = [
        Version::Lua51,
        Version::Lua52,
        Version::Lua53,
        Version::Lua54,
        Version::Lua55,
    ];

    /// The `major` value of the release, always 5 so far.
    pub fn major(self) -> i32 {
        5
    }

    /// The `minor` value: 1 through 5.
    pub fn minor(self) -> i32 {
        match self {
            Version::Lua51 => 1,
            Version::Lua52 => 2,
            Version::Lua53 => 3,
            Version::Lua54 => 4,
            Version::Lua55 => 5,
        }
    }

    /// The upstream release's patch level (the third number of `LUA_RELEASE`).
    pub fn patch(self) -> i32 {
        match self {
            Version::Lua51 => 5,
            Version::Lua52 => 4,
            Version::Lua53 => 6,
            Version::Lua54 => 9,
            Version::Lua55 => 1,
        }
    }

    /// The short form used on the command line: `"5.1"` .. `"5.5"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Version::Lua51 => "5.1",
            Version::Lua52 => "5.2",
            Version::Lua53 => "5.3",
            Version::Lua54 => "5.4",
            Version::Lua55 => "5.5",
        }
    }

    /// The version whose `(major, minor)` pair is `major.minor`, if any.
    pub fn from_parts(major: i32, minor: i32) -> Option<Version> {
        if major != 5 {
            return None;
        }
        match minor {
            1 => Some(Version::Lua51),
            2 => Some(Version::Lua52),
            3 => Some(Version::Lua53),
            4 => Some(Version::Lua54),
            5 => Some(Version::Lua55),
            _ => None,
        }
    }

    /// Parses the spellings accepted by `--lua`: `5.1`, `5.1.5`, `51`, `v51`.
    ///
    /// The patch level is accepted and discarded because the ABI is fully
    /// determined by `major.minor`; there is no per-patch selection.
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.trim().to_ascii_lowercase();
        let text = text.strip_prefix("lua").unwrap_or(&text);
        let text = text.strip_prefix('v').unwrap_or(text);

        let mut parts = text.split('.');
        let major = parts.next()?.parse::<i32>().ok()?;

        // "51" is a single token holding both numbers.
        if text.len() == 2 && !text.contains('.') {
            return Version::from_parts(major / 10, major % 10);
        }

        let minor = parts.next()?.parse::<i32>().ok()?;
        // A trailing patch is allowed but must look like a number.
        if let Some(patch) = parts.next() {
            patch.parse::<i32>().ok()?;
        }

        Version::from_parts(major, minor)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::Version;

    #[test]
    fn parses_every_command_line_spelling() {
        assert_eq!(Version::parse("5.1"), Some(Version::Lua51));
        assert_eq!(Version::parse("5.5"), Some(Version::Lua55));
        assert_eq!(Version::parse("5.4.9"), Some(Version::Lua54));
        assert_eq!(Version::parse("v53"), Some(Version::Lua53));
        assert_eq!(Version::parse("51"), Some(Version::Lua51));
        assert_eq!(Version::parse("Lua 5.2"), None);
        assert_eq!(Version::parse("6.0"), None);
        assert_eq!(Version::parse("5.6"), None);
    }

    #[test]
    fn orders_oldest_first() {
        let mut versions = Version::ALL;
        versions.sort();
        assert_eq!(versions[0], Version::Lua51);
        assert_eq!(versions[4], Version::Lua55);
    }
}
