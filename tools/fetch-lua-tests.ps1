#requires -Version 7.0
<#
.SYNOPSIS
    Fetch the five upstream Lua test suites used as Phase 10's regression oracle.

.DESCRIPTION
    For each row in the MANDATORY table below: download the upstream suite archive to
    external/lua/tests/dl/, verify its sha256 against the recorded digest, extract it into
    external/lua/tests/, and delete the archive.

    The digests are the contract.  A download whose hash does not match is discarded and
    reported as a failure: it is never extracted, and no substitute version or mirror is
    used.  There is no upstream suite for 5.2.4 or 5.3.6, so the closest released suites
    (5.2.2 and 5.3.4) stand in; tools/run-lua-tests.ps1 records that mapping.

    Re-running is cheap: a suite already extracted is detected by its all.lua and skipped
    (use -Force to re-extract).

    This script does not touch external/lua/lua-5.*/ or external/LuaJIT/.  The suites are
    vendored upstream and are never edited.

.PARAMETER Root
    Repository root.  Defaults to the parent of this script's directory.

.PARAMETER Force
    Re-download and re-extract even when a suite is already present.

.PARAMETER SkipDownload
    Verify archives already sitting in external/lua/tests/dl/ instead of downloading them.

.EXAMPLE
    pwsh -NoProfile -ExecutionPolicy Bypass -File tools\fetch-lua-tests.ps1
#>

[CmdletBinding()]
param(
    [string] $Root = (Split-Path -Parent $PSScriptRoot),
    [switch] $Force,
    [switch] $SkipDownload
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# MANDATORY: exactly these archives and digests.  A substituted suite changes the oracle,
# which would make every "the suite passes" claim meaningless.
$suites = @(
    [pscustomobject]@{
        Release = '5.5.1'
        Dir     = 'lua-5.5.1-tests'
        Url     = 'https://www.lua.org/tests/lua-5.5.1-tests.tar.gz'
        Sha256  = 'da07b543872dc0bb2ff12aabd0c248578d78df3eb6b67efdc537a46d455c7f31'
        Note    = ''
    },
    [pscustomobject]@{
        Release = '5.4.9'
        Dir     = 'lua-5.4.9-tests'
        Url     = 'https://www.lua.org/tests/lua-5.4.9-tests.tar.gz'
        Sha256  = '7d971845f545ffc09fbb3128a86b2c6524161c70d0fdf0154a16e8c00c343fca'
        Note    = ''
    },
    [pscustomobject]@{
        Release = '5.3.6'
        Dir     = 'lua-5.3.4-tests'
        Url     = 'https://www.lua.org/tests/lua-5.3.4-tests.tar.gz'
        Sha256  = 'b80771238271c72565e5a1183292ef31bd7166414cd0d43a8eb79845fa7f599f'
        Note    = 'closest released suite; there is no 5.3.6 suite'
    },
    [pscustomobject]@{
        Release = '5.2.4'
        Dir     = 'lua-5.2.2-tests'
        Url     = 'https://www.lua.org/tests/lua-5.2.2-tests.tar.gz'
        Sha256  = '07c1071c66d9cb4dc80200ed430fc21ebbbccf1f55148b87eb0b9522932e4eb6'
        Note    = 'closest released suite; there is no 5.2.4 suite'
    },
    [pscustomobject]@{
        Release = '5.1.5'
        Dir     = 'lua5.1-tests'
        Url     = 'https://www.lua.org/tests/lua5.1-tests.tar.gz'
        Sha256  = '49e4ca6561f82ea605908c5041ab5fad66ed9930fa0686675bd51b02767f18ad'
        Note    = ''
    }
)

$testsRoot = Join-Path $Root 'external/lua/tests'
$download = Join-Path $testsRoot 'dl'

New-Item -ItemType Directory -Force -Path $download | Out-Null

$failures = @()
$fetched = 0
$skipped = 0

foreach ($s in $suites) {
    $target = Join-Path $testsRoot $s.Dir

    if ((Test-Path -LiteralPath (Join-Path $target 'all.lua')) -and -not $Force) {
        Write-Host ('SKIP   {0} (already extracted)' -f $s.Dir)
        $skipped++
        continue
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
    if (-not (Test-Path -LiteralPath (Join-Path $tops[0].FullName 'all.lua'))) {
        $failures += ('{0}: extracted tree has no all.lua' -f $archive)
        Remove-Item -LiteralPath $stage -Recurse -Force
        continue
    }

    if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Recurse -Force }
    Move-Item -LiteralPath $tops[0].FullName -Destination $target
    Remove-Item -LiteralPath $stage -Recurse -Force
    Remove-Item -LiteralPath $archive -Force

    $suffix = if ($s.Note) { ' (' + $s.Note + ')' } else { '' }
    Write-Host ('EXTRACT {0} -> external/lua/tests/{0}{1}' -f $s.Dir, $suffix)
    $fetched++
}

Write-Host ''
if ($failures.Count -gt 0) {
    Write-Host ('FETCH FAILED: {0} of {1} suites' -f $failures.Count, $suites.Count)
    $failures | ForEach-Object { Write-Host ('  - {0}' -f $_) }
    exit 1
}

Write-Host ('FETCH COMPLETE: {0} extracted, {1} already present, {2} total' -f $fetched, $skipped, $suites.Count)
exit 0
