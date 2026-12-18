//! Content-based Lua version detection.
//!
//! `kwxlua script.lua` has to choose one of the compiled-in ABIs without a
//! flag, and parsing the script is not enough on its own: `unpack`, `loadstring`,
//! `setfenv`, `getfenv`, `bit32` and `table.getn` are ordinary identifiers in
//! every release, so a script that calls them parses everywhere and fails only
//! when the call executes. Detection is therefore four ordered stages:
//!
//! 1. A precompiled chunk names its own release in the header. That byte is
//!    authoritative — a 5.1 chunk must never be handed to 5.5.
//! 2. Syntax only newer releases accept raises the floor (`min-lex`): `goto` and
//!    `::label::` need 5.2, `//`, `<<`, `>>` and binary `&`/`|`/`~` need 5.3,
//!    `<const>`/`<close>` need 5.4, and a `global` declaration or a named vararg
//!    parameter needs 5.5.
//! 3. Calls to library names removed after 5.1 (or after 5.2, for `bit32`)
//!    lower the ceiling (`max-lex`), because this build applies none of the
//!    `LUA_COMPAT_*` switches that would restore them.
//! 4. Between the two bounds every available release parses a throwaway copy,
//!    newest first. A probe only loads the chunk — it never calls into it — and
//!    the throwaway state is closed on every path, including failure.
//!
//! Both lexers are conservative on purpose. A missed newer-syntax token costs
//! nothing because the parse probe still rejects the older releases; a false
//! positive could invent a floor/ceiling conflict, so ambiguous forms (a
//! variable named `global`, a `...` expression) are not treated as features.

use std::fmt;

use lua_host::{LuaState, Runtime, Version};

/// Every precompiled chunk starts with these four bytes: `LUA_SIGNATURE` is
/// `"\033Lua"` in 5.1 and `"\x1bLua"` in 5.2+, which encode identically.
const SIGNATURE: &[u8] = b"\x1bLua";

/// `LUAC_VERSION` follows the signature. 5.1 writes 0x51 and 5.2+ write
/// 0x52..=0x55; the format byte at offset 5 is 0 in all five official builds, so
/// the version byte alone identifies the release.
const HEADER_VERSION_OFFSET: usize = 4;

/// The signal that decided a [`Detection`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Signal {
    /// A precompiled chunk's header named its release.
    Header,
    /// Newer-only syntax raised the minimum release.
    MinLex,
    /// A call removed from later releases lowered the maximum release.
    MaxLex,
    /// A parse probe chose between the surviving releases.
    ParseProbe,
}

impl Signal {
    /// The name reported under `--verbose` and in resolution errors.
    pub fn as_str(self) -> &'static str {
        match self {
            Signal::Header => "header",
            Signal::MinLex => "min-lex",
            Signal::MaxLex => "max-lex",
            Signal::ParseProbe => "parse-probe",
        }
    }
}

/// The release a script needs, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detection {
    /// The release to run the script under.
    pub version: Version,
    /// The rule that decided it.
    pub signal: Signal,
    /// Human-readable explanation, printed under `--verbose`.
    pub detail: String,
}

/// Why detection could not name a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DetectError {
    /// A precompiled chunk whose version byte is not one of 0x51..=0x55.
    UnknownBytecodeVersion(u8),
    /// The script needs a newer release than its own calls allow.
    Conflict {
        /// The release the newer syntax demands.
        minimum: Version,
        /// The token that raised the floor.
        minimum_token: &'static str,
        /// The newest release the older calls allow.
        maximum: Version,
        /// The token that lowered the ceiling.
        maximum_token: &'static str,
    },
    /// Every candidate release failed to parse the script.
    NoCandidateParsed {
        /// The bottom of the candidate range.
        floor: Version,
        /// The top of the candidate range.
        ceiling: Version,
        /// The diagnostic from the last release tried.
        last_error: String,
    },
}

impl fmt::Display for DetectError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DetectError::UnknownBytecodeVersion(byte) => write!(
                formatter,
                "precompiled chunk has unrecognised Lua version byte {byte:#04x}; \
                 expected 0x51..=0x55"
            ),
            DetectError::Conflict {
                minimum,
                minimum_token,
                maximum,
                maximum_token,
            } => write!(
                formatter,
                "the script needs Lua {minimum} or newer because of `{minimum_token}`, \
                 but `{maximum_token}` does not exist above Lua {maximum}, so no Lua \
                 release satisfies both"
            ),
            DetectError::NoCandidateParsed {
                floor,
                ceiling,
                last_error,
            } => write!(
                formatter,
                "no compiled Lua release between {floor} and {ceiling} parsed the script; \
                 last error: {last_error}"
            ),
        }
    }
}

impl std::error::Error for DetectError {}

/// Chooses the release `source` needs, or explains why none fits.
///
/// `name` is only used as the chunk name in parse-probe error messages.
///
/// A detected release that this build does not contain is still returned: that
/// is [`crate::versions::resolve`]'s error to report, because only it knows what
/// the archive actually carries.
pub fn select(source: &[u8], name: &str) -> Result<Detection, DetectError> {
    let text = strip_preamble(source);

    if let Some(header) = header_version(text) {
        return header;
    }

    let features = scan(text);
    if features.floor > features.ceiling {
        return Err(DetectError::Conflict {
            minimum: features.floor,
            minimum_token: features.floor_token.unwrap_or("newer syntax"),
            maximum: features.ceiling,
            maximum_token: features.ceiling_token.unwrap_or("an older library call"),
        });
    }

    let candidates: Vec<Version> = Runtime::available()
        .iter()
        .rev()
        .copied()
        .filter(|version| *version >= features.floor && *version <= features.ceiling)
        .collect();

    if candidates.is_empty() {
        // Nothing compiled lies between the bounds; report the bound that shut
        // the window so `versions::resolve` can name the release this build lacks.
        return Ok(unreachable_within_bounds(&features));
    }

    let mut rejected: Vec<String> = Vec::new();
    for candidate in &candidates {
        match parses(*candidate, text, name) {
            Ok(()) => {
                let signal = deciding_signal(&features, *candidate);
                let detail = match signal {
                    Signal::MaxLex => cap_detail(&features),
                    Signal::MinLex => floor_detail(&features),
                    _ => probe_detail(*candidate, &rejected),
                };
                return Ok(Detection {
                    version: *candidate,
                    signal,
                    detail,
                });
            }
            Err(message) => rejected.push(format!("Lua {candidate}: {message}")),
        }
    }

    Err(DetectError::NoCandidateParsed {
        floor: features.floor,
        ceiling: features.ceiling,
        last_error: rejected
            .last()
            .cloned()
            .unwrap_or_else(|| String::from("no candidate runtime could be opened")),
    })
}

/// A bytecode chunk's release, from its header.
fn header_version(text: &[u8]) -> Option<Result<Detection, DetectError>> {
    if !text.starts_with(SIGNATURE) || text.len() <= HEADER_VERSION_OFFSET {
        return None;
    }
    let byte = text[HEADER_VERSION_OFFSET];
    let version = match byte {
        0x51 => Version::Lua51,
        0x52 => Version::Lua52,
        0x53 => Version::Lua53,
        0x54 => Version::Lua54,
        0x55 => Version::Lua55,
        other => return Some(Err(DetectError::UnknownBytecodeVersion(other))),
    };
    Some(Ok(Detection {
        version,
        signal: Signal::Header,
        detail: format!("chunk header names Lua {version} (version byte {byte:#04x})"),
    }))
}

/// Parses `text` in a throwaway state for `runtime` and drops the state.
///
/// The chunk is loaded, never called: `luaL_loadbuffer` compiles it and the
/// resulting function is discarded with the state, so a probe cannot run a line
/// of the script or leave anything half-built behind.
///
/// `Err` means either that the release rejected the chunk or that this build does
/// not contain it; the two are not distinguished because both make the release
/// unusable as a candidate.
pub fn parses(version: Version, source: &[u8], name: &str) -> Result<(), String> {
    let Some(runtime) = Runtime::select(version) else {
        return Err(format!("Lua {version} is not compiled into this binary"));
    };
    let Some(state) = LuaState::open(runtime) else {
        return Err(String::from("luaL_newstate failed"));
    };
    // `state` owns the ABI handle and closes it in `Drop`, so both the success
    // and the failure path run `lua_close` exactly once.
    let status = state.load_buffer(source, name);
    if status.is_ok() {
        return Ok(());
    }
    Err(state
        .to_string(-1)
        .unwrap_or_else(|| format!("load failed with status {}", status.code())))
}

/// Drops a UTF-8 BOM and a shebang line, both of which `luaL_loadfile` skips.
fn strip_preamble(source: &[u8]) -> &[u8] {
    let source = source
        .strip_prefix(b"\xEF\xBB\xBF".as_slice())
        .unwrap_or(source);
    if source.first() != Some(&b'#') {
        return source;
    }
    match source.iter().position(|byte| *byte == b'\n') {
        Some(index) => &source[index + 1..],
        None => &[],
    }
}

/// No compiled release sits between the bounds: report the bound that shut it.
fn unreachable_within_bounds(features: &Features) -> Detection {
    let highest = Runtime::available().last().copied();
    if highest.is_some_and(|release| release > features.ceiling) {
        Detection {
            version: features.ceiling,
            signal: Signal::MaxLex,
            detail: cap_detail(features),
        }
    } else {
        Detection {
            version: features.floor,
            signal: Signal::MinLex,
            detail: floor_detail(features),
        }
    }
}

/// Names the bound that actually excluded releases, else returns `ParseProbe`.
fn deciding_signal(features: &Features, chosen: Version) -> Signal {
    // A token only counts as the decider when the chosen release *is* that
    // bound: otherwise the token merely described a range the probe narrowed.
    if features.ceiling_token.is_some() && chosen == features.ceiling {
        return Signal::MaxLex;
    }
    if features.floor_token.is_some() && chosen == features.floor {
        return Signal::MinLex;
    }
    Signal::ParseProbe
}

fn floor_detail(features: &Features) -> String {
    match features.floor_token {
        Some(token) => format!("raised to Lua {} by `{token}`", features.floor),
        None => format!(
            "the lowest release that can run the script is Lua {}",
            features.floor
        ),
    }
}

fn cap_detail(features: &Features) -> String {
    match features.ceiling_token {
        Some(token) => format!("capped at Lua {} by `{token}`", features.ceiling),
        None => format!(
            "the highest release the script can run on is Lua {}",
            features.ceiling
        ),
    }
}

fn probe_detail(chosen: Version, rejected: &[String]) -> String {
    if rejected.is_empty() {
        format!("parse probe: Lua {chosen} parsed the script")
    } else {
        format!(
            "parse probe: Lua {chosen} parsed after rejecting {}",
            rejected.join("; ")
        )
    }
}

/// The version bounds a script's syntax imposes.
struct Features {
    floor: Version,
    floor_token: Option<&'static str>,
    ceiling: Version,
    ceiling_token: Option<&'static str>,
}

impl Features {
    fn new() -> Features {
        Features {
            floor: Version::Lua51,
            floor_token: None,
            ceiling: Version::Lua55,
            ceiling_token: None,
        }
    }

    /// Raises the floor to `version`, keeping the highest feature seen.
    fn require(&mut self, version: Version, token: &'static str) {
        if version > self.floor {
            self.floor = version;
            self.floor_token = Some(token);
        }
    }

    /// Lowers the ceiling to `version`, keeping the lowest feature seen.
    fn cap_at(&mut self, version: Version, token: &'static str) {
        if version < self.ceiling {
            self.ceiling = version;
            self.ceiling_token = Some(token);
        }
    }
}

/// Scans `text` for the version bounds its syntax imposes.
///
/// Strings, long strings, long comments and line comments are skipped, so the
/// `//` in a C declaration inside `ffi.cdef[[ … ]]` is not read as integer
/// division.
fn scan(text: &[u8]) -> Features {
    let mut features = Features::new();
    let mut index = 0;
    // True when the previous token was a bare `.` or `:`, so an identifier is a
    // field name (`string.unpack`) rather than a bare global (`unpack`).
    let mut field_prefix = false;

    while index < text.len() {
        match text[index] {
            b'-' if text.get(index + 1) == Some(&b'-') => {
                index += 2;
                if let Some((body, level)) = long_bracket(text, index) {
                    index = skip_long(text, body, level);
                } else {
                    index = skip_line(text, index);
                }
                field_prefix = false;
            }
            b'[' => {
                if let Some((body, level)) = long_bracket(text, index) {
                    index = skip_long(text, body, level);
                } else {
                    index += 1;
                }
                field_prefix = false;
            }
            b'\'' | b'"' => {
                index = skip_short_string(text, index);
                field_prefix = false;
            }
            byte if is_ident_start(byte) => {
                let end = word_end(text, index);
                let word = &text[index..end];
                if word == b"goto" && !field_prefix {
                    // `t.goto` is a field named `goto`: legal on 5.1, a syntax
                    // error on 5.2+, where `goto` is reserved. The parse probe
                    // rejects 5.2+ for it, so no floor is needed.
                    features.require(Version::Lua52, "goto");
                } else if word == b"global" {
                    // Only a declaration raises the floor; `global` is otherwise
                    // an ordinary name, even in 5.5's compatibility mode.
                    if global_declaration_at(text, end) {
                        features.require(Version::Lua55, "global");
                    }
                } else if !field_prefix {
                    cap_on_removed_library(&mut features, text, word, end);
                }
                field_prefix = false;
                index = end;
            }
            b':' if text.get(index + 1) == Some(&b':') => {
                features.require(Version::Lua52, "::label::");
                field_prefix = false;
                index += 2;
            }
            b':' => {
                field_prefix = true;
                index += 1;
            }
            b'<' if text.get(index + 1) == Some(&b'<') => {
                features.require(Version::Lua53, "<<");
                field_prefix = false;
                index += 2;
            }
            b'<' => {
                if let Some((token, end)) = attribute_at(text, index) {
                    features.require(Version::Lua54, token);
                    index = end;
                } else {
                    index += 1;
                }
                field_prefix = false;
            }
            b'>' if text.get(index + 1) == Some(&b'>') => {
                features.require(Version::Lua53, ">>");
                field_prefix = false;
                index += 2;
            }
            b'/' if text.get(index + 1) == Some(&b'/') => {
                features.require(Version::Lua53, "//");
                field_prefix = false;
                index += 2;
            }
            b'&' => {
                features.require(Version::Lua53, "&");
                field_prefix = false;
                index += 1;
            }
            b'|' => {
                features.require(Version::Lua53, "|");
                field_prefix = false;
                index += 1;
            }
            b'~' => {
                if text.get(index + 1) == Some(&b'=') {
                    index += 2;
                } else {
                    features.require(Version::Lua53, "~");
                    index += 1;
                }
                field_prefix = false;
            }
            b'.' => {
                if text.get(index + 1) == Some(&b'.') && text.get(index + 2) == Some(&b'.') {
                    if named_vararg_at(text, index + 3) {
                        features.require(Version::Lua55, "... name");
                    }
                    index += 3;
                    field_prefix = false;
                } else if text.get(index + 1) == Some(&b'.') {
                    index += 2;
                    field_prefix = false;
                } else {
                    index += 1;
                    field_prefix = true;
                }
            }
            byte => {
                if !byte.is_ascii_whitespace() {
                    field_prefix = false;
                }
                index += 1;
            }
        }
    }

    features
}

/// Lowers the ceiling when `word` names a library entry later releases lack.
///
/// `unpack`, `loadstring`, `setfenv`, `getfenv`, `module` and `table.getn` were
/// removed in 5.2, so they cap the choice at 5.1. `bit32` was *introduced* in
/// 5.2 and removed in 5.3, so it caps at 5.2 — capping it at 5.1 would hand a
/// 5.2 script to the one release that cannot run it.
fn cap_on_removed_library(features: &mut Features, text: &[u8], word: &[u8], end: usize) {
    if called_at(text, end) {
        let token = match word {
            b"unpack" => Some("unpack("),
            b"loadstring" => Some("loadstring("),
            b"setfenv" => Some("setfenv("),
            b"getfenv" => Some("getfenv("),
            b"module" => Some("module("),
            _ => None,
        };
        if let Some(token) = token {
            features.cap_at(Version::Lua51, token);
            return;
        }
    }
    if word == b"bit32" && followed_by(text, end, b'.') {
        features.cap_at(Version::Lua52, "bit32.");
    } else if word == b"table" && table_getn_at(text, end) {
        features.cap_at(Version::Lua51, "table.getn(");
    }
}

/// `name(` with arbitrary whitespace before the bracket.
fn called_at(text: &[u8], index: usize) -> bool {
    followed_by(text, index, b'(')
}

fn followed_by(text: &[u8], index: usize, expected: u8) -> bool {
    let index = skip_whitespace(text, index);
    text.get(index) == Some(&expected)
}

/// `table` `.` `getn` `(` — the compound the plan names explicitly.
fn table_getn_at(text: &[u8], index: usize) -> bool {
    let index = skip_whitespace(text, index);
    if text.get(index) != Some(&b'.') {
        return false;
    }
    let index = skip_whitespace(text, index + 1);
    let Some(rest) = text.get(index..) else {
        return false;
    };
    if !rest.starts_with(b"getn") {
        return false;
    }
    let after = index + 4;
    if is_ident_continue(text.get(after)) {
        return false;
    }
    called_at(text, after)
}

/// A `global` declaration: `global name`, `global *`, `global <attr>`, or
/// `global function`. The name must not be a keyword, and no newline may
/// intervene, so `if global and x then` and `y = global` stay undetected.
fn global_declaration_at(text: &[u8], index: usize) -> bool {
    let index = skip_blanks(text, index);
    match text.get(index) {
        Some(b'*') | Some(b'<') => true,
        Some(&byte) if is_ident_start(byte) => {
            let end = word_end(text, index);
            let word = &text[index..end];
            word == b"function" || !is_reserved(word)
        }
        _ => false,
    }
}

/// A named vararg parameter, `... name`, on the same line. The name must not be
/// a keyword, so `... and x` (a plain vararg expression) stays undetected.
fn named_vararg_at(text: &[u8], index: usize) -> bool {
    let index = skip_blanks(text, index);
    match text.get(index) {
        Some(&byte) if is_ident_start(byte) => {
            let end = word_end(text, index);
            !is_reserved(&text[index..end])
        }
        _ => false,
    }
}

/// `<const>` or `<close>`, possibly spaced, ending at the returned index.
fn attribute_at(text: &[u8], start: usize) -> Option<(&'static str, usize)> {
    let index = skip_blanks(text, start + 1);
    let rest = text.get(index..)?;
    let (token, end) = if rest.starts_with(b"const") {
        ("<const>", index + 5)
    } else if rest.starts_with(b"close") {
        ("<close>", index + 5)
    } else {
        return None;
    };
    if is_ident_continue(text.get(end)) {
        return None;
    }
    let end = skip_blanks(text, end);
    (text.get(end) == Some(&b'>')).then_some((token, end + 1))
}

/// The `[`-bracket opening at `start`, as `(body_start, level)`.
fn long_bracket(text: &[u8], start: usize) -> Option<(usize, usize)> {
    if text.get(start) != Some(&b'[') {
        return None;
    }
    let mut index = start + 1;
    let mut level = 0;
    while text.get(index) == Some(&b'=') {
        level += 1;
        index += 1;
    }
    (text.get(index) == Some(&b'[')).then_some((index + 1, level))
}

/// Advances past the `]=…=]` closing bracket of a long bracket, if any.
fn skip_long(text: &[u8], mut index: usize, level: usize) -> usize {
    while index < text.len() {
        if text[index] == b']' {
            let mut probe = index + 1;
            let mut seen = 0;
            while seen < level && text.get(probe) == Some(&b'=') {
                seen += 1;
                probe += 1;
            }
            if seen == level && text.get(probe) == Some(&b']') {
                return probe + 1;
            }
        }
        index += 1;
    }
    text.len()
}

/// Advances past a short string, honouring backslash escapes.
fn skip_short_string(text: &[u8], start: usize) -> usize {
    let quote = text[start];
    let mut index = start + 1;
    while index < text.len() {
        match text[index] {
            b'\\' => {
                index += 1;
                if text.get(index) == Some(&b'\r') && text.get(index + 1) == Some(&b'\n') {
                    index += 1;
                }
                index += 1;
            }
            byte if byte == quote => return index + 1,
            // Unterminated on this line; the parser reports it.
            b'\n' | b'\r' => return index,
            _ => index += 1,
        }
    }
    index
}

/// Advances to the end of the line.
fn skip_line(text: &[u8], mut index: usize) -> usize {
    while index < text.len() && text[index] != b'\n' && text[index] != b'\r' {
        index += 1;
    }
    index
}

fn skip_blanks(text: &[u8], mut index: usize) -> usize {
    while matches!(text.get(index), Some(byte) if *byte == b' ' || *byte == b'\t') {
        index += 1;
    }
    index
}

fn skip_whitespace(text: &[u8], mut index: usize) -> usize {
    while text
        .get(index)
        .is_some_and(|byte| byte.is_ascii_whitespace())
    {
        index += 1;
    }
    index
}

fn word_end(text: &[u8], start: usize) -> usize {
    let mut index = start;
    while index < text.len() && is_ident_continue(Some(&text[index])) {
        index += 1;
    }
    index
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_ident_continue(byte: Option<&u8>) -> bool {
    matches!(byte, Some(&byte) if is_ident_start(byte) || byte.is_ascii_digit())
}

/// Reserved words across the five releases. `global` is deliberately absent: it
/// is an ordinary name unless a declaration follows, which
/// [`global_declaration_at`] checks separately.
fn is_reserved(word: &[u8]) -> bool {
    matches!(
        word,
        b"and"
            | b"break"
            | b"do"
            | b"else"
            | b"elseif"
            | b"end"
            | b"false"
            | b"for"
            | b"function"
            | b"goto"
            | b"if"
            | b"in"
            | b"local"
            | b"nil"
            | b"not"
            | b"or"
            | b"repeat"
            | b"return"
            | b"then"
            | b"true"
            | b"until"
            | b"while"
    )
}

#[cfg(test)]
mod tests {
    use super::scan;
    use lua_host::Version;

    #[test]
    fn ignores_integer_division_inside_a_long_string() {
        // `lua/wx/debug_agent.lua` carries this exact idiom in an ffi.cdef block.
        let source =
            b"local ffi = require(\"ffi\")\nffi.cdef[[\n    // Winsock types\n]]\nreturn 1\n";
        let features = scan(source);
        assert_eq!(features.floor, Version::Lua51);
        assert_eq!(features.ceiling, Version::Lua55);
    }

    #[test]
    fn ignores_calls_inside_strings_and_comments() {
        let features = scan(b"-- unpack(list)\nlocal s = 'loadstring(x)'\nreturn s\n");
        assert_eq!(features.ceiling, Version::Lua55);
    }

    #[test]
    fn detects_integer_division_and_bitshift() {
        assert_eq!(
            scan(b"local n = 7 // 2\nlocal m = 1 << 3\n").floor,
            Version::Lua53
        );
    }

    #[test]
    fn treats_inequality_as_portable() {
        let features = scan(b"if a ~= b then return 1 end\n");
        assert_eq!(features.floor, Version::Lua51);
        assert_eq!(features.ceiling, Version::Lua55);
    }

    #[test]
    fn detects_attributes() {
        assert_eq!(scan(b"local limit <const> = 10\n").floor, Version::Lua54);
        assert_eq!(
            scan(b"local f <close> = io.open('x')\n").floor,
            Version::Lua54
        );
    }

    #[test]
    fn does_not_read_a_comparison_as_an_attribute() {
        assert_eq!(
            scan(b"if x < constant then return 1 end\n").floor,
            Version::Lua51
        );
    }

    #[test]
    fn detects_a_global_declaration() {
        assert_eq!(scan(b"global counter = 0\n").floor, Version::Lua55);
        assert_eq!(scan(b"global * = 0\n").floor, Version::Lua55);
        assert_eq!(
            scan(b"global function helper() return 1 end\n").floor,
            Version::Lua55
        );
    }

    #[test]
    fn does_not_read_a_variable_named_global_as_a_declaration() {
        for source in [
            &b"if global and x then return 1 end\n"[..],
            b"local y = global\n",
            b"print(global)\n",
            b"t.global = 1\n",
        ] {
            assert_eq!(scan(source).floor, Version::Lua51);
        }
    }

    #[test]
    fn detects_a_named_vararg_parameter() {
        assert_eq!(
            scan(b"local function f(... rest)\n return rest\nend\n").floor,
            Version::Lua55
        );
    }

    #[test]
    fn does_not_read_a_vararg_expression_as_a_parameter() {
        assert_eq!(
            scan(b"local function f(...)\n return ... and true\nend\n").floor,
            Version::Lua51
        );
    }

    #[test]
    fn caps_on_a_removed_library_call_but_not_on_a_field_of_the_same_name() {
        assert_eq!(scan(b"local a = unpack(t)\n").ceiling, Version::Lua51);
        assert_eq!(
            scan(b"local a = string.unpack(t)\n").ceiling,
            Version::Lua55
        );
        assert_eq!(scan(b"local a = table.getn(t)\n").ceiling, Version::Lua51);
        assert_eq!(scan(b"local a = table.unpack(t)\n").ceiling, Version::Lua55);
        assert_eq!(scan(b"local a = module('x')\n").ceiling, Version::Lua51);
    }

    #[test]
    fn caps_bit32_at_5_2() {
        // bit32 arrived in 5.2 and left in 5.3; only 5.2 can run it.
        assert_eq!(scan(b"local a = bit32.band(x)\n").ceiling, Version::Lua52);
    }

    #[test]
    fn labels_and_goto_raise_the_floor_to_5_2() {
        assert_eq!(scan(b"::top::\n").floor, Version::Lua52);
        assert_eq!(scan(b"goto top\n").floor, Version::Lua52);
    }

    #[test]
    fn a_field_named_goto_is_not_a_floor_raising_statement() {
        // `t.goto` is legal on 5.1 and a syntax error above it, so the probe
        // narrows to 5.1 on its own; raising the floor here would be backwards.
        assert_eq!(scan(b"local f = t.goto\n").floor, Version::Lua51);
    }
}
