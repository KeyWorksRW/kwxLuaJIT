# Fetch and extract the five unmodified upstream Lua releases under external/lua/.
#
# This is the cross-platform implementation of the old PowerShell fetch script:
# it runs with any CMake installation (`cmake -P`) and is invoked automatically
# by cmake/lua_upstream.cmake when a selected release tree is missing.
#
# For each entry in external/lua/VERSIONS.toml:
#   * skip an already-extracted tree whose src/lua.h reports the expected release,
#   * otherwise download the tarball into external/lua/dl/ and verify its SHA-256,
#   * extract it into a staging directory, move the single top-level tree to
#     external/lua/<dir>, then delete the archive and staging directory.
#
# The digests are the contract. A download whose hash does not match is
# discarded and reported as a failure; no substitute version or mirror is used.
#
# Usage:
#   cmake -P tools/fetch-lua-sources.cmake
#   cmake -DVERSION=5.1.5 -P tools/fetch-lua-sources.cmake
#   cmake -DROOT=/path/to/kwxLuaJIT -P tools/fetch-lua-sources.cmake

cmake_minimum_required(VERSION 3.30)

get_filename_component(_default_root "${CMAKE_CURRENT_LIST_DIR}/.." ABSOLUTE)
if(NOT DEFINED ROOT OR ROOT STREQUAL "")
    set(ROOT "${_default_root}")
endif()
if(NOT DEFINED VERSION)
    set(VERSION "")
endif()

set(lua_root "${ROOT}/external/lua")
set(manifest "${lua_root}/VERSIONS.toml")

if(NOT EXISTS "${manifest}")
    message(FATAL_ERROR "fetch-lua-sources: manifest not found: ${manifest}")
endif()

# Parse the flat [[lua]] array of tables. VERSIONS.toml only contains string and
# integer scalars, so no external TOML parser is needed.
function(_kwxlua_read_versions_toml manifest out_entries)
    file(STRINGS "${manifest}" lines)
    set(entries "")
    set(have_entry FALSE)
    set(cur_version "")
    set(cur_url "")
    set(cur_sha256 "")
    set(cur_dir "")

    foreach(line IN LISTS lines)
        string(STRIP "${line}" text)
        if(text STREQUAL "" OR text MATCHES "^#")
            continue()
        endif()

        if(text STREQUAL "[[lua]]")
            if(have_entry)
                list(APPEND entries
                    "${cur_version}|${cur_url}|${cur_sha256}|${cur_dir}")
            endif()
            set(have_entry TRUE)
            set(cur_version "")
            set(cur_url "")
            set(cur_sha256 "")
            set(cur_dir "")
            continue()
        endif()

        if(have_entry AND text MATCHES "^([A-Za-z_][A-Za-z0-9_]*)[ \t]*=[ \t]*(.*)$")
            set(key "${CMAKE_MATCH_1}")
            set(val "${CMAKE_MATCH_2}")
            string(REGEX REPLACE "[ \t]+#.*$" "" val "${val}")
            string(STRIP "${val}" val)
            if(val MATCHES "^\"(.*)\"$")
                set(val "${CMAKE_MATCH_1}")
            endif()

            if(key STREQUAL "version")
                set(cur_version "${val}")
            elseif(key STREQUAL "url")
                set(cur_url "${val}")
            elseif(key STREQUAL "sha256")
                set(cur_sha256 "${val}")
            elseif(key STREQUAL "dir")
                set(cur_dir "${val}")
            endif()
        endif()
    endforeach()

    if(have_entry)
        list(APPEND entries "${cur_version}|${cur_url}|${cur_sha256}|${cur_dir}")
    endif()

    set(${out_entries} "${entries}" PARENT_SCOPE)
endfunction()

# Extract the release string from a Lua src/lua.h header. Handles the 5.5
# *_N macros, the 5.2-5.4 quoted macros, and the 5.1 LUA_RELEASE literal.
function(_kwxlua_header_release header out_release)
    set(release "")
    if(EXISTS "${header}")
        file(READ "${header}" text)

        if(release STREQUAL "" AND text MATCHES "LUA_VERSION_MAJOR_N[ \t]+([0-9]+)")
            set(maj "${CMAKE_MATCH_1}")
            if(text MATCHES "LUA_VERSION_MINOR_N[ \t]+([0-9]+)")
                set(min "${CMAKE_MATCH_1}")
                if(text MATCHES "LUA_VERSION_RELEASE_N[ \t]+([0-9]+)")
                    set(rev "${CMAKE_MATCH_1}")
                    set(release "${maj}.${min}.${rev}")
                endif()
            endif()
        endif()

        if(release STREQUAL "")
            if(text MATCHES "LUA_VERSION_MAJOR[ \t]+\"([0-9]+)\"")
                set(maj "${CMAKE_MATCH_1}")
                if(text MATCHES "LUA_VERSION_MINOR[ \t]+\"([0-9]+)\"")
                    set(min "${CMAKE_MATCH_1}")
                    if(text MATCHES "LUA_VERSION_RELEASE[ \t]+\"([0-9]+)\"")
                        set(rev "${CMAKE_MATCH_1}")
                        set(release "${maj}.${min}.${rev}")
                    endif()
                endif()
            endif()
        endif()

        if(release STREQUAL "")
            if(text MATCHES "LUA_RELEASE[ \t]+\"Lua ([0-9]+\\.[0-9]+\\.[0-9]+)\"")
                set(release "${CMAKE_MATCH_1}")
            endif()
        endif()
    endif()

    set(${out_release} "${release}" PARENT_SCOPE)
endfunction()

_kwxlua_read_versions_toml("${manifest}" entries)
if(NOT entries)
    message(FATAL_ERROR "fetch-lua-sources: no [[lua]] entries in ${manifest}")
endif()

set(download_dir "${lua_root}/dl")
file(MAKE_DIRECTORY "${download_dir}")

set(failures 0)
set(fetched 0)
set(skipped 0)
set(total 0)

foreach(entry IN LISTS entries)
    string(REPLACE "|" ";" fields "${entry}")
    list(GET fields 0 version)
    list(GET fields 1 url)
    list(GET fields 2 sha256)
    list(GET fields 3 dir)

    if(NOT VERSION STREQUAL "" AND NOT version STREQUAL VERSION)
        continue()
    endif()
    math(EXPR total "${total} + 1")

    set(target "${lua_root}/${dir}")
    set(header "${target}/src/lua.h")
    _kwxlua_header_release("${header}" present)

    if(present STREQUAL version)
        message(STATUS "SKIP   ${dir} (already extracted, src/lua.h reports ${version})")
        math(EXPR skipped "${skipped} + 1")
        continue()
    elseif(EXISTS "${target}")
        message(STATUS "WARN   ${dir} exists but src/lua.h reports '${present}'; re-extracting")
    endif()

    get_filename_component(archive_name "${url}" NAME)
    set(archive "${download_dir}/${archive_name}")
    file(REMOVE "${archive}")

    message(STATUS "FETCH  ${dir} <- ${url}")
    set(downloaded FALSE)
    foreach(attempt RANGE 1 3)
        file(DOWNLOAD "${url}" "${archive}"
            EXPECTED_HASH "SHA256=${sha256}"
            TLS_VERIFY ON
            TIMEOUT 180
            STATUS dl_status)
        list(GET dl_status 0 dl_code)
        list(GET dl_status 1 dl_error)
        if(dl_code EQUAL 0)
            set(downloaded TRUE)
            break()
        endif()

        message(STATUS "       attempt ${attempt}/3 failed: ${dl_error}")
        file(REMOVE "${archive}")
        if(attempt LESS 3)
            execute_process(COMMAND "${CMAKE_COMMAND}" -E sleep 2)
        endif()
    endforeach()

    if(NOT downloaded)
        message(STATUS "FAIL   ${dir}: download failed after 3 attempts")
        math(EXPR failures "${failures} + 1")
        continue()
    endif()
    message(STATUS "OK     ${dir}: sha256 verified")

    set(stage "${download_dir}/stage-${dir}")
    file(REMOVE_RECURSE "${stage}")
    file(MAKE_DIRECTORY "${stage}")
    file(ARCHIVE_EXTRACT INPUT "${archive}" DESTINATION "${stage}")

    file(GLOB children "${stage}/*")
    list(LENGTH children child_count)
    if(NOT child_count EQUAL 1)
        message(STATUS "FAIL   ${dir}: expected a single top-level directory after extraction")
        file(REMOVE_RECURSE "${stage}")
        file(REMOVE "${archive}")
        math(EXPR failures "${failures} + 1")
        continue()
    endif()

    get_filename_component(extracted_name "${children}" NAME)
    if(NOT extracted_name STREQUAL dir)
        message(STATUS "FAIL   ${dir}: expected top-level '${dir}', found '${extracted_name}'")
        file(REMOVE_RECURSE "${stage}")
        file(REMOVE "${archive}")
        math(EXPR failures "${failures} + 1")
        continue()
    endif()

    file(REMOVE_RECURSE "${target}")
    file(RENAME "${children}" "${target}")
    file(REMOVE_RECURSE "${stage}")
    file(REMOVE "${archive}")

    if(NOT EXISTS "${target}/src/lua.h")
        message(STATUS "FAIL   ${dir}: extracted tree has no src/lua.h")
        math(EXPR failures "${failures} + 1")
        continue()
    endif()

    message(STATUS "EXTRACT ${dir} -> external/lua/${dir}")
    math(EXPR fetched "${fetched} + 1")
endforeach()

message(STATUS "")
if(failures GREATER 0)
    message(FATAL_ERROR
        "FETCH FAILED: ${failures} of ${total} archive(s) failed")
endif()

message(STATUS
    "FETCH COMPLETE: ${fetched} extracted, ${skipped} already present, ${total} total")
