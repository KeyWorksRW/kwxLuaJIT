# Build the vendored upstream Lua releases into one executable behind a
# uniform, version-neutral C surface.
#
# Design (D1, proven in .private/symtest5/all5.sh): every upstream release
# exports the same C names, so at most one can be linked under its natural
# names.  Each release is therefore built twice:
#
#   pass 1  compile <dir>/src/*.c (minus lua.c and luac.c) untouched;
#           llvm-nm the objects and emit `#define <sym> <tag>_<sym>` per symbol
#           into <build>/lua_upstream/<tag>/lua_<tag>_rename.h
#   pass 2  recompile the same sources with -include <that header>
#
# Pass 1 must not be skipped: it is the only source of truth for that release's
# symbol set, and a single-pass build collides on the names versions share.
#
# The rename header is a build output and is never committed: a stale one
# silently mislinks two ABIs.
#
# Everything here is statically linked into ONE executable.  No .dll is created;
# a shared library per version would regress D1.

include_guard(GLOBAL)

# Per-version facts transcribed from each tree's own src/Makefile:
#
#   tag  dir        C std  major minor patch
#
# Compile definitions: each Makefile's MYCFLAGS is empty, and the plan scopes
# definitions to MYCFLAGS, so no -DLUA_* is applied.  The compat switches that
# the CFLAGS line carries (LUA_COMPAT_ALL for 5.2.4, LUA_COMPAT_5_2 for 5.3.6,
# LUA_COMPAT_5_3 for 5.4.9) are deliberately NOT applied here: they restore
# 5.1-era runtime names (unpack, loadstring, table.getn, bit32) inside 5.2+,
# which would contradict Phase 7's mandatory assumption that those names are
# absent above 5.1 and would blur which version's semantics Phase 9 measures.
# Each ABI therefore keeps its own true semantics.
#
# C_STANDARD follows the Makefile too: 5.1.5 is plain ISO C (C90), 5.2.4+ build
# with -std=gnu99.
set(KWXLUA_UPSTREAM_META_v51 "lua-5.1.5|90|5|1|5")
set(KWXLUA_UPSTREAM_META_v52 "lua-5.2.4|99|5|2|4")
set(KWXLUA_UPSTREAM_META_v53 "lua-5.3.6|99|5|3|6")
set(KWXLUA_UPSTREAM_META_v54 "lua-5.4.9|99|5|4|9")
set(KWXLUA_UPSTREAM_META_v55 "lua-5.5.1|99|5|5|1")

# The release version of each directory, shown in configure output so a mismatched
# tree is visible without reading CMakeCache.txt.
set(KWXLUA_UPSTREAM_RELEASE_v51 "5.1.5")
set(KWXLUA_UPSTREAM_RELEASE_v52 "5.2.4")
set(KWXLUA_UPSTREAM_RELEASE_v53 "5.3.6")
set(KWXLUA_UPSTREAM_RELEASE_v54 "5.4.9")
set(KWXLUA_UPSTREAM_RELEASE_v55 "5.5.1")

function(_kwxlua_upstream_meta tag out_list)
    if(NOT DEFINED KWXLUA_UPSTREAM_META_${tag})
        message(FATAL_ERROR "lua_upstream: no metadata for version tag '${tag}'")
    endif()
    string(REPLACE "|" ";" fields "${KWXLUA_UPSTREAM_META_${tag}}")
    set(${out_list} "${fields}" PARENT_SCOPE)
endfunction()

# ---------------------------------------------------------------------------
# kwx_add_lua_upstream(<version> <dir> <tag>)
#
# Creates for one vendored release:
#   lua_<tag>_plain    OBJECT library of pass-1 (unrenamed) objects
#   lua_<tag>_scan     custom target that produces lua_<tag>_rename.h
#   lua_<tag>_renamed  OBJECT library of pass-2 (renamed) objects
#   lua_<tag>_shim     OBJECT library holding this release's kwxlua_rt_* entries
#   luac<NN>           standalone compiler built from the unrenamed objects
# ---------------------------------------------------------------------------
function(kwx_add_lua_upstream version dir tag)
    _kwxlua_upstream_meta(${tag} meta)
    list(GET meta 0 meta_dir)
    list(GET meta 1 c_standard)
    list(GET meta 2 lua_major)
    list(GET meta 3 lua_minor)
    list(GET meta 4 lua_patch)

    if(NOT meta_dir STREQUAL dir)
        message(FATAL_ERROR "lua_upstream: ${tag} is '${meta_dir}', not '${dir}'")
    endif()
    if(NOT version STREQUAL dir)
        if(NOT DEFINED KWXLUA_UPSTREAM_RELEASE_${tag})
            message(FATAL_ERROR "lua_upstream: unknown release for ${tag}")
        endif()
        set(expected_release "${KWXLUA_UPSTREAM_RELEASE_${tag}}")
        if(NOT version STREQUAL expected_release)
            message(FATAL_ERROR
                "lua_upstream: ${tag} is release ${expected_release}, not ${version}")
        endif()
        message(STATUS "lua_upstream: ${tag} release ${version} in ${dir}")
    endif()

    set(source_dir "${KWXLUA_LUA_UPSTREAM_ROOT}/${dir}/src")
    if(NOT EXISTS "${source_dir}/lua.h" AND KWXLUA_FETCH_LUA_SOURCES)
        message(STATUS "lua_upstream: ${dir} sources missing; fetching")
        get_filename_component(repo_root "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/.." ABSOLUTE)
        execute_process(
            COMMAND "${CMAKE_COMMAND}"
                    "-DROOT=${repo_root}"
                    "-DVERSION=${version}"
                    -P "${repo_root}/tools/fetch-lua-sources.cmake"
            RESULT_VARIABLE fetch_result
            OUTPUT_VARIABLE fetch_output
            ERROR_VARIABLE fetch_output
        )
        message(STATUS "lua_upstream: ${fetch_output}")
        if(NOT fetch_result EQUAL 0)
            message(FATAL_ERROR
                "lua_upstream: fetching ${dir} failed (exit ${fetch_result})")
        endif()
    endif()
    if(NOT EXISTS "${source_dir}/lua.h")
        message(FATAL_ERROR
            "lua_upstream: ${source_dir}/lua.h is missing; run "
            "'cmake -P tools/fetch-lua-sources.cmake' or configure with "
            "-DKWXLUA_FETCH_LUA_SOURCES=ON")
    endif()

    # The vendored trees are never edited, so the source list is globbed at
    # configure time and CONFIGURE_DEPENDS re-globs only when files appear.
    file(GLOB upstream_sources CONFIGURE_DEPENDS "${source_dir}/*.c")
    # lua.c and luac.c each define main(); they are front ends, not library
    # sources.  luac.c is compiled separately for the luac<NN> tool.
    list(FILTER upstream_sources EXCLUDE REGEX "/lua\\.c$")
    list(FILTER upstream_sources EXCLUDE REGEX "/luac\\.c$")
    list(LENGTH upstream_sources upstream_source_count)
    if(upstream_source_count LESS 20)
        message(FATAL_ERROR
            "lua_upstream: only ${upstream_source_count} .c files under ${source_dir}")
    endif()

    set(work_dir "${CMAKE_BINARY_DIR}/lua_upstream/${tag}")
    file(MAKE_DIRECTORY "${work_dir}")
    set(rename_header "${work_dir}/lua_${tag}_rename.h")

    # Upstream Lua is not warning-clean under clang (a deliberate empty while
    # body in lauxlib.c, signed/unsigned comparisons elsewhere).  The files are
    # vendored and must not be edited, so warnings are silenced for these
    # targets only, keeping warnings in our own code visible.
    set(vendored_warning_options "")
    if(CMAKE_C_COMPILER_ID MATCHES "Clang|GNU")
        set(vendored_warning_options -w)
    endif()

    # ---- pass 1: compile untouched, then discover the defined global set -----
    add_library(lua_${tag}_plain OBJECT ${upstream_sources})
    set_target_properties(lua_${tag}_plain PROPERTIES
        C_STANDARD ${c_standard}
        C_STANDARD_REQUIRED ON
        C_EXTENSIONS OFF
    )
    target_include_directories(lua_${tag}_plain PRIVATE "${source_dir}")
    if(vendored_warning_options)
        target_compile_options(lua_${tag}_plain PRIVATE ${vendored_warning_options})
    endif()

    add_custom_command(
        OUTPUT "${rename_header}"
        COMMAND "${CMAKE_COMMAND}"
                "-DNM=${CMAKE_NM}"
                "-DTAG=${tag}"
                "-DOUT=${rename_header}"
                "-DOBJS=$<TARGET_OBJECTS:lua_${tag}_plain>"
                -P "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/lua_rename_scan.cmake"
        DEPENDS
            $<TARGET_OBJECTS:lua_${tag}_plain>
            "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/lua_rename_scan.cmake"
        COMMENT "kwxlua: pass 1, discovering ${tag} symbols"
        VERBATIM
    )
    add_custom_target(lua_${tag}_scan DEPENDS "${rename_header}")
    add_dependencies(lua_${tag}_scan lua_${tag}_plain)

    # ---- pass 2: recompile with the discovered names remapped -----------------
    add_library(lua_${tag}_renamed OBJECT ${upstream_sources})
    set_target_properties(lua_${tag}_renamed PROPERTIES
        C_STANDARD ${c_standard}
        C_STANDARD_REQUIRED ON
        C_EXTENSIONS OFF
    )
    target_include_directories(lua_${tag}_renamed PRIVATE "${source_dir}")
    if(vendored_warning_options)
        target_compile_options(lua_${tag}_renamed PRIVATE ${vendored_warning_options})
    endif()

    # Force-include the rename header.  -include is the Clang/GCC spelling and
    # is the primary path here; /FI is only a fallback for an MSVC build.
    if(MSVC)
        target_compile_options(lua_${tag}_renamed PRIVATE "/FI${rename_header}")
    else()
        target_compile_options(lua_${tag}_renamed PRIVATE
            "-include" "${rename_header}")
    endif()

    # Ninja does not treat -include as a dependency, so order pass 2 strictly
    # after the header exists rather than racing it on a clean build.
    add_dependencies(lua_${tag}_renamed lua_${tag}_scan)

    # ---- this release's compilation of the uniform shim ----------------------
    add_library(lua_${tag}_shim OBJECT "${KWXLUA_RT_SHIM_SOURCE}")
    set_target_properties(lua_${tag}_shim PROPERTIES
        C_STANDARD 99
        C_STANDARD_REQUIRED ON
        C_EXTENSIONS OFF
    )
    target_include_directories(lua_${tag}_shim PRIVATE
        "${source_dir}"
        "${KWXLUA_RT_INCLUDE_DIR}"
    )
    target_compile_definitions(lua_${tag}_shim PRIVATE
        KWXLUA_RT_TAG=${tag}
        KWXLUA_LUA_MAJOR=${lua_major}
        KWXLUA_LUA_MINOR=${lua_minor}
        KWXLUA_LUA_PATCH=${lua_patch}
    )
    if(vendored_warning_options)
        target_compile_options(lua_${tag}_shim PRIVATE ${vendored_warning_options})
    endif()
    if(MSVC)
        target_compile_options(lua_${tag}_shim PRIVATE "/FI${rename_header}")
    else()
        target_compile_options(lua_${tag}_shim PRIVATE "-include" "${rename_header}")
    endif()
    add_dependencies(lua_${tag}_shim lua_${tag}_scan)

    # ---- luac<NN>: standalone compiler from the unrenamed objects -----------
    # Not linked into kwxlua, and deliberately unrenamed so it behaves like the
    # stock tool.  5.1 keeps its disassembler in print.c, which is already part
    # of lua_<tag>_plain, so luac.c is the only extra source needed.
    add_executable(luac${lua_major}${lua_minor}
        "${source_dir}/luac.c"
        $<TARGET_OBJECTS:lua_${tag}_plain>
    )
    set_target_properties(luac${lua_major}${lua_minor} PROPERTIES
        C_STANDARD ${c_standard}
        C_STANDARD_REQUIRED ON
        C_EXTENSIONS OFF
    )
    target_include_directories(luac${lua_major}${lua_minor} PRIVATE "${source_dir}")
    if(vendored_warning_options)
        target_compile_options(luac${lua_major}${lua_minor} PRIVATE ${vendored_warning_options})
    endif()
    if(NOT WIN32)
        target_link_libraries(luac${lua_major}${lua_minor} PRIVATE m)
        if(NOT APPLE)
            target_link_libraries(luac${lua_major}${lua_minor} PRIVATE dl)
        endif()
    endif()
endfunction()

# ---------------------------------------------------------------------------
# kwx_add_lua_rt_static(<tag>...)
#
# Combines the selected releases' pass-2 objects and shim objects into the one
# ARCHIVE that crates/lua-host links: libkwxlua_rt_static.  CMake owns all C
# compilation, so Cargo must never recompile these sources.
#
# kwxlua_rt_all[] is generated here as a C file in the build tree, because it
# must list exactly the versions this configuration selected.
# ---------------------------------------------------------------------------
function(kwx_add_lua_rt_static)
    set(tags ${ARGN})
    list(LENGTH tags tag_count)

    set(table_entries "")
    set(table_declarations "")
    foreach(tag IN LISTS tags)
        string(APPEND table_entries "    &${tag}_kwxlua_rt,\n")
        string(APPEND table_declarations "extern const struct kwxlua_rt ${tag}_kwxlua_rt;\n")
    endforeach()

    set(table_source "${CMAKE_BINARY_DIR}/lua_upstream/kwxlua_rt_table.c")
    file(GENERATE OUTPUT "${table_source}" CONTENT
"/* Generated by cmake/lua_upstream.cmake. Build output; never committed. */
#include \"rt_table.h\"

${table_declarations}
const struct kwxlua_rt *const kwxlua_rt_all[] =
{
${table_entries}    NULL
};

const int kwxlua_rt_all_count = ${tag_count};
")

    add_library(kwxlua_rt_static STATIC "${table_source}")
    set_source_files_properties("${table_source}" PROPERTIES GENERATED TRUE)
    set_target_properties(kwxlua_rt_static PROPERTIES
        C_STANDARD 99
        C_STANDARD_REQUIRED ON
        C_EXTENSIONS OFF
        ARCHIVE_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/lib"
    )
    target_include_directories(kwxlua_rt_static PRIVATE "${KWXLUA_RT_INCLUDE_DIR}")
    target_compile_definitions(kwxlua_rt_static PRIVATE
        KWXLUA_RT_VERSIONS=${tag_count})

    foreach(tag IN LISTS tags)
        target_sources(kwxlua_rt_static PRIVATE
            $<TARGET_OBJECTS:lua_${tag}_renamed>
            $<TARGET_OBJECTS:lua_${tag}_shim>
        )
    endforeach()

    # Some releases need libm (math) and libdl (loadlib) off Windows.
    if(NOT WIN32)
        target_link_libraries(kwxlua_rt_static PUBLIC m)
        if(NOT APPLE)
            target_link_libraries(kwxlua_rt_static PUBLIC dl)
        endif()
    endif()
endfunction()
