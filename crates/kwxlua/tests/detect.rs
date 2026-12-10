//! On-the-fly ABI selection: every fixture from the plan, plus the real
//! `lua/wx/debug_agent.lua` idiom.
//!
//! These exercise the public detection surface directly. When all five releases
//! are compiled in, stage 4 probes newest-first, so a fixture whose syntax only
//! raises the *floor* is expected to land on 5.5 — what matters there is that the
//! older releases genuinely reject it. Only a ceiling (`max-lex`) or a header
//! byte can pull the choice below the newest release, and those are the cases the
//! plan calls out as first-class.

use kwxlua::detect::{self, DetectError, Signal};
use kwxlua::versions;
use lua_host::{Runtime, Version};

/// A Lua source fixture, named for its own use.
fn source(name: &str) -> Vec<u8> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/");
    std::fs::read(format!("{path}{name}")).unwrap_or_else(|error| panic!("{name}: {error}"))
}

/// A chunk produced by this tree's `luac<NN>` for `return 1`.
fn chunk(version: u8) -> Vec<u8> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/");
    std::fs::read(format!("{path}chunk-5.{version}.luac"))
        .unwrap_or_else(|error| panic!("chunk-5.{version}: {error}"))
}

/// The real debug agent, three levels above this crate.
fn debug_agent() -> Vec<u8> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../lua/wx/debug_agent.lua");
    std::fs::read(path).expect("lua/wx/debug_agent.lua is part of the tree")
}

fn selected(name: &str) -> detect::Detection {
    detect::select(&source(name), name).unwrap_or_else(|error| panic!("{name}: {error}"))
}

#[test]
fn a_51_chunk_selects_51_by_its_header() {
    let detection = detect::select(&chunk(1), "chunk").expect("detected");
    assert_eq!(detection.version, Version::Lua51);
    assert_eq!(detection.signal, Signal::Header);
    if Runtime::select(Version::Lua51).is_some() {
        assert_eq!(
            versions::resolve(&detection)
                .expect("5.1 is linked")
                .version(),
            Version::Lua51
        );
    }
}

#[test]
fn a_52_chunk_selects_52_by_its_header() {
    let detection = detect::select(&chunk(2), "chunk").expect("detected");
    assert_eq!(detection.version, Version::Lua52);
    assert_eq!(detection.signal, Signal::Header);
}

#[test]
fn a_53_chunk_selects_53_by_its_header() {
    let detection = detect::select(&chunk(3), "chunk").expect("detected");
    assert_eq!(detection.version, Version::Lua53);
    assert_eq!(detection.signal, Signal::Header);
}

#[test]
fn a_54_chunk_selects_54_by_its_header() {
    let detection = detect::select(&chunk(4), "chunk").expect("detected");
    assert_eq!(detection.version, Version::Lua54);
    assert_eq!(detection.signal, Signal::Header);
}

#[test]
fn a_55_chunk_selects_55_by_its_header() {
    let detection = detect::select(&chunk(5), "chunk").expect("detected");
    assert_eq!(detection.version, Version::Lua55);
    assert_eq!(detection.signal, Signal::Header);
}

#[test]
fn a_51_chunk_is_never_handed_to_55() {
    let bytes = chunk(1);
    // The header is authoritative, so no probe runs; and a probe would fail
    // anyway, which is exactly why the header must win.
    assert_eq!(
        detect::select(&bytes, "chunk").expect("detected").version,
        Version::Lua51
    );
    if Runtime::select(Version::Lua55).is_some() {
        assert!(
            detect::parses(Version::Lua55, &bytes, "chunk").is_err(),
            "Lua 5.5 must reject a 5.1 chunk"
        );
    }
}

#[test]
fn an_unrecognised_version_byte_is_reported_by_the_header() {
    let mut bytes = chunk(3);
    bytes[4] = 0x50;
    match detect::select(&bytes, "chunk") {
        Err(DetectError::UnknownBytecodeVersion(byte)) => assert_eq!(byte, 0x50),
        other => panic!("expected an unknown-version error, got {other:?}"),
    }
}

#[test]
fn unpack_caps_the_choice_at_51() {
    let detection = selected("unpack_5_1.lua");
    assert_eq!(detection.version, Version::Lua51);
    assert_eq!(detection.signal, Signal::MaxLex);
    assert!(
        detection.detail.contains("unpack("),
        "the detail must name the token: {}",
        detection.detail
    );
}

#[test]
fn loadstring_and_setfenv_cap_the_choice_at_51() {
    let detection = selected("loadstring_setfenv_5_1.lua");
    assert_eq!(detection.version, Version::Lua51);
    assert_eq!(detection.signal, Signal::MaxLex);
}

#[test]
fn the_debug_agent_idiom_lands_on_51() {
    // A verbatim reproduction of lua/wx/debug_agent.lua:702-711.
    let detection = selected("debug_agent_idiom.lua");
    assert_eq!(
        detection.version,
        Version::Lua51,
        "the loadstring/setfenv idiom must select 5.1, not 5.5"
    );
    assert_eq!(detection.signal, Signal::MaxLex);
}

#[test]
fn the_real_debug_agent_lands_on_51() {
    // The real-world fixture: 1109 lines, `//` inside ffi.cdef long strings,
    // `~=` inequalities and the loadstring/setfenv idiom.
    let detection = detect::select(&debug_agent(), "debug_agent.lua").expect("detected");
    assert_eq!(
        detection.version,
        Version::Lua51,
        "lua/wx/debug_agent.lua must select 5.1"
    );
    assert_eq!(detection.signal, Signal::MaxLex);
}

#[test]
fn an_unpack_script_parses_on_55_but_must_not_run_there() {
    // The whole reason for stage 3: `unpack` is an identifier on 5.5, so the
    // parse probe alone would have chosen 5.5 and failed at call time.
    let bytes = source("unpack_5_1.lua");
    if Runtime::select(Version::Lua55).is_some() {
        assert!(
            detect::parses(Version::Lua55, &bytes, "unpack_5_1.lua").is_ok(),
            "`unpack` parses everywhere, which is why the lexer must cap first"
        );
    }
    assert_eq!(selected("unpack_5_1.lua").version, Version::Lua51);
}

#[test]
fn goto_is_rejected_by_51_and_accepted_by_52() {
    let bytes = source("goto_5_2.lua");
    if Runtime::select(Version::Lua51).is_some() {
        assert!(detect::parses(Version::Lua51, &bytes, "goto_5_2.lua").is_err());
    }
    if Runtime::select(Version::Lua52).is_some() {
        assert!(detect::parses(Version::Lua52, &bytes, "goto_5_2.lua").is_ok());
    }
    // Newest-first probing keeps it on the newest release that accepts it.
    assert!(selected("goto_5_2.lua").version >= Version::Lua52);
}

#[test]
fn bitwise_operators_are_rejected_below_53() {
    let bytes = source("bitwise_5_3.lua");
    if Runtime::select(Version::Lua52).is_some() {
        assert!(detect::parses(Version::Lua52, &bytes, "bitwise_5_3.lua").is_err());
    }
    if Runtime::select(Version::Lua53).is_some() {
        assert!(detect::parses(Version::Lua53, &bytes, "bitwise_5_3.lua").is_ok());
    }
    assert!(selected("bitwise_5_3.lua").version >= Version::Lua53);
}

#[test]
fn a_const_attribute_is_rejected_below_54() {
    let bytes = source("const_5_4.lua");
    if Runtime::select(Version::Lua53).is_some() {
        assert!(detect::parses(Version::Lua53, &bytes, "const_5_4.lua").is_err());
    }
    if Runtime::select(Version::Lua54).is_some() {
        assert!(detect::parses(Version::Lua54, &bytes, "const_5_4.lua").is_ok());
    }
    assert_eq!(selected("const_5_4.lua").version, Version::Lua55);
}

#[test]
fn a_global_declaration_is_rejected_below_55() {
    let bytes = source("global_5_5.lua");
    if Runtime::select(Version::Lua54).is_some() {
        assert!(detect::parses(Version::Lua54, &bytes, "global_5_5.lua").is_err());
    }
    let detection = detect::select(&bytes, "global_5_5.lua").expect("detected");
    assert_eq!(detection.version, Version::Lua55);
    assert_eq!(detection.signal, Signal::MinLex);
}

#[test]
fn a_floor_above_the_ceiling_names_both_tokens() {
    match detect::select(&source("conflict.lua"), "conflict.lua") {
        Err(DetectError::Conflict {
            minimum,
            minimum_token,
            maximum,
            maximum_token,
        }) => {
            assert!(minimum > maximum);
            assert_eq!(minimum_token, "//");
            assert_eq!(maximum_token, "unpack(");
            let message = DetectError::Conflict {
                minimum,
                minimum_token,
                maximum,
                maximum_token,
            }
            .to_string();
            assert!(message.contains("//"), "{message}");
            assert!(message.contains("unpack("), "{message}");
        }
        other => panic!("expected a floor/ceiling conflict, got {other:?}"),
    }
}

#[test]
fn a_script_with_no_version_feature_uses_the_newest_release() {
    let detection = detect::select(b"return 1\n", "trivial.lua").expect("detected");
    assert_eq!(
        detection.version,
        *Runtime::available().last().expect("non-empty")
    );
    assert_eq!(detection.signal, Signal::ParseProbe);
}

#[test]
fn bit32_caps_the_choice_at_52() {
    // The plan's absence list names `bit32` as part of the max-lex rule, but
    // the library is present in 5.2 and absent elsewhere; capping at 5.1 would
    // hand the script to the one release that cannot run it.
    let detection = selected("bit32_5_2.lua");
    assert_eq!(detection.version, Version::Lua52);
    assert_eq!(detection.signal, Signal::MaxLex);
    assert!(detection.detail.contains("bit32."), "{}", detection.detail);
}

#[test]
fn a_byte_order_mark_and_shebang_do_not_confuse_detection() {
    let bytes = b"\xEF\xBB\xBF#!/usr/bin/env kwxlua\nlocal a = unpack({1})\nreturn a\n";
    let detection = detect::select(bytes, "script.lua").expect("detected");
    assert_eq!(detection.version, Version::Lua51);
}

#[test]
fn resolve_returns_the_detected_release() {
    let detection = detect::Detection {
        version: Version::Lua51,
        signal: Signal::MaxLex,
        detail: String::from("capped at Lua 5.1 by `unpack(`"),
    };
    assert!(!versions::compiled_in().is_empty());
    // `versions::resolve` only succeeds for a release the archive contains; the
    // error path names the ones it does contain.
    match versions::resolve(&detection) {
        Ok(runtime) => assert_eq!(runtime.version(), Version::Lua51),
        Err(message) => {
            assert!(!versions::is_compiled_in(Version::Lua51));
            assert!(message.contains(&versions::compiled_in()), "{message}");
        }
    }
}
