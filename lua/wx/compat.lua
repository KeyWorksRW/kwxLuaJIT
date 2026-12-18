--[[
    lua/wx/compat.lua — the LuaJIT surface that the five upstream releases do
    not all provide, in one place.

    Loaded by `lua/wx/init.lua` before any generated module runs, so everything
    it installs is process-wide:

        require("bit")       LuaJIT's 32-bit bit library.  samples/aui/aui.lua:56
                             is the only in-tree consumer; no upstream release
                             5.1–5.5 ships a `bit` module.
        loadstring          5.1-only.  5.2+ replaces it with `load` on a string.
                             lua/wx/debug_agent.lua:703,705 call it.
        setfenv / getfenv   5.1-only.  lua/wx/debug_agent.lua:711 calls setfenv;
                             on 5.2+ a chunk's environment is its `_ENV` upvalue.
        unpack / table.unpack
                            5.1 has only the global, 5.2+ only the table field.
                            Nothing in the shipped tree calls either, so the alias
                            is here for user scripts, not for the bindings.

    `bit` reproduces LuaJIT, which is not Lua 5.3 arithmetic:

        * every operand is converted with the same rounding the LuaJIT VM uses
          (round half to even, then wrap to a signed 32-bit integer), so
          `tobit(1.5)` is 2 while `tobit(2.5)` is also 2;
        * a result is a signed 32-bit number, never an unsigned one;
        * shift counts are masked with 31, so `lshift(1, 32)` is 1 and
          `lshift(1, -1)` is -2147483648.

    The figures in the doc comments above come from
    `.private/luaport/bit_oracle.lua` run against the LuaJIT host, and the
    conformance matrix re-checks them on all five releases.

    NOT provided, because the matrix proved nothing needs them:

        `bit32`      Lua 5.2 only; removed in 5.3.  No file in samples/,
                     kwxSamples/, examples/, lua/ or wx_capi/ calls it.
        `goto`       A statement, not a function: it cannot be shimmed.  Absent
                     on 5.1 and 5.2; present from 5.3.  No shipped file uses it.
        `<close>`    An attribute, not a function: unshimmable.  Absent before
                     5.4.  No shipped file uses it.
        `//`         An operator, not a function: unshimmable.  Absent before
                     5.3; no shipped file uses it (the one hit is a `//` inside
                     a C-style comment at lua/wx/debug_agent.lua:38).

    A file that used any of the four could not be made to parse on the older
    release at all, so a compat shim would not help it; the correct answer for
    such a file is the version detector, which caps it at the release that
    supports the construct.
]]

local floor = math.floor
local TWO16 = 65536
local TWO32 = 4294967296

-- Round half to even, as the SSE conversion inside LuaJIT's VM does.  A plain
-- `floor(value + 0.5)` would make tobit(2.5) 3, where LuaJIT returns 2.
local function round_to_integer(value)
    local whole = floor(value)
    local fraction = value - whole
    if fraction > 0.5 then
        return whole + 1
    end
    if fraction < 0.5 then
        return whole
    end
    if whole % 2 == 0 then
        return whole
    end
    return whole + 1
end

-- A signed 32-bit integer, which is what every LuaJIT bit function returns.
local function toint32(value)
    local wrapped = round_to_integer(value) % TWO32
    if wrapped >= 2147483648 then
        return wrapped - TWO32
    end
    return wrapped
end

-- An unsigned 32-bit value, so the per-bit loops never see a negative number.
local function tounsigned(value)
    return round_to_integer(value) % TWO32
end

-- `(value * factor) % 2^32` without leaving the 53 bits an upstream 5.1–5.5
-- double can represent exactly.  `value * factor` alone reaches 2^63, which
-- silently loses the low bits; splitting at 2^16 keeps every product under
-- 2^48.
local function mul_mod32(value, factor)
    local low = value % TWO16
    local high = floor(value / TWO16) % TWO16
    local low_product = (low * factor) % TWO32
    local high_product = (high * factor) % TWO16
    return (low_product + high_product * TWO16) % TWO32
end

-- One pass over two unsigned 32-bit values, one bit at a time.
local function combine(left, right, op)
    local result, weight = 0, 1
    for _ = 1, 32 do
        if op(left % 2, right % 2) then
            result = result + weight
        end
        left = floor(left / 2)
        right = floor(right / 2)
        weight = weight * 2
    end
    return result
end

-- Fold any number of operands with `op`.  LuaJIT accepts one operand
-- unchanged and applies the operation left to right.
local function fold(op, ...)
    local count = select("#", ...)
    local result = tounsigned((...))
    for index = 2, count do
        result = combine(result, tounsigned((select(index, ...))), op)
    end
    return toint32(result)
end

local function band(...)
    return fold(function(a, b)
        return a == 1 and b == 1
    end, ...)
end

local function bor(...)
    return fold(function(a, b)
        return a == 1 or b == 1
    end, ...)
end

local function bxor(...)
    return fold(function(a, b)
        return a ~= b
    end, ...)
end

local function bnot(value)
    return toint32(4294967295 - tounsigned(value))
end

local function lshift(value, count)
    local shift = round_to_integer(count) % 32
    return toint32(mul_mod32(tounsigned(value), 2 ^ shift))
end

local function rshift(value, count)
    local shift = round_to_integer(count) % 32
    return toint32(floor(tounsigned(value) / 2 ^ shift))
end

-- `arshift` is a floor division of the signed value, which is what sign
-- extension does: floor(-1 / 2) is -1, so the sign bit fills the vacated high
-- positions without a separate mask.
local function arshift(value, count)
    local shift = round_to_integer(count) % 32
    return toint32(floor(toint32(value) / 2 ^ shift))
end

local bit = {
    tobit   = toint32,
    band    = band,
    bor     = bor,
    bxor    = bxor,
    bnot    = bnot,
    lshift  = lshift,
    rshift  = rshift,
    arshift = arshift,
}

-- `require("bit")` consults `package.preload` before `package.path`, so the
-- module resolves with no file named `bit.lua` anywhere on disk.
--
-- LuaJIT already ships `bit`, and its version records cdata semantics this file
-- cannot.  Registering the shim there would shadow the real module on the one
-- backend Phase 9 must leave byte-identical, so it is registered only where the
-- VM has no `bit` of its own.
if rawget(_G, "bit") == nil and package.loaded["bit"] == nil then
    package.preload["bit"] = function()
        return bit
    end
end

-- `unpack` / `table.unpack`.  A global assignment is deliberate: 5.1-era code
-- reads the bare name, 5.2-era code reads the field.
if table.unpack == nil and unpack ~= nil then
    table.unpack = unpack
end
if unpack == nil and table.unpack ~= nil then
    unpack = table.unpack
end

-- `loadstring`: 5.1 takes a string directly and its `load` takes a function, so
-- the shim exists only where `loadstring` is absent.
if loadstring == nil then
    loadstring = function(chunk, chunk_name)
        return load(chunk, chunk_name)
    end
end

-- `setfenv` / `getfenv`: on 5.2+ the environment of a compiled chunk is its
-- first upvalue, named `_ENV`.  `debug.setupvalue` reproduces the 5.1 call
-- closely enough for debug_agent's evaluator, which only ever passes a chunk
-- that came straight from `loadstring`.
if setfenv == nil then
    setfenv = function(target, environment)
        if type(target) ~= "function" then
            return target
        end
        local name = debug.getupvalue(target, 1)
        if name == "_ENV" then
            debug.setupvalue(target, 1, environment)
        end
        return target
    end
end

if getfenv == nil then
    getfenv = function(target)
        if type(target) == "function" then
            local name, value = debug.getupvalue(target, 1)
            if name == "_ENV" then
                return value
            end
        end
        return _G
    end
end

return {
    bit = bit,
}
