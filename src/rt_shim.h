/*
** Uniform, version-neutral surface over the vendored upstream Lua trees.
**
** Every vendored Lua release (5.1.5 .. 5.5.1) exports the same C symbols, so
** at most one of them can be linked under its natural names.  Each release is
** therefore compiled with every global symbol renamed to <tag>_<sym> (see
** cmake/lua_upstream.cmake), and src/rt_shim.c is compiled once per release to
** expose the entries below under <tag>_kwxlua_rt_<name>.
**
** Nothing outside src/rt_shim.c may branch on the Lua version: the signatures
** declared here are identical for all five ABIs, and every per-version
** difference is absorbed inside that one translation unit.  That is what lets
** crates/lua-host dispatch on the version enum without a runtime handshake.
*/

#ifndef KWXLUA_RT_SHIM_H
#define KWXLUA_RT_SHIM_H

#include <stddef.h>

#ifdef __cplusplus
extern "C"
{
#endif

/* Bump when the layout of struct kwxlua_rt, or the meaning of any entry point,
** changes.  crates/lua-host compares this against its own constant and refuses
** to run against a mismatch. */
#define KWXLUA_RT_ABI_VERSION 2

/* Number of ABIs compiled into the binary.  cmake/lua_upstream.cmake overrides
** this on the command line when a single version is selected; the runtime
** authority is kwxlua_rt_all_count (see src/rt_table.h), because
** kwxlua_rt_all[] is always NULL-terminated. */
#ifndef KWXLUA_RT_VERSIONS
#define KWXLUA_RT_VERSIONS 5
#endif

/* All five releases declare "struct lua_State"; naming it here keeps this
** header independent of any one version's lua.h. */
struct lua_State;

/* Same shape as lua_CFunction in every vendored release, so a module factory
** can be handed to lua_pushcfunction/luaL_requiref without a cast. */
typedef int (*kwxlua_rt_cfunction)(struct lua_State *state);

/* The canonical signatures of the uniform surface.  They have zero per-version
** variance; struct kwxlua_rt (rt_table.h) is built from them. */
typedef struct lua_State *(*kwxlua_rt_open_fn)(void);
typedef void (*kwxlua_rt_close_fn)(struct lua_State *state);
typedef int (*kwxlua_rt_loadfile_fn)(struct lua_State *state, const char *filename);
typedef int (*kwxlua_rt_loadbuffer_fn)(struct lua_State *state, const char *buff, size_t size,
                                       const char *chunkname);
typedef int (*kwxlua_rt_pcall_fn)(struct lua_State *state, int nargs, int nresults, int errfunc);
typedef const char *(*kwxlua_rt_tostring_fn)(struct lua_State *state, int index);
typedef void (*kwxlua_rt_pushstring_fn)(struct lua_State *state, const char *value);
typedef void (*kwxlua_rt_settop_fn)(struct lua_State *state, int index);
typedef void (*kwxlua_rt_getglobal_fn)(struct lua_State *state, const char *name);
typedef void (*kwxlua_rt_setglobal_fn)(struct lua_State *state, const char *name);
typedef void (*kwxlua_rt_getfield_fn)(struct lua_State *state, int index, const char *key);
typedef void (*kwxlua_rt_setfield_fn)(struct lua_State *state, int index, const char *key);
typedef void (*kwxlua_rt_createtable_fn)(struct lua_State *state, int narray, int nrecord);
typedef void (*kwxlua_rt_rawseti_fn)(struct lua_State *state, int index, long long value);
typedef int (*kwxlua_rt_typepredicate_fn)(struct lua_State *state, int index);
typedef void (*kwxlua_rt_openlibs_fn)(struct lua_State *state);
typedef void (*kwxlua_rt_register_module_fn)(struct lua_State *state, const char *name,
                                             kwxlua_rt_cfunction factory);
typedef int (*kwxlua_rt_version_fn)(void);
typedef const char *(*kwxlua_rt_abi_tag_fn)(void);

/* Forward declaration, at file scope.  Without it, `struct kwxlua_rt` inside a
** prototype would be a distinct incomplete type per declaration (C's
** prototype-scope rule) and every typedef below would be incompatible. */
struct kwxlua_rt;

/* The Rust half of a Lua-visible `ffi` function (see `kwx-ffi`).
**
** Returns the number of Lua results left on the stack, or -1 to signal an
** error, in which case it has already pushed an error string.  The C caller
** turns -1 into lua_error *after this frame has returned*, so no longjmp ever
** crosses a live Rust frame.  `op` selects the entry point. */
typedef int (*kwxlua_rt_ffi_invoke_fn)(struct lua_State *state,
                                       const struct kwxlua_rt *rt, int op);

/* Installs the Rust invoker and the table it should receive.  Both are kept in
** this shim's statics, which are per-ABI because the whole file is compiled
** once per vendored release. */
typedef void (*kwxlua_rt_ffi_set_invoker_fn)(kwxlua_rt_ffi_invoke_fn invoke,
                                             const struct kwxlua_rt *rt);

/* Pushes a C closure whose body forwards `op` to the installed invoker. */
typedef void (*kwxlua_rt_ffi_push_function_fn)(struct lua_State *state, int op);

/* Raises the value on the stack top as a Lua error.  Never returns; call it as
** the last statement of a C entry point. */
typedef int (*kwxlua_rt_ffi_error_fn)(struct lua_State *state);

/* ---- callback trampolines ----------------------------------------------
**
** A Lua closure cast to a C function pointer must survive as a real code
** address that native C can call.  Each such cast therefore consumes one slot
** from a static pool of pre-compiled trampolines; `family` selects the ABI
** class and `slot` selects the individual trampoline.  Nothing is emitted at
** run time.
**
** Every argument travels as a 64-bit word: x64 passes integer and pointer
** arguments in the same registers, so a word is value-preserving for both.  A
** signature carrying a double in a position other than the first is its own
** family, because the double arrives in an SSE register.  No cast()ed signature
** in this repository returns a float type, so one result word is enough.
**
** `callback_addr` returns the code address for (family, slot), or NULL when the
** slot is out of range.  `set_callback_handler` installs the Rust routing
** function every trampoline calls; it receives the same words and returns the
** word the callback produced.
*/
typedef unsigned long long (*kwxlua_rt_callback_fn)(const struct kwxlua_rt *rt,
                                                    struct lua_State *state, int family,
                                                    int slot, unsigned long long a0,
                                                    unsigned long long a1,
                                                    unsigned long long a2,
                                                    unsigned long long a3,
                                                    unsigned long long a4,
                                                    unsigned long long a5);
typedef void (*kwxlua_rt_set_callback_handler_fn)(kwxlua_rt_callback_fn handler,
                                                 const struct kwxlua_rt *rt,
                                                 struct lua_State *state);
typedef void *(*kwxlua_rt_callback_addr_fn)(int family, int slot);

/* Raises `message` in `state`.  Never returns.  A trampoline whose slot has
** been released calls this, so a callback invoked after its release is a
** catchable Lua error rather than a jump through a stale slot. */
typedef int (*kwxlua_rt_raise_fn)(struct lua_State *state, const char *message);

/* ---- stack and table primitives ----------------------------------------*/
typedef int (*kwxlua_rt_gettop_fn)(struct lua_State *state);
typedef void (*kwxlua_rt_pushnil_fn)(struct lua_State *state);
typedef void (*kwxlua_rt_pushinteger_fn)(struct lua_State *state, long long value);
typedef void (*kwxlua_rt_pushnumber_fn)(struct lua_State *state, double value);
typedef void (*kwxlua_rt_pushboolean_fn)(struct lua_State *state, int value);
typedef void (*kwxlua_rt_pushlightuserdata_fn)(struct lua_State *state, void *pointer);
typedef void (*kwxlua_rt_pushvalue_fn)(struct lua_State *state, int index);
typedef void (*kwxlua_rt_pushlstring_fn)(struct lua_State *state, const char *value,
                                         size_t length);
typedef int (*kwxlua_rt_type_fn)(struct lua_State *state, int index);
typedef int (*kwxlua_rt_toboolean_fn)(struct lua_State *state, int index);
/* Both write through `out` and return 1 when the conversion succeeded. */
typedef int (*kwxlua_rt_tointeger_fn)(struct lua_State *state, int index, long long *out);
typedef int (*kwxlua_rt_tonumber_fn)(struct lua_State *state, int index, double *out);
typedef void *(*kwxlua_rt_touserdata_fn)(struct lua_State *state, int index);
typedef unsigned long long (*kwxlua_rt_rawlen_fn)(struct lua_State *state, int index);
typedef int (*kwxlua_rt_registry_index_fn)(void);
typedef void (*kwxlua_rt_rawgeti_fn)(struct lua_State *state, int index, long long n);
typedef void (*kwxlua_rt_rawget_fn)(struct lua_State *state, int index);
typedef void (*kwxlua_rt_rawset_fn)(struct lua_State *state, int index);
typedef int (*kwxlua_rt_getmetatable_fn)(struct lua_State *state, int index);
typedef int (*kwxlua_rt_setmetatable_fn)(struct lua_State *state, int index);
typedef void *(*kwxlua_rt_newuserdata_fn)(struct lua_State *state, size_t size);
/* Registry anchoring: `registry_ref` pops the value at `index` and returns a
** reference, or -2 (LUA_NOREF) when there is no value there. */
typedef int (*kwxlua_rt_registry_ref_fn)(struct lua_State *state, int index);
typedef void (*kwxlua_rt_registry_unref_fn)(struct lua_State *state, int reference);
/* lua_insert: moves the top value to `index`, shifting everything above it. */
typedef void (*kwxlua_rt_insert_fn)(struct lua_State *state, int index);
/* lua_next: one step of a raw table walk; pops the key, pushes key+value. */
typedef int (*kwxlua_rt_next_fn)(struct lua_State *state, int index);
/* lua_remove: remove the element at `index`. */
typedef void (*kwxlua_rt_remove_fn)(struct lua_State *state, int index);

#ifdef __cplusplus
}
#endif

#endif
