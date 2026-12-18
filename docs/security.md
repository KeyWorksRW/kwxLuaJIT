# Security posture of kwxLua

This document states what this architecture does and does not guarantee. It cites
measured results; it does not assert safety. Every number below was produced by the
commands it names, on 2026-12-10, against the tree in this repository.

## The one statement that matters

**Lua 5.1–5.5 remain unmodified upstream C.** Five release trees
(`external/lua/lua-5.1.5 … lua-5.5.1`) are vendored byte-for-byte from
`https://www.lua.org/ftp/`, compiled with the symbol rename that lets all five live
in one executable, and linked in unchanged. **No memory-safety claim is made for
the interpreter.** A parser bug, a collector bug or a stack overflow in
`lparser.c`/`lgc.c`/`ldo.c` is the same class of defect it would be in any other
build of Lua, and it can terminate the process. Upstream publishes what it knows at
`https://www.lua.org/bugs.html`; those reports apply here unchanged.

The Rust code in this repository is not a reimplementation of the interpreter. The
plan's non-goal (`.private/Luajit_port_plan.md`, "Non-Goals") explains why
transcribing `lapi.c`/`lvm.c`/`lgc.c` behind rustc would not remove the risk: the
collector walks a cyclic `GCObject` graph through a tagged-union `TValue`, error
propagation is `longjmp` across frames holding raw `StkId` pointers, and the C API
hands out interior pointers into a reallocating stack.

## The three boundaries this architecture does control

All three are Rust and all three are tested by this phase. A defect in any of them
is attributable to this project rather than to upstream.

| boundary | code | what is enforced |
|---|---|---|
| the `ffi` bridge | `crates/kwx-ffi` | a malformed or out-of-bounds request raises a catchable Lua error; per-state resource caps |
| the host | `crates/lua-host`, `crates/kwxlua` | one `lua_State` per runtime, explicit teardown order, no runtime library loading |
| the loader path | `crates/kwxlua/src/main.rs` (`load_file`/`load_buffer`) | untrusted source reaches one entry point, which is fuzzed |

### 1. The `ffi` bridge

`crates/kwx-ffi/tests/malformed.rs` asserts that each of the following is a
catchable Lua error and **never** a process abort. Every case runs against all five
compiled-in ABIs in one `cargo test` invocation.

| input | rejection |
|---|---|
| a ctype string the parser cannot resolve (`'not_a_real_c_type_t'`) | `expected a C type name` |
| a type string with trailing tokens (`'int[1] trailing'`) | `trailing tokens after C type` |
| an unbound array with no length (`'char[?]'`) | `unbound array type needs a length initializer` |
| a non-string, non-ctype argument (`ffi.new(42)`) | `expected a ctype or a C type string` |
| `ffi.string` past a cdata's declared size (`ffi.string(char[4], 5)`) | `exceeds the 4 bytes this cdata declares` |
| an unbounded `ffi.string` on an array | clamps at the declared extent, never reads past it |
| `ffi.fill` past a cdata's declared size | `exceeds the 4 bytes this cdata declares` |
| `ffi.string` on a number or a NULL pointer | `expected a cdata` |
| a trampoline invoked after `release` | `callback invoked after release()`; the module stays usable afterwards |

A struct cdata is a buffer with a declared size, so `ffi.string`/`ffi.fill` read it
exactly as LuaJIT does — the malformed suite asserts that too rather than
rejecting it.

Resource limits live in `crates/kwx-ffi/src/limits.rs` and default to 64 MiB per
allocation, 512 live callback slots and 64 loaded libraries. An unbounded
`ffi.new` is a denial-of-service primitive, so the default is capped and the opt-in
is explicit: `ffi.limits{ max_allocation = 268435456 }` names one field, an
unknown or misspelt field is an error, and removing a cap requires the literal
string `"unlimited"` — a computed zero raises instead of silently disabling the
check. `ffi.limits()` reports the current caps. LuaJIT has no such entry, so no
existing program reaches it by accident.

What this buys: a script cannot drive the process into swap with one `ffi.new`,
cannot exhaust the static trampoline pool, and cannot walk off a cdata it owns.
What it does **not** buy: a raw pointer read (`ffi.string(p, n)` on a pointer that
did not come from this module) is still the caller's contract, exactly as in
LuaJIT. The bridge cannot know the size of memory it did not allocate.

### 2. The host

`crates/lua-host` keeps `unsafe` in `src/raw.rs`, one state is owned by one
`LuaState` and closed by its `Drop`, and nothing is resolved at run time through
`dlopen`/`LoadLibraryW`: the five ABIs are a link-time table. `ffi.load` is the one
deliberate dynamic-library path, and it is capped and counted.

`crates/kwxlua` preserves the four-step teardown order from `src/main.cpp`
(debug agent, event handlers, `kwxApp_Shutdown`, `lua_close`); reordering makes
`wxClosure::~wxClosure()` call a freed FFI callback.

### 3. The loader path

The parser is the largest C surface reachable from untrusted input, so it is fuzzed
through the one entry point this project controls. `tools/fuzz-lexer.ps1` takes
every `*.lua` under `wx/` and `lua/` (1,064 files), truncates each at a seeded
offset and flips one seeded bit, and feeds both to `load(reader)` — not
`loadstring`, which does not exist on 5.2+.

## Measured results

### The `ffi` malformed suite

```
cargo test -p kwx-ffi --target x86_64-pc-windows-gnullvm
```

15 unit tests, `tests/compat.rs` (the Phase 5 matrix) and `tests/malformed.rs` all
pass. `tests/malformed.rs` reports one test; that test drives every case in the
table above against all five compiled-in ABIs, so a pass means each case was
rejected cleanly five times. `cargo clippy -p kwx-ffi --all-targets` and
`cargo fmt -p kwx-ffi -- --check` are clean.

### The upstream test suites

Fetched and checksum-verified by `tools/fetch-lua-tests.ps1` (the five digests in
the plan; 5.2.2 and 5.3.4 stand in for 5.2.4 and 5.3.6, which have no released
suite). Run by `tools/run-lua-tests.ps1` in `_U=true` basic mode:

```
<host> --lua <ver> -e "_U=true" all.lua
```

Host: `target/x86_64-pc-windows-gnullvm/debug/kwxlua.exe`. Verdict for that run:

```
5.1  FAIL   lua5.1-tests: exit 1: Error: Unknown option: -l
5.2  PASS   lua-5.2.2-tests [closest released suite]: final OK, exit 0
5.3  FAIL   lua-5.3.4-tests: exit 1 after gc.lua: gc.lua:191: assertion failed!
5.4  FAIL   lua-5.4.9-tests: exit -1073741571 after cstack.lua: has overflowed its stack
5.5  FAIL   lua-5.5.1-tests: exit -1073741571 after cstack.lua: has overflowed its stack
```

One of five reaches `final OK`. That is the honest baseline, and the four
deviations are enumerated below with their cause. **None of them is caused by the
Phase 10 change**: the Lua test suites never call `ffi`, and this phase changes no
interpreter source. Where `all.lua` cannot complete, each file it names was also
run on its own in portable mode (`-e "_soft=true; _port=true; _nomsg=true"`, the
state `all.lua` itself sets under `_U`):

| version | files run | pass | fail | failing file(s) |
|---|---|---|---|---|
| 5.1 | 22 | 19 | 3 | `files.lua`, `gc.lua`, `main.lua` |
| 5.2 | 22 | 20 | 2 | `files.lua` (`_noposix` guard), `strings.lua` (`_no32` guard) — both skipped under `_U` |
| 5.3 | 24 | 23 | 1 | `gc.lua` |
| 5.4 | 27 | 26 | 1 | `cstack.lua` |
| 5.5 | 28 | 26 | 2 | `cstack.lua`, `files.lua` |

The 5.2 standalone failures are the reason `all.lua` is the reported verdict: that
suite sets `_no32 = true` under `_U`, which is exactly what `strings.lua:99` needs,
and its popen block is guarded by `_noposix`, which `all.lua` also sets. Run
standalone those two guards are unset, so the POSIX-command and 32-bit cases run
and fail; run as `all.lua` does, 5.2 reaches `final OK`.

The 5.1 failures:

* `main.lua:42` — the suite runs `kwxlua` as a shell child with `-l` options
  (`RUN("lua -l %s -l%s -lstring -l io …")`). The Rust host does not implement
  `-l`; `src/main.cpp` did. This is a host CLI parity gap, not an interpreter
  defect, and it makes the 5.1 `all.lua` driver unusable regardless of anything
  else.
* `gc.lua` — exceeds the timeout. The test waits for `gcinfo()` to fall below
  1000 KB, which cannot happen: the embedded `package.preload` table (2,124
  modules) puts the heap at 29,467 KB immediately after `open_libs` and 19,309 KB
  after a full `collectgarbage()` (both measured with `collectgarbage('count')`).
  The 1000 KB threshold is an assumption about a bare interpreter.
* `files.lua:59` — `os.rename` of a file under `%TEMP%` returns
  `Permission denied` under the default Windows ACLs.

The 5.3, 5.4, 5.5 failures:

* `5.3 gc.lua:191` — `assert(dosteps(20000) == 1)`; measured `3`. The number of
  incremental steps needed for one full cycle depends on how much heap must be
  swept, and the same ~20 MB baseline heap makes one step insufficient. 5.4 and
  5.5 use a different (generational) collector and pass the same test.
* `5.4/5.5 cstack.lua` — a genuine C-stack overflow. The test deliberately drives
  recursion until `LUAI_MAXCCALLS` trips; the debug-build frames exhaust the
  image's 1 MiB stack reserve first (measured `SizeOfStackReserve: 1048576` with
  `llvm-readobj --file-headers`). Two fixes exist, both build configuration and
  both outside this phase: raise the reserve (`/STACK:`) or lower
  `LUAI_MAXCCALLS` in the vendored build. Neither is applied here, so the
  deviation stands.
* `5.5 files.lua:467` — `cannot open file '/dev/null'`; the test hard-codes a
  POSIX path.

### The fuzzer

```
pwsh -NoProfile -ExecutionPolicy Bypass -File tools/fuzz-lexer.ps1
```

Seed `20261209`, corpus bounded to the first 120 of 1,064 files (the script's
default `-Limit 120`), two mutations each, five ABIs:

```
PASS   seed=20261209: 120 files (first 120 of 1064) x 2 mutations x 5 release(s)
       = 1200 payloads; 460 parsed, 740 clean errors, 0 crashes, 0 hangs
```

A payload that crashes, hangs or aborts fails the run; no such payload occurred.
`460 parsed` is expected — a bit flip inside a comment or string still parses. The
same harness at `-Limit 12` (120 payloads; 44 parsed, 76 clean errors) and at
`-Limit 1` produced the same shape, so the clean result is not a property of one
lucky sample.

## Pending items (a documented gap, not a pass)

1. **5.1 suite cannot complete**: `main.lua` needs `-l`, which the Rust host does
   not implement. Owner: `crates/kwxlua` command line (Phase 4 parity gap).
2. **5.1 `gc.lua` and 5.3 `gc.lua:191`**: both assert thresholds that assume a
   small baseline heap; the embedded module table makes it ~19 MB. Owner: a test
   harness that can run the suite against a bare interpreter, or a documented
   threshold note. Not a code defect.
3. **5.4/5.5 `cstack.lua`**: C-stack overflow at debug-build frame sizes with a
   1 MiB reserve. Owner: build configuration (`/STACK:` or `LUAI_MAXCCALLS`).
4. **5.1 `files.lua`, 5.5 `files.lua`**: Windows ACL and `/dev/null` portability,
   not code defects.
5. **Fuzz corpus is bounded** to 120 of 1,064 files per run by the script default.
   A full-corpus run is supported (`-Limit 0`) but takes roughly nine times longer.
6. **Fuzzing covers parsing only**, not execution and not the `ffi` bridge. The
   bridge is covered by `tests/malformed.rs`; execution is covered by the sample
   matrix in `.private/luaport/conformance.md`, which is currently blocked on
   delta 1 there (the missing `kwx_stubs` module).
7. **The Release binary in `target/x86_64-pc-windows-gnullvm/release/` is stale**
   and does not run. `--lua 5.4 -v` prints the version table, but any `-e` chunk or
   script exits 5 with no output. The Release C side
   (`lib/Release/libkwxFFI.a`, dated 2026-12-06) predates the Debug build
   (2026-12-09), so this is a stale-build fact to be fixed by a Release rebuild, not
   a Rust defect. Everything above was measured with the Debug host, and no Release
   result is claimed.

## What is explicitly not claimed

* kwxLua is not more memory-safe than Lua or LuaJIT. The portable backend trades
  the JIT's performance for version range, not for interpreter safety.
* The Lua test suite is an oracle for the interpreter, which this project compiles
  but does not modify; it says nothing about the `ffi` bridge, which it never
  exercises.
* `ffi.string`/`ffi.fill` on a raw pointer are not bounds-checked. They cannot be:
  the bridge did not allocate that memory and does not know its extent.
* A crash inside upstream C is still a crash. The malformed `ffi` suite and the
  fuzzer establish that the boundaries this project owns reject bad input cleanly;
  they do not establish anything about the interpreter's own robustness beyond what
  the upstream suites show.
