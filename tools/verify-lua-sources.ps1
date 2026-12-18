#requires -Version 7.0
<#
.SYNOPSIS
    Verify that the five vendored upstream Lua trees are present and report the expected release.

.DESCRIPTION
    For each version in external/lua/VERSIONS.toml this script:

      1. confirms external/lua/<dir>/src/lua.h exists,
      2. parses LUA_VERSION_MAJOR / LUA_VERSION_MINOR / LUA_VERSION_RELEASE (the 5.3+ form)
         or LUA_RELEASE (the 5.1/5.2 form),
      3. compares the reported release to the version in the manifest,
      4. confirms LUA_VERSION_NUM matches api_level when the header defines it.

    It also confirms that the unpacked tree still carries the sources the later phases
    consume (lapi.c, lua.h, luaconf.h) and that external/LuaJIT/ was not touched.

    Exit code: 0 when every tree verifies, 1 otherwise.

.PARAMETER Root
    Repository root. Defaults to the parent of this script's directory.

.EXAMPLE
    pwsh -NoProfile -ExecutionPolicy Bypass -File tools\verify-lua-sources.ps1
#>

[CmdletBinding()]
param(
    [string] $Root = (Split-Path -Parent $PSScriptRoot)
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$luaRoot = Join-Path $Root 'external/lua'
$manifestPath = Join-Path $luaRoot 'VERSIONS.toml'

if (-not (Test-Path -LiteralPath $manifestPath)) {
    Write-Host ('FAIL: manifest not found: {0}' -f $manifestPath)
    exit 1
}

# Minimal [[lua]] table reader: VERSIONS.toml is a flat array of tables with string and
# integer scalars, so a full TOML parser is unnecessary and a dependency is undesirable.
$entries = @()
$current = $null
foreach ($line in Get-Content -LiteralPath $manifestPath) {
    $trimmed = $line.Trim()
    if ($trimmed -eq '' -or $trimmed.StartsWith('#')) { continue }
    if ($trimmed -eq '[[lua]]') {
        if ($null -ne $current) { $entries += $current }
        $current = @{}
        continue
    }
    if ($null -eq $current) { continue }
    if ($trimmed -match '^([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.+)$') {
        $key = $Matches[1]
        $raw = $Matches[2].Trim()
        if ($raw.StartsWith('"') -and $raw.EndsWith('"')) {
            $current[$key] = $raw.Trim('"')
        }
        else {
            $n = 0
            if ([int]::TryParse($raw, [ref] $n)) { $current[$key] = $n } else { $current[$key] = $raw }
        }
    }
}
if ($null -ne $current) { $entries += $current }

if ($entries.Count -ne 5) {
    Write-Host ('FAIL: expected 5 [[lua]] entries in VERSIONS.toml, found {0}' -f $entries.Count)
    exit 1
}

function Get-LuaRelease {
    param([string] $Text)

    # 5.5+ : #define LUA_VERSION_MAJOR_N 5 / LUA_VERSION_MINOR_N 5 / LUA_VERSION_RELEASE_N 1
    # (the quoted forms are built from these with LUAI_TOSTR, so they are not literals)
    $maj = [regex]::Match($Text, 'LUA_VERSION_MAJOR_N\s+(\d+)')
    $min = [regex]::Match($Text, 'LUA_VERSION_MINOR_N\s+(\d+)')
    $rev = [regex]::Match($Text, 'LUA_VERSION_RELEASE_N\s+(\d+)')
    if ($maj.Success -and $min.Success -and $rev.Success) {
        return ('{0}.{1}.{2}' -f $maj.Groups[1].Value, $min.Groups[1].Value, $rev.Groups[1].Value)
    }

    # 5.2 - 5.4 : #define LUA_VERSION_MAJOR "5" / LUA_VERSION_MINOR "4" / LUA_VERSION_RELEASE "9"
    $maj = [regex]::Match($Text, 'LUA_VERSION_MAJOR\s+"(\d+)"')
    $min = [regex]::Match($Text, 'LUA_VERSION_MINOR\s+"(\d+)"')
    $rev = [regex]::Match($Text, 'LUA_VERSION_RELEASE\s+"(\d+)"')
    if ($maj.Success -and $min.Success -and $rev.Success) {
        return ('{0}.{1}.{2}' -f $maj.Groups[1].Value, $min.Groups[1].Value, $rev.Groups[1].Value)
    }

    # 5.1 : #define LUA_RELEASE "Lua 5.1.5"
    $rel = [regex]::Match($Text, 'LUA_RELEASE\s+"Lua (\d+\.\d+\.\d+)"')
    if ($rel.Success) { return $rel.Groups[1].Value }

    return $null
}

$failures = @()
$verified = 0

foreach ($e in $entries) {
    $version = [string] $e['version']
    $dir     = [string] $e['dir']
    $expectedApi = $e['api_level']

    $tree   = Join-Path $luaRoot $dir
    $header = Join-Path $tree 'src/lua.h'

    if (-not (Test-Path -LiteralPath $header)) {
        $failures += ('{0}: missing {1}' -f $version, $header)
        Write-Host ('FAIL   {0}: src/lua.h not found' -f $version)
        continue
    }

    $text = Get-Content -LiteralPath $header -Raw
    $reported = Get-LuaRelease -Text $text

    if (-not $reported) {
        $failures += ('{0}: src/lua.h has no recognizable release macro' -f $version)
        Write-Host ('FAIL   {0}: no release macro in src/lua.h' -f $version)
        continue
    }

    if ($reported -ne $version) {
        $failures += ('{0}: src/lua.h reports "{1}"' -f $version, $reported)
        Write-Host ('FAIL   {0}: src/lua.h reports "{1}"' -f $version, $reported)
        continue
    }

    if ($text -match 'LUA_VERSION_NUM\s+(\d+)' -and $null -ne $expectedApi) {
        $api = [int] $Matches[1]
        if ($api -ne [int] $expectedApi) {
            $failures += ('{0}: LUA_VERSION_NUM is {1}, expected {2}' -f $version, $api, $expectedApi)
            Write-Host ('FAIL   {0}: LUA_VERSION_NUM {1} != api_level {2}' -f $version, $api, $expectedApi)
            continue
        }
    }

    $missing = @()
    foreach ($required in @('src/lapi.c', 'src/lua.h', 'src/luaconf.h', 'src/lua.c', 'src/luac.c')) {
        if (-not (Test-Path -LiteralPath (Join-Path $tree $required))) { $missing += $required }
    }
    if ($missing.Count -gt 0) {
        $failures += ('{0}: incomplete tree, missing {1}' -f $version, ($missing -join ', '))
        Write-Host ('FAIL   {0}: incomplete tree ({1})' -f $version, ($missing -join ', '))
        continue
    }

    Write-Host ('OK     {0}: src/lua.h reports "{1}"' -f $version, $reported)
    $verified++
}

Write-Host ''
if ($failures.Count -gt 0) {
    Write-Host ('VERIFY FAILED: {0} of {1} trees' -f $failures.Count, $entries.Count)
    $failures | ForEach-Object { Write-Host ('  - {0}' -f $_) }
    exit 1
}

Write-Host ('VERIFY COMPLETE: all {0} trees report their expected release' -f $verified)

# external/LuaJIT/ is vendored upstream and must be untouched. Report it, do not fix it.
Push-Location $Root
try {
    $dirty = & git status --short external/LuaJIT/ 2>$null
    if ($LASTEXITCODE -eq 0 -and $dirty) {
        Write-Host ''
        Write-Host 'WARN: external/LuaJIT/ has uncommitted changes (not caused by this script):'
        $dirty | ForEach-Object { Write-Host ('  {0}' -f $_) }
    }
    elseif ($LASTEXITCODE -eq 0) {
        Write-Host 'OK     external/LuaJIT/ is clean'
    }
}
catch {
    Write-Host ('WARN: could not query git status: {0}' -f $_.Exception.Message)
}
finally {
    Pop-Location
}

exit 0
