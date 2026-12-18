# CMake 3.30 required for FetchContent performance improvements (CMP0168)
cmake_minimum_required(VERSION 3.30)

string(TIMESTAMP YEAR "%y")
string(TIMESTAMP DOY "%j")
string(TIMESTAMP PROJECT_YEAR "%Y")
math(EXPR BUILD_NUM "${YEAR}%100 * 1000 + ${DOY}")

set(PROJECT_VERSION_MAJOR 0)
set(PROJECT_VERSION_MINOR 1)
set(PROJECT_VERSION_PATCH 0)
set(PROJECT_VERSION_BUILD ${BUILD_NUM})
set(PROJECT_VERSION_YEAR ${PROJECT_YEAR})

# Even though the repository is called kwxLuaJIT, we want the executable to be just kwxlua to save typing.
project(kwxlua
    LANGUAGES C CXX
    VERSION ${PROJECT_VERSION_MAJOR}.${PROJECT_VERSION_MINOR}.${PROJECT_VERSION_PATCH}.${PROJECT_VERSION_BUILD}
    DESCRIPTION "Lua scripting for wxWidgets: LuaJIT or upstream Lua 5.1-5.5 backends"
    HOMEPAGE_URL "https://github.com/Randalphwa/wxLuaJit-dev"
)

# ###################### General Settings #######################
set(CMAKE_CXX_STANDARD 23)
set(CMAKE_CXX_STANDARD_REQUIRED True)
set(CMAKE_CXX_EXTENSIONS OFF)

# ###################### sccache #######################
find_program(SCCACHE_PROGRAM sccache)
if(SCCACHE_PROGRAM)
    message(STATUS "sccache found: ${SCCACHE_PROGRAM}")
    set(CMAKE_C_COMPILER_LAUNCHER "${SCCACHE_PROGRAM}")
    set(CMAKE_CXX_COMPILER_LAUNCHER "${SCCACHE_PROGRAM}")
else()
    message(STATUS "sccache not found; building without a compiler cache")
endif()

# ###################### Options #######################

# Which Lua implementation the executable embeds.
#
#   luajit  the vendored LuaJIT tree (external/luaJIT), unchanged behaviour
#   5.1 .. 5.5  exactly one vendored upstream release
#   all     all five upstream releases, each with renamed symbols (default)
#
# Every non-luajit choice still produces exactly one executable with no .dll.
set(KWXLUA_LUA_IMPL "all" CACHE STRING
    "Lua implementation to embed: luajit | 5.1 | 5.2 | 5.3 | 5.4 | 5.5 | all")
set_property(CACHE KWXLUA_LUA_IMPL PROPERTY STRINGS
    luajit 5.1 5.2 5.3 5.4 5.5 all)

# Use the published prebuilt kwxFFI + wxWidgets bundle instead of fetching and
# compiling them from source. Set to OFF to build from source, or to the path
# of an already-extracted bundle to skip the download. kwxFFI publishes no
# macOS or Linux bundle, so the default is OFF on those platforms.
if(WIN32)
    option(KWXFFI_USE_PREBUILT "Use the prebuilt kwxFFI + wxWidgets bundle" ON)
else()
    option(KWXFFI_USE_PREBUILT "Use the prebuilt kwxFFI + wxWidgets bundle" OFF)
endif()

# Download missing upstream Lua release trees (external/lua/lua-5.x/) at
# configure time using the portable tools/fetch-lua-sources.cmake script.
option(KWXLUA_FETCH_LUA_SOURCES "Fetch missing upstream Lua sources automatically" ON)

# Only generate compile_commands.json for local development
if(NOT DEFINED ENV{CI})
    # creates a compile_commands.json file in the build directory, suitable for clangd
    set(CMAKE_EXPORT_COMPILE_COMMANDS ON)
endif()

# ###################### sccache support #######################
find_program(SCCACHE_PROGRAM sccache)

if(SCCACHE_PROGRAM)
    message(STATUS "Using sccache: ${SCCACHE_PROGRAM}")
    set(CMAKE_C_COMPILER_LAUNCHER "${SCCACHE_PROGRAM}")
    set(CMAKE_CXX_COMPILER_LAUNCHER "${SCCACHE_PROGRAM}")
endif()

# ###################### LuaJIT #######################
add_subdirectory(external)

# ###################### Vendored upstream Lua 5.1-5.5 #######################
# cmake/lua_upstream.cmake builds the selected upstream releases with every
# global symbol renamed to <tag>_<sym>, plus one compilation of src/rt_shim.c
# per release exposing the version-neutral kwxlua_rt_* surface.  Everything is
# static: one executable, no Lua DLL.
set(KWXLUA_LUA_UPSTREAM_ROOT "${CMAKE_CURRENT_SOURCE_DIR}/external/lua")
set(KWXLUA_RT_INCLUDE_DIR "${CMAKE_CURRENT_SOURCE_DIR}/src")
set(KWXLUA_RT_SHIM_SOURCE "${CMAKE_CURRENT_SOURCE_DIR}/src/rt_shim.c")
include(cmake/lua_upstream.cmake)

# Translate KWXLUA_LUA_IMPL into the list of version tags to build.  An empty
# list means the vendored LuaJIT tree is the only implementation.
set(KWXLUA_IMPL_TAGS "")
if(KWXLUA_LUA_IMPL STREQUAL "all")
    set(KWXLUA_IMPL_TAGS v51 v52 v53 v54 v55)
elseif(KWXLUA_LUA_IMPL STREQUAL "5.1")
    set(KWXLUA_IMPL_TAGS v51)
elseif(KWXLUA_LUA_IMPL STREQUAL "5.2")
    set(KWXLUA_IMPL_TAGS v52)
elseif(KWXLUA_LUA_IMPL STREQUAL "5.3")
    set(KWXLUA_IMPL_TAGS v53)
elseif(KWXLUA_LUA_IMPL STREQUAL "5.4")
    set(KWXLUA_IMPL_TAGS v54)
elseif(KWXLUA_LUA_IMPL STREQUAL "5.5")
    set(KWXLUA_IMPL_TAGS v55)
elseif(KWXLUA_LUA_IMPL STREQUAL "luajit")
    # Nothing to add: external/ already provides the luajit target.
else()
    message(FATAL_ERROR
        "KWXLUA_LUA_IMPL='${KWXLUA_LUA_IMPL}' is not one of luajit 5.1 5.2 5.3 5.4 5.5 all")
endif()

foreach(tag IN LISTS KWXLUA_IMPL_TAGS)
    _kwxlua_upstream_meta(${tag} meta)
    list(GET meta 0 impl_dir)
    # <version> carries the release string, <dir> the extracted directory name.
    set(impl_release "${KWXLUA_UPSTREAM_RELEASE_${tag}}")
    kwx_add_lua_upstream("${impl_release}" "${impl_dir}" "${tag}")
endforeach()

if(KWXLUA_IMPL_TAGS)
    kwx_add_lua_rt_static(${KWXLUA_IMPL_TAGS})
    message(STATUS "kwxlua: upstream Lua ABIs compiled in: ${KWXLUA_IMPL_TAGS}")
endif()

# ###################### kwxFFI/wxWidgets via FetchContent #######################
include(FetchContent)

# Suppress verbose FetchContent git output (CMake 3.30+)
set(FETCHCONTENT_QUIET ON)

#-----------------------------------------------------------------------------
# Download the prebuilt bundle for this toolchain lane when KWXFFI_USE_PREBUILT
# is the boolean ON (the default) rather than a path to an extracted bundle.
#-----------------------------------------------------------------------------
if(KWXFFI_USE_PREBUILT MATCHES "^([Oo][Nn]|[Tt][Rr][Uu][Ee]|[Yy][Ee][Ss]|1)$")
    if(MSVC OR CMAKE_CXX_SIMULATE_ID STREQUAL "MSVC")
        set(kwxffi_prebuilt_lane win-msvc)
    else()
        set(kwxffi_prebuilt_lane win-clang)
    endif()
    message(STATUS "Downloading prebuilt kwxFFI bundle (${kwxffi_prebuilt_lane}) ...")
    FetchContent_Declare(kwxffi_prebuilt
        URL https://github.com/KeyWorksRW/kwxFFI/releases/download/kwxffi-${kwxffi_prebuilt_lane}-latest/kwxffi-${kwxffi_prebuilt_lane}-Release.tar.xz
        DOWNLOAD_NO_PROGRESS TRUE
    )
    FetchContent_MakeAvailable(kwxffi_prebuilt)
    set(KWXFFI_USE_PREBUILT "${kwxffi_prebuilt_SOURCE_DIR}" CACHE PATH
        "Extracted prebuilt kwxFFI + wxWidgets tree" FORCE)
endif()

# kwxFFI must be built as a STATIC library for the WHOLE_ARCHIVE approach.
# Force OFF to prevent stale cache from overriding.
set(KWXFFI_BUILD_SHARED OFF CACHE BOOL "Build kwxFFI as shared library" FORCE)

message(STATUS "Fetching kwxFFI and wxWidgets (this may take awhile) ...")

FetchContent_Declare(
    kwxFFI
    # TEMPORARY: use the local sibling checkout so source changes show up immediately.
    SOURCE_DIR ${CMAKE_CURRENT_SOURCE_DIR}/../kwxFFI
    GIT_TAG origin/main
    GIT_SHALLOW TRUE
    UPDATE_DISCONNECTED FALSE
)

message(NOTICE "Configuring kwxFFI...")

FetchContent_MakeAvailable(kwxFFI)

message(NOTICE "kwxFFI has been fetched and configured.")
message(STATUS "kwxFFI sources: ${kwxFFI_SOURCE_DIR}")

# ###################### kwxgen — lua wrapper generator #######################

# disabled until the new kwxgen repository is ready
# include (cmake/kwxgen.cmake)

# Define wxWidgets paths (kwxFFI fetches wxWidgets as a subdependency)
if(KWXFFI_USE_PREBUILT)
    set(WX_SRC_DIR "${wxWidgets_SOURCE_DIR}")
    set(WX_BUILD_DIR "${wxWidgets_BUILD_DIR}")
else()
    set(WX_SRC_DIR ${CMAKE_BINARY_DIR}/_deps/wxwidgets-src)
    set(WX_BUILD_DIR ${CMAKE_BINARY_DIR}/_deps/wxwidgets-build)
    if(WIN32)
        set(WX_LIB_DIR "${WX_BUILD_DIR}/lib/vc_x64_lib")
    endif()
endif()
message(STATUS "wxWidgets sources: ${WX_SRC_DIR}")
message(STATUS "wxWidgets build: ${WX_BUILD_DIR}")

# ###################### wxLuaJit Executable #######################
set(KWXLUA_SOURCES
    src/main.cpp
)

# Add Windows resource file for manifest and version info
if(WIN32)
    list(APPEND KWXLUA_SOURCES src/kwxlua.rc)
endif()

add_executable(kwxlua ${KWXLUA_SOURCES})

# ###################### Embed Lua Modules as Bytecode #######################
# Compiles all Lua source (generated wx/*_gen.lua + manual lua/wx/*.lua) into
# LuaJIT bytecode embedded in a single C file. Each module defines a
# luaJIT_BC_<modname> symbol with __declspec(dllexport), so LuaJIT's require()
# finds them via GetProcAddress/dlsym at runtime. No external .lua files or
# DLLs are needed — everything is baked into the executable.

set(LUA_BC_DIR "${CMAKE_BINARY_DIR}/lua_bytecode")
set(LUA_EMBEDDED_C "${LUA_BC_DIR}/embedded_modules.c")

# Glob all .lua files so ANY change (generated or manual) triggers bytecode rebuild.
# CMAKE_CONFIGURE_DEPENDS on the directories ensures CMake reconfigures when
# files are added or removed (e.g. kwxgen emits a new *_gen.lua).
file(GLOB WX_GEN_LUA_FILES "${CMAKE_SOURCE_DIR}/wx/*.lua")
file(GLOB MANUAL_LUA_FILES "${CMAKE_SOURCE_DIR}/lua/wx/*.lua")
set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS
    "${CMAKE_SOURCE_DIR}/wx"
    "${CMAKE_SOURCE_DIR}/lua/wx"
)

# add_custom_target (with ALL) always runs on every build, unlike
# add_custom_command(OUTPUT) which only runs when file timestamps are stale.
# BYPRODUCTS tells Ninja that ${LUA_EMBEDDED_C} is produced here so it can
# satisfy target_sources() below without a separate add_custom_command.
# When kwxgen is re-enabled, replace this target with the real kwxgen target
# and restore add_custom_command(OUTPUT ...) with kwxgen as a DEPENDS entry.
add_custom_target(compile_lua_bytecode ALL
    COMMAND ${CMAKE_COMMAND}
    -DLUAJIT_EXE=$<TARGET_FILE:luajit_exe>
    -DLUAJIT_JIT_DIR=${CMAKE_SOURCE_DIR}/external/luaJIT/src
    -DWX_SRC_DIR=${CMAKE_SOURCE_DIR}/wx
    -DLUA_SRC_DIR=${CMAKE_SOURCE_DIR}/lua
    -DOUT_DIR=${LUA_BC_DIR}
    -DCOMBINED_OUTPUT=${LUA_EMBEDDED_C}
    -P ${CMAKE_SOURCE_DIR}/cmake/compile_lua_bytecode.cmake
    BYPRODUCTS ${LUA_EMBEDDED_C}
    DEPENDS luajit_exe
    COMMENT "Compiling Lua modules to embedded bytecode"
    VERBATIM
)
add_dependencies(kwxlua compile_lua_bytecode)

target_sources(kwxlua PRIVATE ${LUA_EMBEDDED_C})

# Platform-specific symbol export files — expose kwxFFI symbols in the exe's
# dynamic export table so LuaJIT ffi.C can find them at runtime.
# Files are generated by: kwxgen generate --exports
if(WIN32)
    if(MSVC)
        target_link_options(kwxlua PRIVATE "/DEF:${CMAKE_SOURCE_DIR}/wx/kwxffi_exports.def")
    else()
        # MinGW lld: pass .def file as a direct linker input (recognized by extension).
        # Neither --def nor --input-def are supported; the file must be a raw argument.
        target_link_options(kwxlua PRIVATE "${CMAKE_SOURCE_DIR}/wx/kwxffi_exports.def")
    endif()
elseif(APPLE)
    target_link_options(kwxlua PRIVATE
        -Wl,-exported_symbols_list,${CMAKE_SOURCE_DIR}/wx/kwxffi_exports.exp)
elseif(UNIX)
    target_link_options(kwxlua PRIVATE
        -Wl,--version-script=${CMAKE_SOURCE_DIR}/wx/kwxffi_exports.map)
endif()

target_compile_definitions(kwxlua PRIVATE KWXAPP_EXPORTS)

target_include_directories(kwxlua PRIVATE
    ${LUAJIT_INCLUDE_DIR}
    ${LUAJIT_BUILD_INCLUDE_DIR}
    ${CMAKE_SOURCE_DIR}/src
    ${kwxFFI_SOURCE_DIR}/include
    ${WX_SRC_DIR}/include
)

# Platform-specific wxWidgets setup.h include
if(WIN32)
    target_include_directories(kwxlua PRIVATE
        ${WX_LIB_DIR}/mswu
    )
elseif(APPLE)
    target_include_directories(kwxlua PRIVATE
        ${WX_BUILD_DIR}/lib/osx_cocoa-unicode-static
    )
elseif(UNIX)
    target_include_directories(kwxlua PRIVATE
        ${WX_BUILD_DIR}/lib/gtk3_unixu-3.3/include
    )
else()
    message(FATAL_ERROR "Unsupported platform: Only WIN32, APPLE, or UNIX are supported.")
endif()

# Link against LuaJIT and kwxFFI. All wxWidgets libraries are pulled in
# transitively via kwxFFI's INTERFACE_LINK_LIBRARIES — no need to list them
# explicitly (mirrors the kwxGO pattern in cmake/functions.cmake).
# WHOLE_ARCHIVE is required so ALL kwxFFI symbols land in the exe for
# LuaJIT ffi.C to resolve via GetProcAddress/dlsym at runtime.
target_link_libraries(kwxlua PRIVATE
    luajit
    $<LINK_LIBRARY:WHOLE_ARCHIVE,kwxFFI>
)

# In prebuilt mode the imported kwxFFI target only carries oleacc and uuid from
# the Windows system libraries; a source build gets the rest from wxWidgets'
# own PUBLIC link interface, so list the system libraries wxWidgets calls into
# here to keep the clang-lane bundle linkable.
if(WIN32 AND KWXFFI_USE_PREBUILT)
    target_link_libraries(kwxlua PRIVATE
        gdiplus msimg32 comctl32 uxtheme winspool winmm shell32 comdlg32
        advapi32 ws2_32 shlwapi version opengl32 rpcrt4 winhttp windowscodecs
        wininet gdi32 user32 ole32 oleaut32
    )
endif()

# The upstream ABIs are additional content of the same executable, never a
# replacement for the LuaJIT entry point yet: src/main.cpp still hosts the CLI
# and is only replaced in Phase 4.  Adding the renamed upstream objects cannot
# collide with LuaJIT, whose lua_* exports are unrenamed and untouched here.
# WHOLE_ARCHIVE keeps every ABI's kwxlua_rt_* entries in the image so
# kwxlua_rt_all[] is fully populated even though src/main.cpp does not call it.
if(KWXLUA_IMPL_TAGS)
    target_link_libraries(kwxlua PRIVATE
        $<LINK_LIBRARY:WHOLE_ARCHIVE,kwxlua_rt_static>
    )
    # rt_shim.h / rt_table.h live in src/, already an include dir for kwxlua.
endif()

# ENABLE_EXPORTS: causes CMake to generate an import lib alongside the exe
# (Windows) and ensures the dynamic export table is populated — required for
# LuaJIT ffi.C to resolve symbols via GetProcAddress/dlsym at runtime.
set_target_properties(kwxlua PROPERTIES
    ENABLE_EXPORTS TRUE
    RUNTIME_OUTPUT_DIRECTORY "${CMAKE_SOURCE_DIR}/bin"
    RUNTIME_OUTPUT_DIRECTORY_DEBUG "${CMAKE_SOURCE_DIR}/bin/Debug"
    RUNTIME_OUTPUT_DIRECTORY_RELEASE "${CMAKE_SOURCE_DIR}/bin/Release"
    RUNTIME_OUTPUT_DIRECTORY_RELWITHDEBINFO "${CMAKE_SOURCE_DIR}/bin/RelWithDebInfo"
)
