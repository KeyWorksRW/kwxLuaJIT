#requires -Version 7.0
<#
.SYNOPSIS
    Vendor the five unmodified upstream Lua release trees under external/lua/.

.DESCRIPTION
    For each version in the MANDATORY table below: download the upstream tarball to
    external/lua/dl/, verify its sha256 against the recorded digest, extract it into a
    staging directory, move the single top-level tree to external/lua/<dir>, and delete
    both the archive and the staging directory.

    The digests are the contract. A download whose hash does not match is discarded and
    reported as a failure: it is never extracted, and no substitute version or mirror is
    used. Re-running the script is cheap because an already-extracted tree whose
    src/lua.h reports the expected release is skipped (use -Force to re-extract).

    This script does not touch external/LuaJIT/. Upstream sources are never edited.

    NOTE: this is a Windows convenience wrapper; the build uses the portable
    tools/fetch-lua-sources.cmake implementation (cmake -P), which works on
    Windows, macOS, and Linux and is run automatically by CMake configure
    when a selected release tree is missing.

.PARAMETER Root
    Repository root. Defaults to the parent of this script's directory.

.PARAMETER Force
    Re-download and re-extract even when a matching tree is already present.

.PARAMETER SkipDownload
    Verify the digests of archives already sitting in external/lua/dl/ instead of
    downloading them. Used when a previous run left archives behind.

.EXAMPLE
    pwsh -NoProfile -ExecutionPolicy Bypass -File tools\fetch-lua-sources.ps1
#>

[CmdletBinding()]
param(
    [string] $Root = (Split-Path -Parent $PSScriptRoot),
    [switch] $Force,
    [switch] $SkipDownload
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# MANDATORY: exactly these archives. A substituted version changes the ABI that later
# phases compile against.
$sources = @(
    [pscustomobject]@{
        Version = '5.1.5'
        Url     = 'https://www.lua.org/ftp/lua-5.1.5.tar.gz'
        Sha256  = '2640fc56a795f29d28ef15e13c34a47e223960b0240e8cb0a82d9b0738695333'
        Dir     = 'lua-5.1.5'
    },
    [pscustomobject]@{
        Version = '5.2.4'
        Url     = 'https://www.lua.org/ftp/lua-5.2.4.tar.gz'
        Sha256  = 'b9e2e4aad6789b3b63a056d442f7b39f0ecfca3ae0f1fc0ae4e9614401b69f4b'
        Dir     = 'lua-5.2.4'
    },
    [pscustomobject]@{
        Version = '5.3.6'
        Url     = 'https://www.lua.org/ftp/lua-5.3.6.tar.gz'
        Sha256  = 'fc5fd69bb8736323f026672b1b7235da613d7177e72558893a0bdcd320466d60'
        Dir     = 'lua-5.3.6'
    },
    [pscustomobject]@{
        Version = '5.4.9'
        Url     = 'https://www.lua.org/ftp/lua-5.4.9.tar.gz'
        Sha256  = '2335b6c582a52654f94612bf10d2f4672805d05329aa6568b1d8cd9e5c6fb8e6'
        Dir     = 'lua-5.4.9'
    },
    [pscustomobject]@{
        Version = '5.5.1'
        Url     = 'https://www.lua.org/ftp/lua-5.5.1.tar.gz'
        Sha256  = '1c4b4068d67061f2a2231ad2b5422e77acea1487ea9890f6320af614f4373dce'
        Dir     = 'lua-5.5.1'
    }
)

$luaRoot  = Join-Path $Root 'external/lua'
$download = Join-Path $luaRoot 'dl'

New-Item -ItemType Directory -Force -Path $download | Out-Null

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

function Test-Extracted {
    param([string] $Dir, [string] $Version)

    $header = Join-Path $Dir 'src/lua.h'
    if (-not (Test-Path -LiteralPath $header)) { return $false }

    $text = Get-Content -LiteralPath $header -Raw
    $release = Get-LuaRelease -Text $text
    return ($release -ne $null -and $release -eq $Version)
}

$failures = @()
$fetched  = 0
$skipped  = 0

foreach ($s in $sources) {
    $target = Join-Path $luaRoot $s.Dir

    if ((Test-Path -LiteralPath $target) -and -not $Force) {
        if (Test-Extracted -Dir $target -Version $s.Version) {
            Write-Host ('SKIP   {0} (already extracted, src/lua.h reports {1})' -f $s.Dir, $s.Version)
            $skipped++
            continue
        }
        Write-Host ('WARN   {0} exists but does not report {1}; re-extracting' -f $s.Dir, $s.Version)
    }

    $archive = Join-Path $download (Split-Path -Leaf $s.Url)

    $needDownload = -not ($SkipDownload -and (Test-Path -LiteralPath $archive))
    if ($needDownload) {
        Write-Host ('FETCH  {0} <- {1}' -f $s.Dir, $s.Url)
        $downloaded = $false
        for ($attempt = 1; $attempt -le 3 -and -not $downloaded; $attempt++) {
            try {
                Invoke-WebRequest -Uri $s.Url -OutFile $archive -MaximumRedirection 5
                $downloaded = $true
            }
            catch {
                Write-Host ('       attempt {0}/3 failed: {1}' -f $attempt, $_.Exception.Message)
                if ($attempt -lt 3) { Start-Sleep -Seconds (2 * $attempt) }
            }
        }
        if (-not $downloaded) {
            $failures += ('{0}: download failed after 3 attempts' -f $s.Url)
            continue
        }
    }
    else {
        Write-Host ('REUSE  {0} from {1}' -f $s.Dir, $archive)
    }

    $actual = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $s.Sha256) {
        Write-Host ('FAIL   {0}: sha256 mismatch' -f $s.Dir)
        Write-Host ('       expected {0}' -f $s.Sha256)
        Write-Host ('       actual   {0}' -f $actual)
        $failures += ('{0}: sha256 mismatch (expected {1}, got {2})' -f $s.Url, $s.Sha256, $actual)
        Remove-Item -LiteralPath $archive -Force
        continue
    }
    Write-Host ('OK     {0}: sha256 verified' -f $s.Dir)

    $stage = Join-Path $download ('stage-' + $s.Dir)
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    New-Item -ItemType Directory -Path $stage | Out-Null

    & tar -xzf $archive -C $stage
    if ($LASTEXITCODE -ne 0) {
        $failures += ('{0}: tar extraction failed (exit {1})' -f $archive, $LASTEXITCODE)
        Remove-Item -LiteralPath $stage -Recurse -Force
        continue
    }

    $tops = @(Get-ChildItem -LiteralPath $stage -Directory)
    if ($tops.Count -ne 1 -or $tops[0].Name -ne $s.Dir) {
        $found = ($tops | ForEach-Object { $_.Name }) -join ', '
        $failures += ('{0}: expected a single top-level "{1}", found "{2}"' -f $archive, $s.Dir, $found)
        Remove-Item -LiteralPath $stage -Recurse -Force
        continue
    }

    if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Recurse -Force }
    Move-Item -LiteralPath $tops[0].FullName -Destination $target
    Remove-Item -LiteralPath $stage -Recurse -Force
    Remove-Item -LiteralPath $archive -Force

    Write-Host ('EXTRACT {0} -> external/lua/{0}' -f $s.Dir)
    $fetched++
}

Write-Host ''
if ($failures.Count -gt 0) {
    Write-Host ('FETCH FAILED: {0} of {1} archives' -f $failures.Count, $sources.Count)
    $failures | ForEach-Object { Write-Host ('  - {0}' -f $_) }
    exit 1
}

Write-Host ('FETCH COMPLETE: {0} extracted, {1} already present, {2} total' -f $fetched, $skipped, $sources.Count)
exit 0
