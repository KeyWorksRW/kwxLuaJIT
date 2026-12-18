# kwxLuaJIT

Lua language bindings for [wxWidgets](https://www.wxwidgets.org/) via [kwxFFI](https://github.com/KeyWorksRW/kwxFFI), enabling cross-platform GUI applications that render with native controls on Windows, macOS, and Linux.

> **Repository name.** The project is no longer LuaJIT-only, so the repository is
> scheduled to be renamed. `.private/luaport/rename.md` lists every path in the tree
> that still embeds `kwxLuaJIT`. **Nothing has been renamed yet**, and the vendored
> `external/luaJIT/` tree — including its `COPYRIGHT` — is unmodified.

## ⚠️ Warning: Not Production Ready

**Do not use this Lua/wxWidgets interface in production.**

- The kwxFFI ABI interface is **not stable** and can change without warning.
- Very little testing has been done, and won't be until late Q2 of 2026.
- API surface may change as idioms are refined.

## Two backends, one executable

There are two Lua backends: the vendored **LuaJIT** tree, and the **five unmodified
upstream releases**. The CMake `kwxlua` target always links LuaJIT; `KWXLUA_LUA_IMPL`
selects which upstream releases are *also* compiled in, and every choice still yields
**one self-contained executable with no Lua DLL** (`CMakeLists.txt:40-50,261-277`):

| `KWXLUA_LUA_IMPL` | upstream releases compiled in | runtime |
|---|---|---|
| `luajit` | none — LuaJIT only | JIT; Lua 5.1 plus LuaJIT extensions; native `ffi` |
| `5.1` … `5.5` | exactly one (`external/lua/lua-5.x/`) | interpreter only; upstream C compiled unmodified |
| `all` **(default)** | all five (5.1.5, 5.2.4, 5.3.6, 5.4.9, 5.5.1) | as above; the script's own content picks one |

The Rust host `crates/kwxlua` is the binary that performs automatic version selection over
the compiled-in upstream ABIs; it replaces the CLI that still lives in `src/main.cpp` for
the CMake target.

### Five Lua ABIs in one executable

Every upstream release exports the same `lua_*` C symbols, so they cannot be linked
side by side under their own names. Each version is compiled with every defined global
renamed to `<tag>_<sym>` through a generated `rename.h` (`-include rename.h`), and each
exposes a version-neutral `kwxlua_rt_*` C shim. `crates/lua-host` links all five tables
and selects one at startup.

Measured in `.private/luaport/feasibility.md` (D1):

- **188 of 254** C-identifier global names in the 5.1 build also exist in 5.4 (74%),
  so renaming is mandatory, not optional.
- The five per-tag rename sets are 254 / 289 / 304 / 343 / 365 names; their union is
  **461** distinct `#define` lines across the five generated headers.
- The proof binary is **1,308,160 bytes** with **0 DLLs**: all five versions created
  and ran their own `lua_State` in one process and returned distinct results.
- `llvm-objcopy --prefix-symbols` is unsupported on COFF, so the rename must be a
  compile-time `#define`; COFF's `.refptr.*` symbols are filtered out because they are
  not valid C identifiers.

### Automatic version selection

`kwxlua file.lua` needs no version flag. `crates/kwxlua/src/detect.rs` chooses the ABI
in four steps and reports which signal decided under `--verbose`:

1. **`header`** — a precompiled chunk names its own release in its version byte.
2. **`min-lex`** — syntax only newer releases accept (`//`, `<<`, `>>`, `::label::`,
   `<const>`, `<close>`, 5.5 `global`) raises the floor.
3. **`max-lex`** — a reference to a 5.1-only runtime name (`unpack(`, `loadstring(`,
   `setfenv(`, `getfenv(`, `bit32.`, `table.getn(`, `module(`) lowers the ceiling,
   because those parse on every release and fail only when called.
4. **`parse-probe`** — parse-only probes between floor and ceiling, highest first; a
   probe never executes and always uses a throwaway state.

`--lua <5.1|5.2|5.3|5.4|5.5>` forces one ABI instead of detecting.

## The `ffi` module

`crates/kwx-ffi` is a **Rust reimplementation** of `require("ffi")`, not a shim over
LuaJIT. Its scope is the surface this repository's code actually uses, measured from
the tree (`.private/luaport/feasibility.md`, D3):

| user code | uses | generated `wx/` | uses |
|---|---|---|---|
| `ffi.new` | 146 | `ffi.cdef` | 983 |
| `ffi.cast` | 133 | `ffi.string` | 6 |
| `ffi.typeof` | 33 | `ffi.cast` | 5 |
| `ffi.string` | 7 | `ffi.C` | 5 |
| `ffi.sizeof` | 1 | `ffi.new` / `ffi.typeof` | 1 / 1 |
| `ffi.fill` | 2 | | |
| `ffi.C` | 2 | | |
| **real `ffi.cdef`** | **0** (both hits are comments) | | |

Hand-written `lua/wx/`: `cdef` 4, `new` 6, `cast` 3, `sizeof` 3, `C` 2, `load` 2,
`typeof` 1, `os` 1. `abi`, `metatype`, `istype`, `gc` and `offsetof` have **zero uses
anywhere** and are forward-compatibility stubs only.

Closure-to-C-function-pointer casting is load-bearing, not hypothetical: **22 sites in
10 sample files**.

Two conventions are deliberate (D3.3 and its substitution record), because upstream Lua
has no `__tonumber` and `userdata == nil` never reaches `__eq`:

- a null pointer is Lua **`nil`**, so `ptr == nil` is the test;
- an integer or handle is a plain Lua **number**, so `tonumber(ptr) == 0` keeps its
  meaning for **1,038 of 1,041** `tonumber(` sites in `wx/` (the only direction that
  actually appears there).

### Measured cost of the portable `ffi` bridge

Debug profile on `--lua 5.5`, wall-clock via `os.clock()`:

| operation | per call |
|---|---|
| `ffi.cast('intptr_t', i)` | ≈ 0.8 µs |
| `ffi.C.<export>()` (libffi prep + call) | ≈ 2.3 µs |

That is roughly **two orders of magnitude** slower per `ffi.C` call than LuaJIT's
native indirect call (tens of nanoseconds): the bridge builds a signature at run time
and routes through libffi instead of a compiled stub. The typed stubs generated for the
**19,011** kwxFFI exports are what remove that gap; the libffi path remains only for
libraries reached through `ffi.load(...)`.

### The measured trade-off

| quantity | LuaJIT backend | upstream backend | source |
|---|---|---|---|
| Lua versions | 5.1 + LuaJIT extensions | 5.1.5, 5.2.4, 5.3.6, 5.4.9, 5.5.1 | — |
| JIT | yes | no | — |
| `ffi.C` call cost | native indirect call (tens of ns) | ≈ 2.3 µs via libffi (≈ 0.8 µs for `ffi.cast`) | feasibility.md D3.3b |
| executable | one binary, no Lua DLL | one binary, no Lua DLL; the five ABIs need 461 distinct renamed globals across five `rename.h` files | feasibility.md D1.1/D1.3 |
| baseline binary | 26,947,072 bytes (`LuaJIT 2.1.0`) | proof binary 1,308,160 bytes for the five-ABI prototype | feasibility.md baseline |
| baseline `minimal.lua` | ~119 ms, ~29.7 MiB peak working set | **not yet measured** | feasibility.md baseline |

Two honest caveats. The ~119 ms / ~29.7 MiB figures are the **LuaJIT** baseline
(measured 119–153 ms and 29.6–29.7 MiB across runs); no end-to-end portable timing
exists yet because sample acceptance is blocked on the `kwx_stubs` bridge, and the
feasibility gate defers that comparison rather than waiving it. The 1,308,160-byte
figure is the five-ABI *prototype*, not a comparison of the two shipped builds.

## Binding trees

| backend | tree | shape |
|---|---|---|
| LuaJIT | `wx/` | `ffi.cdef` declarations; `require("ffi").C` resolves symbols |
| upstream 5.1–5.5 | `wx_capi/` | typed stubs (`require("kwx_stubs")`); no `ffi.cdef`, no run-time signature parsing |

`wx_capi/` is emitted by kwxgen's `lua_capi` backend. Both trees are embedded in the
Rust binary through `package.preload` and both are kept; `.private/luaport/deltas.md`
entry 9 records which one a `require` resolves to.

`kwxgen.config.json` keeps `"lang": "lua"` for `wx/` and records the portable tree in
its `lua_capi` entry (`out_path: ./wx_capi/`). Because kwxgen reads one `lang` per
config file, that entry documents the second target; regenerate it explicitly:

```sh
kwxgen generate     --lang lua_capi --out wx_capi
kwxgen generate-app --lang lua_capi --out wx_capi
```

Note: the installed `C:\rwCode\bin\kwxgen.exe` in this checkout predates the backend —
`kwxgen langs` lists `fortran go julia lua rust typescript` without `lua_capi`. Rebuild
`kwxFFI/kwxgen` Release before regenerating that tree.

## Status of the portable path

The binding tree, the runtime, the version detector and the `ffi` bridge are
implemented and tested. **End-to-end sample acceptance on the five upstream ABIs is
pending the `kwx_stubs` host bridge**, which must publish the generated typed stubs as
the `kwx_stubs` Lua table that `wx_capi/kwxffi_gen.lua` requires. Until it exists every
upstream ABI stops in `require("wx")` and no sample reaches its main loop
(`.private/luaport/deltas.md` entry 1; `.private/luaport/conformance.md`). The LuaJIT
column is unchanged and still runs.

## Security posture

**The interpreter is upstream C.** Lua 5.1–5.5 are vendored byte-for-byte and compiled
unmodified; **no memory-safety claim is made for them**. A parser, collector or stack
bug is the same class of defect it is in any other build and can terminate the process.
`docs/security.md` states this plainly and cites measurements rather than assertions.

The Rust code owns three boundaries, each tested: the `ffi` bridge (`crates/kwx-ffi`),
the host (`crates/lua-host`, `crates/kwxlua`), and the loader entry point. Measured in
`docs/security.md`:

- The upstream suites: **5.2 reaches `final OK`**; 5.1, 5.3, 5.4 and 5.5 have
documented deviations with cause (5.1 `-l` host gap and baseline-heap threshold
assumptions, 5.3 `gc.lua:191`, 5.4/5.5 `cstack.lua` at a 1 MiB stack reserve, Windows
path/ACL cases).
- The fuzzer: seed `20261209`, 1,200 payloads over 120 of 1,064 files — **0 crashes,
0 hangs**.
- The malformed `ffi` suite: 15 unit tests plus the compat and malformed suites pass,
with each rejection case driven against all five ABIs.
- Per-state caps: 64 MiB per allocation, 512 live callback slots, 64 loaded libraries.

**Not claimed:** that this is more memory-safe than LuaJIT or Lua. The portable backend
trades the JIT's performance for version range, not for interpreter safety.

## LuaJIT attribution

LuaJIT remains a first-class backend. `external/luaJIT/` is vendored upstream, built
unmodified (including `external/luaJIT/COPYRIGHT`), and `KWXLUA_LUA_IMPL=luajit` keeps
its behaviour unchanged. The planned rename separates this project's identity from
LuaJIT; it does not diminish LuaJIT, and no `lj_*` source or DynASM `.dasc` file is
transcribed or modified.

## Binding architecture

Both backends present the same two layers:

1. **Binding layer** (`wx/*_gen.lua` for LuaJIT, `wx_capi/*_gen.lua` for upstream) —
auto-generated by [kwxgen](https://github.com/KeyWorksRW/kwxgen), one file per
wxWidgets class.
2. **Wrapper layer** (`lua/wx/init.lua`) — the `wx` module: convenience constructors
with sensible defaults, Lua-friendly method overrides, runtime constants, and the event
callback bridge.

Users work with the `wx` module. The generated `*_gen.lua` files are available for
direct access when needed.

```
Lua code  →  wx module (lua/wx/)  →  *_gen.lua (ffi.cdef or typed stubs)  →  kwxFFI (C functions)  →  wxWidgets (C++)
```

## Quick Example

```lua
-- examples/hello.lua - Hello World wxWidgets application in Lua

local wx = require("wx")

-- Create application (wxApp is managed by the C++ launcher)
local app = wx.App()

-- Create main frame with standard system buttons
local frame = wx.Frame(nil, "kwxLuaJIT Demo", -1, -1, 800, 600,
                       wx.DEFAULT_FRAME_STYLE)

-- Status bar
frame:CreateStatusBar()
frame:SetStatusText("Welcome to kwxLuaJIT")

-- Panel holds all controls
local panel = wx.Panel(frame)

-- Vertical sizer for layout
local sizer = wx.BoxSizer(wx.VERTICAL)

local label  = wx.StaticText(panel, "Welcome to kwxLuaJIT!")
local button = wx.Button(panel, "Click Me")

-- Connect button click event to a Lua function
button:Connect(wx.EVT_BUTTON, function()
    wx.MessageBox("Hello from Lua!", "kwxLuaJIT")
end)

-- Add controls to sizer
sizer:Add(label,  0, wx.ALL, 10)
sizer:Add(button, 0, wx.ALL + wx.ALIGN_CENTER, 10)
panel:SetSizer(sizer)

frame:Show(true)
frame:Center()
app:MainLoop()
```

More examples are in the [`examples/`](examples/) directory.

## Module Structure

Metatable chaining mirrors the wxWidgets C++ class hierarchy. Every object carries a `_ptr` field (opaque `void*`) and inherits methods through the chain:

```
wxEvtHandler
└── wxWindow
    ├── wxTopLevelWindow
    │   ├── wxFrame
    │   └── wxDialog
    ├── wxPanel
    ├── wxButton
    ├── wxStaticText
    ├── wxTextCtrl
    ├── wxCheckBox
    ├── wxChoice
    ├── wxListBox
    └── wxComboBox

wxSizer
├── wxBoxSizer
├── wxFlexGridSizer
└── wxGridSizer
```

All objects are created through `wx.*` convenience constructors or the generated `*_gen.Create(...)` functions directly.

## Naming Conventions

| Entity | Convention | Example |
| --- | --- | --- |
| User-facing module | `wx` | `local wx = require("wx")` |
| Generated modules | `<classname>_gen` | `wxframe_gen`, `wxbutton_gen` |
| Convenience constructors | `wx.ClassName(...)` | `wx.Frame(...)`, `wx.Button(...)` |
| Methods | `PascalCase` | `:Show()`, `:Connect()`, `:SetSizer()` |
| Constants | `wx.CONSTANT_NAME` | `wx.EXPAND`, `wx.DEFAULT_FRAME_STYLE` |
| Event types | `wx.EVT_*` | `wx.EVT_BUTTON`, `wx.EVT_CLOSE_WINDOW` |
| Raw FFI exports | `expwx<NAME>`, `exp_wxEVT_*`, `expK_*` | `expwxID_ANY`, `exp_wxEVT_BUTTON`, `expK_BACK` |

## Event Handling

Events are connected with `:Connect()` (also aliased as `:Bind()`):

```lua
-- Connect a named or anonymous function
button:Connect(wx.EVT_BUTTON, function(evt)
    print("clicked")
end)

-- Disconnect by callback id
local cb_id = button:Connect(wx.EVT_BUTTON, handler)
button:Disconnect(cb_id)

-- Disconnect all handlers for an object
window:DisconnectAll()
```

Event types are resolved lazily — `wx.EVT_BUTTON` triggers a single FFI call on first access and is then cached as a plain integer.

Handlers receive the native `wxEvent*`. When a handler needs methods from a
concrete event class, wrap it with the generated non-owning constructor:

```lua
local wxcommandevent_gen = require("wxcommandevent_gen")
local checked = wxcommandevent_gen.FromPtr(evt):IsChecked()
```

`FromPtr()` produces a borrowed wrapper: wxWidgets owns the event, so `Delete()`
is a no-op and garbage collection never frees it. `FromPtr(ptr, true)` adopts an
owned pointer instead, which is how a factory result (for example
`wxbitmapbundle_gen.FromSVGFile(...)`) is released with `:Delete()`.

String-valued constants such as `wx.ART_MISSING_IMAGE` resolve to Lua strings,
so they pass straight to the generated statics:
`wxartprovider_gen.GetBitmap(wx.ART_MISSING_IMAGE, wx.ART_OTHER)`.

## Why Lua + wxWidgets?

Lua is widely used for scripting, configuration, and rapid prototyping, but native GUI options are scarce. This project pairs Lua with wxWidgets' native rendering: one self-contained executable, native look on every supported platform, no separate Lua or wxWidgets installation required. The LuaJIT backend keeps LuaJIT's zero-overhead `ffi` and its JIT; the upstream backend trades that speed for a much wider language range (5.1 through 5.5).

## Compilers & Toolchain

| Toolchain | Status |
|-----------|--------|
| MSVC `cl.exe` (Windows) | ✅ Primary |
| MinGW (Windows) | ✅ Supported |
| GCC (Linux / macOS) | 🔧 Planned |

LuaJIT is built automatically from source by CMake — no separate installation needed. The five upstream releases are compiled into the same executable as additional objects when `KWXLUA_LUA_IMPL` selects them. Missing upstream trees under `external/lua/` are downloaded and checksum-verified automatically at configure time by the portable `tools/fetch-lua-sources.cmake` script; pass `-DKWXLUA_FETCH_LUA_SOURCES=OFF` to disable this, or fetch manually with `cmake -P tools/fetch-lua-sources.cmake`.

## Building

Prerequisites:
- CMake 3.30+
- A supported C/C++ compiler (see above)
- Internet access for FetchContent (kwxFFI and wxWidgets are fetched automatically)
- Rust (stable) for the `crates/` workspace — the `ffi` module, the version-neutral host and the `kwxlua` Rust binary

```powershell
# C/C++ side: LuaJIT + the embedded upstream ABIs, and one kwxlua executable
cmake --preset ninja-clang
cmake --build build --config Debug

# Choose one backend (default is `all`, all five upstream releases)
cmake --preset ninja-clang -DKWXLUA_LUA_IMPL=luajit

# Rust side: the version-selecting host
cargo build -p kwxlua
```

The CMake build still hosts its CLI in `src/main.cpp`; `crates/kwxlua` is the Rust host with automatic version selection and the `--lua` / `--verbose` options. Run whichever is current in your checkout:

```powershell
.\bin\Release\kwxlua.exe examples\hello.lua
# or, the Rust host (accepts --lua and --verbose)
.\target\x86_64-pc-windows-gnullvm\debug\kwxlua.exe examples\hello.lua --verbose
```

## License

Apache License 2.0 — see [LICENSE](LICENSE) for details.
