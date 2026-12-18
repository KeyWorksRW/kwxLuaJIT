//! The `kwxlua` command-line host.
//!
//! Replaces `src/main.cpp`: the same options, the same `package.path`, the same
//! `arg` table, the same four-step teardown — but over in-process version
//! selection instead of a LuaJIT-only state. `--lua <version>` chooses one of the
//! compiled-in upstream releases explicitly; without it the script's own content
//! decides, through [`detect::select`].

mod app;
mod embedded;
mod paths;
mod shutdown;

use std::ffi::CString;

use kwxlua::{detect, version, versions};
use lua_host::{LuaState, Runtime, Status, Version};

/// `--debug` without a port selects this one, as `src/main.cpp:226` did.
const DEFAULT_DEBUG_PORT: u16 = 19820;

fn main() {
    // `run` owns the `LuaState`; it drops (and calls `lua_close`) before `run`
    // returns, so `process::exit` here cannot skip the teardown. Exiting with the
    // full `int` preserves what `kwxApp_MainLoop()` returned, as the C++ host's
    // `return result;` did.
    std::process::exit(run());
}

/// The parsed command line, mirroring `g_cmdline` in `src/main.cpp`.
struct CommandLine {
    /// `argv[0]`, used in the usage text.
    program: String,
    /// Every argument, for the `arg` table and for `kwxApp_Initialize`.
    args: Vec<String>,
    /// `-e chunk`.
    execute_chunk: Option<String>,
    /// The script path, if one was named.
    script_file: Option<String>,
    /// `argv` index of the script; 0 when there is none.
    script_arg_index: usize,
    show_version: bool,
    show_help: bool,
    /// 0 when `--debug` was absent.
    debug_port: u16,
    /// The `--lua` override, if given.
    lua_version: Option<Version>,
    /// `--verbose`: report the signal that chose the ABI.
    verbose: bool,
}

/// Why [`parse`] rejected the command line.
#[derive(Debug)]
enum ParseError {
    /// The option needs an argument it did not get.
    MissingArgument(&'static str),
    /// A debug port that is not an integer in 1..=65535.
    InvalidPort(String),
    /// A `--lua` value that is not a known release.
    InvalidVersion(String),
    /// An option this build does not recognise.
    UnknownOption(String),
}

fn run() -> i32 {
    let args: Vec<String> = std::env::args_os()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    let program = args
        .first()
        .cloned()
        .unwrap_or_else(|| String::from("kwxlua"));

    let command_line = match parse(&args, program.clone()) {
        Ok(parsed) => parsed,
        Err(error) => {
            report_parse_error(&error);
            print_usage(&program);
            return 1;
        }
    };

    // -v and -h return before wxWidgets starts (src/main.cpp:251-262).
    if command_line.show_version {
        match selected_runtime(&command_line) {
            Ok(runtime) => version::print_version(runtime),
            Err(selection) => {
                eprintln!("Error: {selection}");
                return 1;
            }
        }
        return 0;
    }

    if command_line.show_help {
        print_usage(&command_line.program);
        return 0;
    }

    // Neither a chunk nor a script: usage and SUCCESS (src/main.cpp:264-269).
    if command_line.execute_chunk.is_none() && command_line.script_file.is_none() {
        print_usage(&command_line.program);
        return 0;
    }

    let argv = match c_arguments(&command_line.args) {
        Some(argv) => argv,
        None => {
            eprintln!("Error: an argument contains an interior NUL byte");
            return 1;
        }
    };

    // Choose the ABI before wxWidgets starts, so a script that no compiled
    // release can run is reported without creating a GUI application first.
    let runtime = match selected_runtime(&command_line) {
        Ok(runtime) => runtime,
        Err(selection) => {
            eprintln!("Error: {selection}");
            return 1;
        }
    };

    // Initialize wxWidgets via the kwxApp C interface (src/main.cpp:271-279).
    if app::initialize(&argv) == 0 {
        eprintln!("Error: Failed to initialize wxWidgets");
        return 1;
    }
    app::set_app_name("wxLuaJit");
    app::init_all_image_handlers();

    let Some(state) = LuaState::open(runtime) else {
        eprintln!("Error: Failed to create Lua state");
        app::shutdown();
        return 1;
    };

    state.open_libs();
    // `require("ffi")` must resolve before any user code runs, and before the
    // debug agent (which uses `ffi.load("ws2_32")`) is started.
    kwx_ffi::install(state.stack());
    // The embedded `wx/` and `lua/wx/` modules must be in `package.preload`
    // before any `require` runs, including the debug agent's below.
    embedded::install(&state);
    paths::setup_lua_paths(&state);

    // The debug agent must load before require("wx") so its hooks see all code
    // (src/main.cpp:293-315). A failure here is a warning, never an abort.
    if command_line.debug_port > 0 {
        start_debug_agent(&state, command_line.debug_port);
    }

    // The arg table, with src/main.cpp:318-328's exact index arithmetic: the
    // entry for argv[i] is stored at key `i - script_arg_index`, which is why the
    // script path itself lands at 0 and its arguments at 1..n.
    if command_line.script_file.is_some() && command_line.script_arg_index > 0 {
        state.create_table(
            (command_line.args.len() - command_line.script_arg_index) as i32,
            command_line.script_arg_index as i32,
        );
        for (index, argument) in command_line.args.iter().enumerate() {
            state.push_string(argument);
            state.raw_set_i(-2, index as i64 - command_line.script_arg_index as i64);
        }
        state.set_global("arg");
    }

    let mut status = Status::OK;

    if let Some(chunk) = &command_line.execute_chunk {
        status = run_chunk(&state, chunk, "=(command line)");
    }

    if status.is_ok() {
        if let Some(script) = &command_line.script_file {
            status = run_file(&state, script);
        }
    }

    let mut result = if status.is_ok() { 0 } else { 1 };

    // Run the event loop only if the script created a window (src/main.cpp:346-350).
    if status.is_ok() && !app::top_window().is_null() {
        result = app::main_loop();
    }

    // Steps 1-3 of the teardown. Step 4 (lua_close) is `state`'s `Drop`, which
    // runs when this function returns — after wxWidgets is gone.
    shutdown::run(&state, command_line.debug_port > 0);

    // The Lua state is closed by `state`'s `Drop` while it is still owned, so
    // release the `ffi` module's per-state bookkeeping at the same point.  Taking
    // the raw pointer first keeps the order explicit: the module forgets the
    // state, then the state closes.
    let raw_state = state.raw_state();
    kwx_ffi::forget_state(raw_state);

    result
}

/// The runtime to use: `--lua` when given, otherwise whatever the script needs.
///
/// Detection uses the script file, then an `-e` chunk, and falls back to the
/// highest compiled-in release only when there is no source to inspect — which
/// includes an unreadable script, whose load error `run_file` reports itself.
fn selected_runtime(command_line: &CommandLine) -> Result<&'static Runtime, String> {
    if let Some(version) = command_line.lua_version {
        if let Some(runtime) = Runtime::select(version) {
            return Ok(runtime);
        }
        return Err(format!(
            "Lua {version} is not compiled into this binary; available: {}",
            versions::compiled_in()
        ));
    }

    if let Some(detection) = detect_source(command_line)? {
        if command_line.verbose {
            eprintln!(
                "kwxlua: selected Lua {} by {}: {}",
                detection.version,
                detection.signal.as_str(),
                detection.detail
            );
        }
        return versions::resolve(&detection);
    }

    versions::highest().ok_or_else(|| String::from("no Lua ABI is compiled into this binary"))
}

/// Detects the release the script or `-e` chunk needs, if there is one.
fn detect_source(command_line: &CommandLine) -> Result<Option<detect::Detection>, String> {
    let (source, name) = match (&command_line.script_file, &command_line.execute_chunk) {
        (Some(path), _) => match std::fs::read(path) {
            Ok(bytes) => (bytes, path.clone()),
            Err(_) => return Ok(None),
        },
        (None, Some(chunk)) => (chunk.clone().into_bytes(), String::from("=(command line)")),
        (None, None) => return Ok(None),
    };

    match detect::select(&source, &name) {
        Ok(detection) => Ok(Some(detection)),
        Err(error) => Err(format!("{name}: {error}")),
    }
}

/// `luaL_loadbuffer(chunk); lua_pcall(0, LUA_MULTRET, 0)`, reporting errors the
/// way `src/main.cpp:66-85` did.
fn run_chunk(state: &LuaState, chunk: &str, name: &str) -> Status {
    let mut status = state.load_buffer(chunk.as_bytes(), name);
    if status.is_ok() {
        status = state.pcall(0, lua_host::MULTRET, 0);
    }
    report_error(state, status)
}

/// `luaL_loadfile(filename); lua_pcall(0, LUA_MULTRET, 0)`.
fn run_file(state: &LuaState, filename: &str) -> Status {
    let mut status = state.load_file(filename);
    if status.is_ok() {
        status = state.pcall(0, lua_host::MULTRET, 0);
    }
    report_error(state, status)
}

/// Prints the state's top value as `Error: …` and pops it, when `status` failed.
fn report_error(state: &LuaState, status: Status) -> Status {
    if !status.is_ok() {
        let message = state
            .to_string(-1)
            .unwrap_or_else(|| String::from("(unknown error)"));
        eprintln!("Error: {message}");
        state.pop(1);
    }
    status
}

/// `require('wx.debug_agent').start(port)`, loaded as `=debug_init`.
fn start_debug_agent(state: &LuaState, port: u16) {
    let chunk = format!("local agent = require('wx.debug_agent')\nagent.start({port})\n");
    let mut status = state.load_buffer(chunk.as_bytes(), "=debug_init");
    if status.is_ok() {
        status = state.pcall(0, 0, 0);
    }
    if !status.is_ok() {
        let message = state
            .to_string(-1)
            .unwrap_or_else(|| String::from("(unknown error)"));
        eprintln!("Warning: Debug agent failed to start: {message}");
        state.pop(1);
    }
}

/// `g_cmdline` construction, from `src/main.cpp:154-236`.
fn parse(args: &[String], program: String) -> Result<CommandLine, ParseError> {
    let mut command_line = CommandLine {
        program,
        args: args.to_vec(),
        execute_chunk: None,
        script_file: None,
        script_arg_index: 0,
        show_version: false,
        show_help: false,
        debug_port: 0,
        lua_version: None,
        verbose: false,
    };

    let mut index = 1;
    while index < args.len() {
        let argument = args[index].as_str();

        if !argument.starts_with('-') {
            command_line.script_file = Some(args[index].clone());
            command_line.script_arg_index = index;
            break;
        }

        match argument {
            "--" => {
                if index + 1 < args.len() {
                    command_line.script_file = Some(args[index + 1].clone());
                    command_line.script_arg_index = index + 1;
                }
                break;
            }
            "-v" => {
                command_line.show_version = true;
                return Ok(command_line);
            }
            "-h" | "--help" => {
                command_line.show_help = true;
                return Ok(command_line);
            }
            "-e" => {
                index += 1;
                let Some(chunk) = args.get(index) else {
                    return Err(ParseError::MissingArgument("-e"));
                };
                command_line.execute_chunk = Some(chunk.clone());
            }
            "--verbose" => {
                command_line.verbose = true;
            }
            "--lua" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(ParseError::MissingArgument("--lua"));
                };
                let Some(version) = Version::parse(value) else {
                    return Err(ParseError::InvalidVersion(value.clone()));
                };
                command_line.lua_version = Some(version);
            }
            "--debug" => {
                // Optional port: consumed only when the next token is not another
                // option (src/main.cpp:209-229).
                match args.get(index + 1) {
                    Some(next) if !next.starts_with('-') => {
                        index += 1;
                        command_line.debug_port = parse_port(next)?;
                    }
                    _ => command_line.debug_port = DEFAULT_DEBUG_PORT,
                }
            }
            other => return Err(ParseError::UnknownOption(other.to_string())),
        }

        index += 1;
    }

    Ok(command_line)
}

/// Validates the debug port the way `src/main.cpp:216-221` did with `strtol`:
/// optional surrounding whitespace, an optional leading `+`, then digits only up
/// to `endptr`, and the value must be in 1..=65535. A leading `-` never reaches
/// here — the caller only consumes a port token that does not start with `-`.
fn parse_port(text: &str) -> Result<u16, ParseError> {
    let trimmed = text.trim();
    let digits = trimmed.strip_prefix('+').unwrap_or(trimmed);
    let valid = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    if !valid {
        return Err(ParseError::InvalidPort(text.to_string()));
    }
    let port = digits
        .parse::<u32>()
        .map_err(|_| ParseError::InvalidPort(text.to_string()))?;
    if port == 0 || port > 65535 {
        return Err(ParseError::InvalidPort(text.to_string()));
    }
    Ok(port as u16)
}

fn report_parse_error(error: &ParseError) {
    match error {
        ParseError::MissingArgument(option) => {
            eprintln!("Error: {option} requires an argument");
        }
        ParseError::InvalidPort(value) => {
            eprintln!("Error: Invalid debug port: {value}");
        }
        ParseError::InvalidVersion(value) => {
            eprintln!("Error: Unknown Lua version: {value} (expected one of 5.1 5.2 5.3 5.4 5.5)");
        }
        ParseError::UnknownOption(option) => {
            eprintln!("Error: Unknown option: {option}");
        }
    }
}

/// `print_usage`, extended with the option this build added.
fn print_usage(program: &str) {
    let usage = format!(
        "kwxlua - Lua-wxWidgets scripting\n\
         Usage: {program} [options] [script [args]]\n\n\
         Options:\n\
         \x20 -e chunk          Execute string 'chunk'\n\
         \x20 -v                Show version information\n\
         \x20 --lua <version>   Force a Lua ABI (5.1 5.2 5.3 5.4 5.5; default: detect)\n\
         \x20 --verbose         Report which signal chose the ABI\n\
         \x20 --debug [port]    Enable debug agent (default port: {DEFAULT_DEBUG_PORT})\n\
         \x20 --                Stop handling options\n\n"
    );
    // The literal above cannot carry a trailing space after the backslash
    // continuations, so the option column is introduced explicitly.
    eprint!("{usage}");
}

/// NUL-terminated copies of every argument, for the C `main(argc, argv)` shape.
fn c_arguments(args: &[String]) -> Option<Vec<CString>> {
    args.iter()
        .map(|argument| CString::new(argument.as_bytes()).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{parse, ParseError, DEFAULT_DEBUG_PORT};
    use lua_host::Version;

    fn arguments(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn stops_option_handling_at_double_dash() {
        let args = arguments(&["kwxlua", "--", "script.lua", "extra"]);
        let parsed = parse(&args, args[0].clone()).expect("valid");
        assert_eq!(parsed.script_file.as_deref(), Some("script.lua"));
        assert_eq!(parsed.script_arg_index, 2);
    }

    #[test]
    fn debug_without_a_port_uses_the_default() {
        let args = arguments(&["kwxlua", "--debug", "-e", "print(1)"]);
        let parsed = parse(&args, args[0].clone()).expect("valid");
        assert_eq!(parsed.debug_port, DEFAULT_DEBUG_PORT);
        assert_eq!(parsed.execute_chunk.as_deref(), Some("print(1)"));
    }

    #[test]
    fn rejects_a_port_outside_the_valid_range() {
        for invalid in ["0", "65536", "abc", "12x"] {
            let args = arguments(&["kwxlua", "--debug", invalid]);
            match parse(&args, args[0].clone()) {
                Err(ParseError::InvalidPort(value)) => assert_eq!(value, invalid),
                _ => panic!("{invalid} should be rejected"),
            }
        }
    }

    #[test]
    fn accepts_a_leading_plus_like_strtol() {
        let args = arguments(&["kwxlua", "--debug", "+19820"]);
        let parsed = parse(&args, args[0].clone()).expect("valid");
        assert_eq!(parsed.debug_port, DEFAULT_DEBUG_PORT);
    }

    #[test]
    fn version_returns_before_later_options() {
        let args = arguments(&["kwxlua", "-v", "--bad"]);
        let parsed = parse(&args, args[0].clone()).expect("valid");
        assert!(parsed.show_version);
    }

    #[test]
    fn lua_option_selects_a_version() {
        let args = arguments(&["kwxlua", "--lua", "5.1", "script.lua"]);
        let parsed = parse(&args, args[0].clone()).expect("valid");
        assert_eq!(parsed.lua_version, Some(Version::Lua51));
        assert_eq!(parsed.script_file.as_deref(), Some("script.lua"));
    }
}
