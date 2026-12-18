#requires -Version 7.0
<#
.SYNOPSIS
    Run the vendored upstream Lua test suites and print a single VERDICT.

.DESCRIPTION
    For each release, run its suite from its extracted directory in `_U=true` basic mode:

        <host> --lua <ver> -e "_U=true" all.lua

    `_U=true` is the portable mode: it sets `_soft`, `_port`, `_nomsg`, clears `T` (the
    internal-testing table that needs `ltests.c`, which the release tarballs do not ship) and
    therefore skips the non-portable and long-running cases.  It is the mode the plan names
    as "basic"; the internal `testC` mode is out of scope.

    The host is the Rust binary, not `bin/<Config>/kwxlua.exe`: only the Rust host accepts
    `--lua` and only it contains the five renamed ABIs.

    A suite passes when its output contains `final OK` AND the process exits 0.  Everything
    else is a failure and its first error line is reported, because a suite that stops early
    by panicking still prints a lot of passing checks above the failure.

    Output ends with exactly one of:

        VERDICT PASS
        VERDICT FAIL

    Exit code: 0 = PASS, 1 = FAIL.  A run in which every release deviates is still a FAIL:
    this script reports what happened, it does not excuse it.  `docs/security.md` records the
    deviations that are known and their cause.

.PARAMETER Version
    Restrict the run to one release (5.1 .. 5.5).  Empty runs every compiled-in release.

.PARAMETER TimeoutSeconds
    Per-suite deadline.  The 5.4/5.5 suites are the slowest (several seconds to tens of
    seconds); the default leaves room for a debug build.

.PARAMETER HostPath
    Override the host executable path.

.EXAMPLE
    pwsh -NoProfile -ExecutionPolicy Bypass -File tools\run-lua-tests.ps1

.EXAMPLE
    pwsh -NoProfile -ExecutionPolicy Bypass -File tools\run-lua-tests.ps1 -Version 5.2
#>

[CmdletBinding()]
param(
    [ValidateSet('', '5.1', '5.2', '5.3', '5.4', '5.5')]
    [string] $Version = '',
    [int] $TimeoutSeconds = 300,
    [string] $HostPath = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$RepoRoot = Split-Path -Parent $PSScriptRoot
$TestsRoot = Join-Path $RepoRoot 'external/lua/tests'

if ([string]::IsNullOrEmpty($HostPath)) {
    $HostPath = Join-Path $RepoRoot 'target/x86_64-pc-windows-gnullvm/debug/kwxlua.exe'
}

# The suite that runs for each release.  5.3.6 and 5.2.4 have no upstream suite of their
# own; the closest released one stands in, and `Suite` records which is which so a reader
# never mistakes the mapping for a same-version match.
$suites = @(
    [pscustomobject]@{ Version = '5.1'; Dir = 'lua5.1-tests';      Exact = $true  },
    [pscustomobject]@{ Version = '5.2'; Dir = 'lua-5.2.2-tests';   Exact = $false },
    [pscustomobject]@{ Version = '5.3'; Dir = 'lua-5.3.4-tests';   Exact = $false },
    [pscustomobject]@{ Version = '5.4'; Dir = 'lua-5.4.9-tests';   Exact = $true  },
    [pscustomobject]@{ Version = '5.5'; Dir = 'lua-5.5.1-tests';   Exact = $true  }
)

$results = [System.Collections.Generic.List[string]]::new()
$script:Passed = $true

function Add-Result {
    param([string] $VersionLabel, [string] $State, [string] $Detail)
    if ($State -ne 'PASS') { $script:Passed = $false }
    $script:results.Add(('{0,-4} {1,-6} {2}' -f $VersionLabel, $State, $Detail))
}

function Write-Verdict {
    $script:results | Select-Object -First 20 | ForEach-Object { Write-Output $_ }
    if ($script:Passed) {
        Write-Output 'VERDICT PASS'
        exit 0
    }
    Write-Output 'VERDICT FAIL'
    exit 1
}

if (-not (Test-Path -LiteralPath $HostPath)) {
    Add-Result 'host' 'FAIL' "missing host: $HostPath (cargo build -p kwxlua --target x86_64-pc-windows-gnullvm)"
    Write-Verdict
}

foreach ($suite in $suites) {
    if ($Version -ne '' -and $Version -ne $suite.Version) { continue }

    $workDir = Join-Path $TestsRoot $suite.Dir
    if (-not (Test-Path -LiteralPath (Join-Path $workDir 'all.lua'))) {
        Add-Result $suite.Version 'FAIL' "suite missing: $suite.Dir (run tools/fetch-lua-tests.ps1)"
        continue
    }

    $stdout = Join-Path ([System.IO.Path]::GetTempPath()) ('kwxlua-suite-{0}.out' -f $suite.Version)
    $stderr = Join-Path ([System.IO.Path]::GetTempPath()) ('kwxlua-suite-{0}.err' -f $suite.Version)
    Remove-Item -LiteralPath $stdout, $stderr -ErrorAction SilentlyContinue

    $arguments = @('--lua', $suite.Version, '-e', '_U=true', 'all.lua')
    $process = Start-Process -FilePath $HostPath -ArgumentList $arguments -WorkingDirectory $workDir `
        -PassThru -RedirectStandardOutput $stdout -RedirectStandardError $stderr
    $finished = $process.WaitForExit($TimeoutSeconds * 1000)
    if (-not $finished) {
        try { $process.Kill($true) } catch { }
        Add-Result $suite.Version 'FAIL' ('{0}: timed out after {1}s' -f $suite.Dir, $TimeoutSeconds)
        continue
    }

    $text = ''
    if (Test-Path -LiteralPath $stdout) {
        $text = Get-Content -LiteralPath $stdout -Raw -ErrorAction SilentlyContinue
    }
    $errorText = ''
    if (Test-Path -LiteralPath $stderr) {
        $errorText = Get-Content -LiteralPath $stderr -Raw -ErrorAction SilentlyContinue
    }

    $exact = if ($suite.Exact) { '' } else { ' [closest released suite]' }
    if ($process.ExitCode -eq 0 -and $text -match 'final OK') {
        Add-Result $suite.Version 'PASS' ('{0}{1}: final OK, exit 0' -f $suite.Dir, $exact)
        continue
    }

    # Report the first line that names a failure.  A crashed run ("has overflowed its stack")
    # shows up on stderr and is as real a failure as an assertion.
    $cause = $null
    foreach ($line in ($errorText -split "`r?`n")) {
        if ($line -match 'overflowed its stack|access violation|Error:|assertion failed') { $cause = $line.Trim(); break }
    }
    if (-not $cause) {
        foreach ($line in ($text -split "`r?`n")) {
            if ($line -match 'Error:|assertion failed') { $cause = $line.Trim(); break }
        }
    }
    if (-not $cause) {
        if (-not (Test-Path -LiteralPath $stdout)) { $cause = 'no output captured' }
        elseif ($text -notmatch 'final OK') { $cause = 'suite did not reach "final OK"' }
        else { $cause = 'non-zero exit' }
    }
    $lastFile = ''
    foreach ($line in ($text -split "`r?`n")) {
        if ($line -match "\*\*\*\*\* FILE '([^']+)'") { $lastFile = $Matches[1] }
    }
    $where = if ($lastFile) { " after $lastFile" } else { '' }
    Add-Result $suite.Version 'FAIL' ('{0}{1}: exit {2}{3}: {4}' -f $suite.Dir, $exact, $process.ExitCode, $where, $cause)
}

if ($script:results.Count -eq 0) {
    Add-Result $Version 'FAIL' 'no suite matched the requested version'
}

Write-Verdict
