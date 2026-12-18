/*
** The version-neutral runtime surface, compiled once per vendored Lua release.
**
** This becomes <tag>_kwxlua_rt_* because CMake passes -DKWXLUA_RT_TAG=<tag>.
** It is compiled against exactly one release's headers, with that release's
** generated rename header force-included, so every lua_* reference below binds
** to <tag>_lua_* and never to another version's copy.
**
** Every per-version difference is absorbed here and nowhere else:
**
**   5.1      lua_pcall; 5.2+ only lua_pcallk (lua_pcall is a macro).
**   5.1      luaL_register and no luaL_requiref; 5.2+ is the reverse.
**   5.1      lua_getglobal/lua_setglobal are macros over the globals table.
**   5.1/5.2  lua_rawseti takes int; 5.3+ takes lua_Integer.
**
** LUA_VERSION_NUM is 501..505 in all five releases, so it is the discriminator.
** It is cross-checked against the version numbers CMake supplies from
** external/lua/VERSIONS.toml, so a stale rename header or a wrong include path
** fails the build instead of silently mislinking two ABIs.
*/

#include "rt_table.h"

#include <string.h>

#include "lua.h"
#include "lauxlib.h"
#include "lualib.h"

#ifndef KWXLUA_RT_TAG
#error "kwxlua: KWXLUA_RT_TAG must be defined (see cmake/lua_upstream.cmake)"
#endif
#ifndef KWXLUA_LUA_MAJOR
#error "kwxlua: KWXLUA_LUA_MAJOR must be defined (see cmake/lua_upstream.cmake)"
#endif
#ifndef KWXLUA_LUA_MINOR
#error "kwxlua: KWXLUA_LUA_MINOR must be defined (see cmake/lua_upstream.cmake)"
#endif
#ifndef KWXLUA_LUA_PATCH
#error "kwxlua: KWXLUA_LUA_PATCH must be defined (see cmake/lua_upstream.cmake)"
#endif

#if LUA_VERSION_NUM != (KWXLUA_LUA_MAJOR * 100 + KWXLUA_LUA_MINOR)
#error "kwxlua: compiled headers do not match the version CMake selected"
#endif

/* Token pasting needs one level of indirection so that KWXLUA_RT_TAG expands
** to its value (v51) before it is pasted. */
#define KWXLUA_GLUE_INNER(left, right) left##right
#define KWXLUA_GLUE(left, right) KWXLUA_GLUE_INNER(left, right)

/* KWXLUA_RT_FN(open) -> v51_kwxlua_rt_open */
#define KWXLUA_RT_FN(name) KWXLUA_GLUE(KWXLUA_RT_TAG, KWXLUA_GLUE(_kwxlua_rt_, name))

/* The table entry exported to kwxlua_rt_all[]: v51_kwxlua_rt */
#define KWXLUA_RT_ENTRY KWXLUA_GLUE(KWXLUA_RT_TAG, _kwxlua_rt)

#define KWXLUA_STRINGIZE_INNER(text) #text
#define KWXLUA_STRINGIZE(text) KWXLUA_STRINGIZE_INNER(text)

#define KWXLUA_RT_TAG_STRING KWXLUA_STRINGIZE(KWXLUA_RT_TAG)

struct lua_State *KWXLUA_RT_FN(open)(void)
{
    return luaL_newstate();
}

void KWXLUA_RT_FN(close)(lua_State *state)
{
    lua_close(state);
}

int KWXLUA_RT_FN(loadfile)(lua_State *state, const char *filename)
{
    return luaL_loadfile(state, filename);
}

int KWXLUA_RT_FN(loadbuffer)(lua_State *state, const char *buff, size_t size, const char *name)
{
    return luaL_loadbuffer(state, buff, size, name);
}

int KWXLUA_RT_FN(pcall)(lua_State *state, int nargs, int nresults, int errfunc)
{
#if LUA_VERSION_NUM >= 502
    /* lua_pcall is a macro over lua_pcallk in 5.2+, so name the real symbol. */
    return lua_pcallk(state, nargs, nresults, errfunc, 0, NULL);
#else
    return lua_pcall(state, nargs, nresults, errfunc);
#endif
}

const char *KWXLUA_RT_FN(tostring)(lua_State *state, int index)
{
    return lua_tolstring(state, index, NULL);
}

void KWXLUA_RT_FN(pushstring)(lua_State *state, const char *value)
{
    /* 5.1 returns void, 5.2+ returns the interned string; both are discarded. */
    lua_pushstring(state, value);
}

void KWXLUA_RT_FN(settop)(lua_State *state, int index)
{
    lua_settop(state, index);
}

void KWXLUA_RT_FN(getglobal)(lua_State *state, const char *name)
{
    /* A macro over the globals table in 5.1, a function in 5.2+; 5.3+ returns
    ** the value type, which no caller of this surface needs. */
    lua_getglobal(state, name);
}

void KWXLUA_RT_FN(setglobal)(lua_State *state, const char *name)
{
    lua_setglobal(state, name);
}

void KWXLUA_RT_FN(getfield)(lua_State *state, int index, const char *key)
{
    lua_getfield(state, index, key);
}

void KWXLUA_RT_FN(setfield)(lua_State *state, int index, const char *key)
{
    lua_setfield(state, index, key);
}

void KWXLUA_RT_FN(createtable)(lua_State *state, int narray, int nrecord)
{
    lua_createtable(state, narray, nrecord);
}

void KWXLUA_RT_FN(rawseti)(lua_State *state, int index, long long value)
{
#if LUA_VERSION_NUM >= 503
    lua_rawseti(state, index, (lua_Integer)value);
#else
    /* 5.1/5.2 take a plain int; the shim's range is bounded by the caller. */
    lua_rawseti(state, index, (int)value);
#endif
}

int KWXLUA_RT_FN(istable)(lua_State *state, int index)
{
    return lua_type(state, index) == LUA_TTABLE;
}

int KWXLUA_RT_FN(isfunction)(lua_State *state, int index)
{
    return lua_type(state, index) == LUA_TFUNCTION;
}

void KWXLUA_RT_FN(openlibs)(lua_State *state)
{
    luaL_openlibs(state);
}

void KWXLUA_RT_FN(register_module)(lua_State *state, const char *name,
                                   kwxlua_rt_cfunction factory)
{
#if LUA_VERSION_NUM >= 502
    luaL_requiref(state, name, factory, 1);
    lua_pop(state, 1);
#else
    /* 5.1 has luaL_register, which takes a luaL_Reg array rather than a module
    ** factory, so mirror what luaL_requiref does: call the factory, publish the
    ** result in package.loaded and in the globals table. */
    lua_pushcfunction(state, factory);
    lua_pushstring(state, name);
    lua_call(state, 1, 1);

    lua_pushvalue(state, -1);
    lua_setglobal(state, name);

    lua_getglobal(state, "package");
    lua_getfield(state, -1, "loaded");
    lua_pushvalue(state, -3);
    lua_setfield(state, -2, name);
    lua_pop(state, 3);
#endif
}

int KWXLUA_RT_FN(version)(void)
{
    return (KWXLUA_LUA_MAJOR * 10000) + (KWXLUA_LUA_MINOR * 100) + KWXLUA_LUA_PATCH;
}

const char *KWXLUA_RT_FN(abi_tag)(void)
{
    return LUA_RELEASE;
}

/* ==========================================================================
** Phase 5: the surface crates/kwx-ffi drives.
**
** Everything below is compiled once per vendored release, so the statics are
** per-ABI and never shared across versions.  LUA_VERSION_NUM (501..505) is the
** only discriminator, exactly as above.
** ========================================================================== */

/* The struct entry for this ABI, defined at the bottom of this file.  Declared
** here so the dispatcher can hand its address to Rust before the definition. */
extern const struct kwxlua_rt KWXLUA_RT_ENTRY;

/* ---- callback trampolines ----------------------------------------------
**
** Native C calls a cast()ed Lua closure through one of these.  Each function is
** a real code address with a fixed ABI shape; the (family, slot) pair it bakes
** in identifies which Lua closure to route to.  The family encodes the argument
** class, not the Lua closure, so one family serves every signature of that
** shape.  See rt_shim.h for the protocol.
**
** 64 slots per family.  A slot is acquired by kwx-ffi when a closure is cast and
** released by DisconnectAll, so the cap is the number of *live* callbacks, not
** the number ever created.  Phase 10's limits.rs owns raising it.
*/
#define KWXLUA_TRAMPOLINE_SLOTS 64

typedef unsigned long long (*kwxlua_rt_callback_dispatch)(const struct kwxlua_rt *rt,
                                                          struct lua_State *state, int family,
                                                          int slot, unsigned long long a0,
                                                          unsigned long long a1,
                                                          unsigned long long a2,
                                                          unsigned long long a3,
                                                          unsigned long long a4,
                                                          unsigned long long a5);

static kwxlua_rt_callback_dispatch g_callback_dispatch;
/* The (table, state) every trampoline hands to the dispatcher.  One ABI has at
** most one live state at a time, so a single pair is correct; the setter is
** called once per state creation. */
static const struct kwxlua_rt *g_callback_rt;
static struct lua_State *g_callback_state;

/* One X() invocation per slot.  Kept as a literal list so each trampoline gets a
** compile-time constant slot number; no run-time lookup indirection. */
#define KWXLUA_SLOTS(X)                                                                          \
    X(0) X(1) X(2) X(3) X(4) X(5) X(6) X(7) X(8) X(9) X(10) X(11) X(12) X(13) X(14) X(15)        \
    X(16) X(17) X(18) X(19) X(20) X(21) X(22) X(23) X(24) X(25) X(26) X(27) X(28) X(29) X(30) X(31) \
    X(32) X(33) X(34) X(35) X(36) X(37) X(38) X(39) X(40) X(41) X(42) X(43) X(44) X(45) X(46) X(47) \
    X(48) X(49) X(50) X(51) X(52) X(53) X(54) X(55) X(56) X(57) X(58) X(59) X(60) X(61) X(62) X(63)

#define KWXLUA_DEF_F0(N)                                                                         \
    static unsigned long long KWXLUA_GLUE(KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_f0_), N)(void)        \
    {                                                                                            \
        return g_callback_dispatch(g_callback_rt, g_callback_state, 0, N, 0, 0, 0, 0, 0, 0);                                     \
    }
#define KWXLUA_DEF_F1(N)                                                                         \
    static unsigned long long KWXLUA_GLUE(KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_f1_), N)(             \
        unsigned long long a0)                                                                   \
    {                                                                                            \
        return g_callback_dispatch(g_callback_rt, g_callback_state, 1, N, a0, 0, 0, 0, 0, 0);                                     \
    }
#define KWXLUA_DEF_F2(N)                                                                         \
    static unsigned long long KWXLUA_GLUE(KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_f2_), N)(             \
        unsigned long long a0, unsigned long long a1)                                            \
    {                                                                                            \
        return g_callback_dispatch(g_callback_rt, g_callback_state, 2, N, a0, a1, 0, 0, 0, 0);                                    \
    }
#define KWXLUA_DEF_F3(N)                                                                         \
    static unsigned long long KWXLUA_GLUE(KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_f3_), N)(             \
        unsigned long long a0, unsigned long long a1, unsigned long long a2)                     \
    {                                                                                            \
        return g_callback_dispatch(g_callback_rt, g_callback_state, 3, N, a0, a1, a2, 0, 0, 0);                                   \
    }
#define KWXLUA_DEF_F4(N)                                                                         \
    static unsigned long long KWXLUA_GLUE(KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_f4_), N)(             \
        unsigned long long a0, unsigned long long a1, unsigned long long a2,                     \
        unsigned long long a3)                                                                   \
    {                                                                                            \
        return g_callback_dispatch(g_callback_rt, g_callback_state, 4, N, a0, a1, a2, a3, 0, 0);                                  \
    }
#define KWXLUA_DEF_F5(N)                                                                         \
    static unsigned long long KWXLUA_GLUE(KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_f5_), N)(             \
        unsigned long long a0, unsigned long long a1, unsigned long long a2,                     \
        unsigned long long a3, unsigned long long a4)                                            \
    {                                                                                            \
        return g_callback_dispatch(g_callback_rt, g_callback_state, 5, N, a0, a1, a2, a3, a4, 0);                                 \
    }
#define KWXLUA_DEF_F6(N)                                                                         \
    static unsigned long long KWXLUA_GLUE(KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_f6_), N)(             \
        unsigned long long a0, unsigned long long a1, unsigned long long a2,                     \
        unsigned long long a3, unsigned long long a4, unsigned long long a5)                     \
    {                                                                                            \
        return g_callback_dispatch(g_callback_rt, g_callback_state, 6, N, a0, a1, a2, a3, a4, a5);                                \
    }

/* Family 7: four arguments with a double in position 1, the shape of
** void(*)(void*, double, int*, int*).  The double travels in an SSE register on
** this ABI, so the trampoline must declare it as double and bit-cast it into the
** integer word the dispatcher receives. */
#define KWXLUA_DEF_F7(N)                                                                         \
    static unsigned long long KWXLUA_GLUE(KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_f7_), N)(             \
        unsigned long long a0, double a1, unsigned long long a2, unsigned long long a3)          \
    {                                                                                            \
        union { double d; unsigned long long u; } bits;                                         \
        bits.d = a1;                                                                             \
        return g_callback_dispatch(g_callback_rt, g_callback_state, 7, N, a0, bits.u, a2, a3, 0, 0);                              \
    }

KWXLUA_SLOTS(KWXLUA_DEF_F0)
KWXLUA_SLOTS(KWXLUA_DEF_F1)
KWXLUA_SLOTS(KWXLUA_DEF_F2)
KWXLUA_SLOTS(KWXLUA_DEF_F3)
KWXLUA_SLOTS(KWXLUA_DEF_F4)
KWXLUA_SLOTS(KWXLUA_DEF_F5)
KWXLUA_SLOTS(KWXLUA_DEF_F6)
KWXLUA_SLOTS(KWXLUA_DEF_F7)

#define KWXLUA_ENTRY_F0(N) (void *)&KWXLUA_GLUE(KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_f0_), N),
#define KWXLUA_ENTRY_F1(N) (void *)&KWXLUA_GLUE(KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_f1_), N),
#define KWXLUA_ENTRY_F2(N) (void *)&KWXLUA_GLUE(KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_f2_), N),
#define KWXLUA_ENTRY_F3(N) (void *)&KWXLUA_GLUE(KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_f3_), N),
#define KWXLUA_ENTRY_F4(N) (void *)&KWXLUA_GLUE(KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_f4_), N),
#define KWXLUA_ENTRY_F5(N) (void *)&KWXLUA_GLUE(KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_f5_), N),
#define KWXLUA_ENTRY_F6(N) (void *)&KWXLUA_GLUE(KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_f6_), N),
#define KWXLUA_ENTRY_F7(N) (void *)&KWXLUA_GLUE(KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_f7_), N),

static void *const KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_table_0)[KWXLUA_TRAMPOLINE_SLOTS] = {
    KWXLUA_SLOTS(KWXLUA_ENTRY_F0)};
static void *const KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_table_1)[KWXLUA_TRAMPOLINE_SLOTS] = {
    KWXLUA_SLOTS(KWXLUA_ENTRY_F1)};
static void *const KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_table_2)[KWXLUA_TRAMPOLINE_SLOTS] = {
    KWXLUA_SLOTS(KWXLUA_ENTRY_F2)};
static void *const KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_table_3)[KWXLUA_TRAMPOLINE_SLOTS] = {
    KWXLUA_SLOTS(KWXLUA_ENTRY_F3)};
static void *const KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_table_4)[KWXLUA_TRAMPOLINE_SLOTS] = {
    KWXLUA_SLOTS(KWXLUA_ENTRY_F4)};
static void *const KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_table_5)[KWXLUA_TRAMPOLINE_SLOTS] = {
    KWXLUA_SLOTS(KWXLUA_ENTRY_F5)};
static void *const KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_table_6)[KWXLUA_TRAMPOLINE_SLOTS] = {
    KWXLUA_SLOTS(KWXLUA_ENTRY_F6)};
static void *const KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_table_7)[KWXLUA_TRAMPOLINE_SLOTS] = {
    KWXLUA_SLOTS(KWXLUA_ENTRY_F7)};

static void *KWXLUA_RT_FN(callback_addr)(int family, int slot)
{
    if (slot < 0 || slot >= KWXLUA_TRAMPOLINE_SLOTS)
        return NULL;
    switch (family)
    {
        case 0: return KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_table_0)[slot];
        case 1: return KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_table_1)[slot];
        case 2: return KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_table_2)[slot];
        case 3: return KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_table_3)[slot];
        case 4: return KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_table_4)[slot];
        case 5: return KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_table_5)[slot];
        case 6: return KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_table_6)[slot];
        case 7: return KWXLUA_GLUE(KWXLUA_RT_TAG, _tramp_table_7)[slot];
        default: return NULL;
    }
}

static void KWXLUA_RT_FN(set_callback_handler)(kwxlua_rt_callback_fn handler,
                                               const struct kwxlua_rt *rt,
                                               struct lua_State *state)
{
    g_callback_dispatch = (kwxlua_rt_callback_dispatch)handler;
    g_callback_rt = rt;
    g_callback_state = state;
}

static int KWXLUA_RT_FN(raise)(lua_State *state, const char *message)
{
    /* Never returns.  A NULL message becomes the string "error". */
    lua_pushstring(state, message ? message : "error");
    return lua_error(state);
}

/* ---- the Rust dispatcher -------------------------------------------------
**
** One C closure serves every Lua-visible `ffi` function: the `op` operand is an
** upvalue.  The Rust invoker returns >= 0 for a result count or -1 to signal an
** error it has already pushed as a string; lua_error then runs here, after the
** Rust frame is gone.
*/
static kwxlua_rt_ffi_invoke_fn g_ffi_invoke;
static const struct kwxlua_rt *g_ffi_rt;

static int KWXLUA_RT_FN(ffi_dispatch)(lua_State *state)
{
    int op = (int)lua_tointeger(state, lua_upvalueindex(1));
    int results = g_ffi_invoke(state, g_ffi_rt, op);
    if (results < 0)
        return lua_error(state);
    return results;
}

static void KWXLUA_RT_FN(ffi_set_invoker)(kwxlua_rt_ffi_invoke_fn invoke,
                                           const struct kwxlua_rt *rt)
{
    g_ffi_invoke = invoke;
    g_ffi_rt = rt;
}

static void KWXLUA_RT_FN(ffi_push_function)(lua_State *state, int op)
{
    lua_pushinteger(state, (lua_Integer)op);
    lua_pushcclosure(state, KWXLUA_RT_FN(ffi_dispatch), 1);
}

static int KWXLUA_RT_FN(ffi_error)(lua_State *state)
{
    /* Never returns.  The message must already be on the stack top; lua_error
    ** re-raises whatever is there when it is not a string. */
    return lua_error(state);
}

/* ---- scalar stack primitives --------------------------------------------*/

static int KWXLUA_RT_FN(gettop)(lua_State *state)
{
    return lua_gettop(state);
}

static void KWXLUA_RT_FN(pushnil)(lua_State *state)
{
    lua_pushnil(state);
}

static void KWXLUA_RT_FN(pushinteger)(lua_State *state, long long value)
{
    lua_pushinteger(state, (lua_Integer)value);
}

static void KWXLUA_RT_FN(pushnumber)(lua_State *state, double value)
{
    lua_pushnumber(state, (lua_Number)value);
}

static void KWXLUA_RT_FN(pushboolean)(lua_State *state, int value)
{
    lua_pushboolean(state, value);
}

static void KWXLUA_RT_FN(pushlightuserdata)(lua_State *state, void *pointer)
{
    lua_pushlightuserdata(state, pointer);
}

static void KWXLUA_RT_FN(pushvalue)(lua_State *state, int index)
{
    lua_pushvalue(state, index);
}

static void KWXLUA_RT_FN(pushlstring)(lua_State *state, const char *value, size_t length)
{
    /* 5.1 returns void, 5.2+ returns the interned string; both are discarded. */
    lua_pushlstring(state, value, length);
}

static int KWXLUA_RT_FN(luatype)(lua_State *state, int index)
{
    return lua_type(state, index);
}

static int KWXLUA_RT_FN(toboolean)(lua_State *state, int index)
{
    return lua_toboolean(state, index);
}

static int KWXLUA_RT_FN(tointeger)(lua_State *state, int index, long long *out)
{
#if LUA_VERSION_NUM >= 502
    int isnum = 0;
    lua_Integer value = lua_tointegerx(state, index, &isnum);
    if (!isnum)
        return 0;
    *out = (long long)value;
    return 1;
#else
    /* 5.1's lua_tointeger cannot report failure, so gate on lua_isnumber. */
    if (!lua_isnumber(state, index))
        return 0;
    *out = (long long)lua_tointeger(state, index);
    return 1;
#endif
}

static int KWXLUA_RT_FN(tonumber)(lua_State *state, int index, double *out)
{
#if LUA_VERSION_NUM >= 502
    int isnum = 0;
    lua_Number value = lua_tonumberx(state, index, &isnum);
    if (!isnum)
        return 0;
    *out = (double)value;
    return 1;
#else
    if (!lua_isnumber(state, index))
        return 0;
    *out = (double)lua_tonumber(state, index);
    return 1;
#endif
}

static void *KWXLUA_RT_FN(touserdata)(lua_State *state, int index)
{
    return lua_touserdata(state, index);
}

static unsigned long long KWXLUA_RT_FN(rawlen)(lua_State *state, int index)
{
#if LUA_VERSION_NUM >= 502
    return (unsigned long long)lua_rawlen(state, index);
#else
    return (unsigned long long)lua_objlen(state, index);
#endif
}

static int KWXLUA_RT_FN(registry_index)(void)
{
    return LUA_REGISTRYINDEX;
}

static void KWXLUA_RT_FN(rawgeti)(lua_State *state, int index, long long n)
{
#if LUA_VERSION_NUM >= 503
    lua_rawgeti(state, index, (lua_Integer)n);
#else
    /* 5.1/5.2 take a plain int; kwx-ffi only addresses array slots. */
    lua_rawgeti(state, index, (int)n);
#endif
}

static void KWXLUA_RT_FN(rawget)(lua_State *state, int index)
{
    lua_rawget(state, index);
}

static void KWXLUA_RT_FN(rawset)(lua_State *state, int index)
{
    lua_rawset(state, index);
}

static int KWXLUA_RT_FN(getmetatable)(lua_State *state, int index)
{
    return lua_getmetatable(state, index);
}

static int KWXLUA_RT_FN(setmetatable)(lua_State *state, int index)
{
    return lua_setmetatable(state, index);
}

static void *KWXLUA_RT_FN(newuserdata)(lua_State *state, size_t size)
{
#if LUA_VERSION_NUM >= 504
    /* 5.4+ renamed the entry and takes a user-value count; ffx-ffi stores none,
    ** so pass 0 rather than allocating a slot it never reads. */
    return lua_newuserdatauv(state, size, 0);
#else
    return lua_newuserdata(state, size);
#endif
}

static int KWXLUA_RT_FN(registry_ref)(lua_State *state, int index)
{
    lua_pushvalue(state, index);
    return luaL_ref(state, LUA_REGISTRYINDEX);
}

static void KWXLUA_RT_FN(registry_unref)(lua_State *state, int reference)
{
    luaL_unref(state, LUA_REGISTRYINDEX, reference);
}

static void KWXLUA_RT_FN(insert)(lua_State *state, int index)
{
    /* lua_insert is a function in 5.1/5.2 and a macro over lua_rotate in 5.3+;
    ** naming it here lets the shim compile against either. */
    lua_insert(state, index);
}

static int KWXLUA_RT_FN(next)(lua_State *state, int index)
{
    return lua_next(state, index);
}

static void KWXLUA_RT_FN(remove)(lua_State *state, int index)
{
    lua_remove(state, index);
}

const struct kwxlua_rt KWXLUA_RT_ENTRY =
{
    .tag = KWXLUA_RT_TAG_STRING,
    .major = KWXLUA_LUA_MAJOR,
    .minor = KWXLUA_LUA_MINOR,
    .patch = KWXLUA_LUA_PATCH,
    .open = KWXLUA_RT_FN(open),
    .close = KWXLUA_RT_FN(close),
    .loadfile = KWXLUA_RT_FN(loadfile),
    .loadbuffer = KWXLUA_RT_FN(loadbuffer),
    .pcall = KWXLUA_RT_FN(pcall),
    .tostring = KWXLUA_RT_FN(tostring),
    .pushstring = KWXLUA_RT_FN(pushstring),
    .settop = KWXLUA_RT_FN(settop),
    .getglobal = KWXLUA_RT_FN(getglobal),
    .setglobal = KWXLUA_RT_FN(setglobal),
    .getfield = KWXLUA_RT_FN(getfield),
    .setfield = KWXLUA_RT_FN(setfield),
    .createtable = KWXLUA_RT_FN(createtable),
    .rawseti = KWXLUA_RT_FN(rawseti),
    .istable = KWXLUA_RT_FN(istable),
    .isfunction = KWXLUA_RT_FN(isfunction),
    .openlibs = KWXLUA_RT_FN(openlibs),
    .register_module = KWXLUA_RT_FN(register_module),
    .version = KWXLUA_RT_FN(version),
    .abi_tag = KWXLUA_RT_FN(abi_tag),

    .ffi_invoke = NULL,
    .ffi_set_invoker = KWXLUA_RT_FN(ffi_set_invoker),
    .ffi_push_function = KWXLUA_RT_FN(ffi_push_function),
    .ffi_error = KWXLUA_RT_FN(ffi_error),
    .set_callback_handler = KWXLUA_RT_FN(set_callback_handler),
    .callback_addr = KWXLUA_RT_FN(callback_addr),
    .raise = KWXLUA_RT_FN(raise),

    .gettop = KWXLUA_RT_FN(gettop),
    .pushnil = KWXLUA_RT_FN(pushnil),
    .pushinteger = KWXLUA_RT_FN(pushinteger),
    .pushnumber = KWXLUA_RT_FN(pushnumber),
    .pushboolean = KWXLUA_RT_FN(pushboolean),
    .pushlightuserdata = KWXLUA_RT_FN(pushlightuserdata),
    .pushvalue = KWXLUA_RT_FN(pushvalue),
    .pushlstring = KWXLUA_RT_FN(pushlstring),
    .luatype = KWXLUA_RT_FN(luatype),
    .toboolean = KWXLUA_RT_FN(toboolean),
    .tointeger = KWXLUA_RT_FN(tointeger),
    .tonumber = KWXLUA_RT_FN(tonumber),
    .touserdata = KWXLUA_RT_FN(touserdata),
    .rawlen = KWXLUA_RT_FN(rawlen),
    .registry_index = KWXLUA_RT_FN(registry_index),
    .rawgeti = KWXLUA_RT_FN(rawgeti),
    .rawget = KWXLUA_RT_FN(rawget),
    .rawset = KWXLUA_RT_FN(rawset),
    .getmetatable = KWXLUA_RT_FN(getmetatable),
    .setmetatable = KWXLUA_RT_FN(setmetatable),
    .newuserdata = KWXLUA_RT_FN(newuserdata),
    .registry_ref = KWXLUA_RT_FN(registry_ref),
    .registry_unref = KWXLUA_RT_FN(registry_unref),
    .insert = KWXLUA_RT_FN(insert),
    .next = KWXLUA_RT_FN(next),
    .remove = KWXLUA_RT_FN(remove)
};
