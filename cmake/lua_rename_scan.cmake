# Pass 1 of the two-pass rename: discover the defined global symbols of one
# release's objects and emit `#define <sym> <tag>_<sym>` for each.
#
# Invoked as a `cmake -P` script by cmake/lua_upstream.cmake.  It reproduces the
# pipeline proven in .private/symtest5/all5.sh:
#
#   llvm-nm --defined-only --extern-only OBJECTS
#     | keep lines whose type column is one of T/D/B/R
#     | keep names matching ^[A-Za-z_][A-Za-z_0-9]*$
#     | sort -u
#
# Two details are load-bearing and must not be "simplified":
#
#   * --format=posix gives "<name> <type> <value> <size>" per symbol, so the
#     type column can be selected positionally.  llvm-nm's default format puts
#     the object filename on its own line, which makes a naive regex over the
#     whole output match path fragments ("src", "Release", "T") and emit
#     #defines for them that corrupt the header.
#   * The identifier filter drops COFF's synthetic `.refptr.<name>` symbols,
#     which are not valid C identifiers; #define-ing one is a hard C error.
#
# Inputs:  NM   - path to llvm-nm (or any nm honouring these options)
#          TAG  - symbol prefix, e.g. v51
#          OUT  - path of the header to write
#          OBJS - semicolon-separated list of pass-1 object files

if(NOT DEFINED NM OR NOT DEFINED TAG OR NOT DEFINED OUT OR NOT DEFINED OBJS)
    message(FATAL_ERROR "lua_rename_scan: NM, TAG, OUT and OBJS are all required")
endif()

execute_process(
    COMMAND "${NM}" --defined-only --extern-only --format=posix ${OBJS}
    OUTPUT_VARIABLE nm_output
    RESULT_VARIABLE nm_result
    OUTPUT_STRIP_TRAILING_WHITESPACE
)
if(NOT nm_result EQUAL 0)
    message(FATAL_ERROR "lua_rename_scan: '${NM}' failed with ${nm_result}")
endif()

# Normalise line endings: this runs on Windows, where the toolchain may emit CRLF.
string(REPLACE "\r\n" "\n" nm_output "${nm_output}")
string(REPLACE "\n" ";" nm_lines "${nm_output}")

set(discovered_names "")
foreach(nm_line IN LISTS nm_lines)
    if(nm_line STREQUAL "")
        continue()
    endif()

    # "<name> <type> <value> <size>"; ignore the "file:" and "archive:" headers.
    if(NOT nm_line MATCHES "^([^ \t]+)[ \t]+([A-Za-z])[ \t]+[^ \t]+[ \t]+[^ \t]+[ \t]*$")
        continue()
    endif()

    set(symbol_name "${CMAKE_MATCH_1}")
    set(symbol_type "${CMAKE_MATCH_2}")

    if(NOT symbol_type MATCHES "^[TDBR]$")
        continue()
    endif()
    if(NOT symbol_name MATCHES "^[A-Za-z_][A-Za-z_0-9]*$")
        continue()
    endif()

    list(APPEND discovered_names "${symbol_name}")
endforeach()

list(SORT discovered_names)
list(REMOVE_DUPLICATES discovered_names)
list(LENGTH discovered_names symbol_count)

set(header_text "")
foreach(symbol_name IN LISTS discovered_names)
    string(APPEND header_text "#define ${symbol_name} ${TAG}_${symbol_name}\n")
endforeach()

# Write only when the content changes: Ninja treats a rewritten file as stale and
# would rebuild every pass-2 object on every build.  Comparing first keeps the
# rename header a genuine build input rather than an unconditional timestamp bump.
set(previous_text "")
if(EXISTS "${OUT}")
    file(READ "${OUT}" previous_text)
endif()
if(NOT previous_text STREQUAL header_text)
    file(WRITE "${OUT}" "${header_text}")
endif()

message(STATUS "kwxlua ${TAG}: ${symbol_count} renamed symbols -> ${OUT}")
