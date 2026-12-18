#requires -Version 7.0
<#
.SYNOPSIS
    Feed truncated and bit-flipped copies of every repository `.lua` file to the loader.

.DESCRIPTION
    The parser is the largest C surface reachable from untrusted input, so Phase 10 fuzzes it
    through the one entry point this project controls: the loader.  Every `*.lua` under `wx/`
    and `lua/` is copied, truncated at a deterministic offset, and bit-flipped at a
    deterministic byte, then handed to:

        <host> --lua <ver> -e "load(str)"      (str read from the payload file)

    `load(str)` is used rather than the deprecated `loadstring`: `loadstring` does not exist
    on 5.2+, and the harness must run identically on all five releases.

    For every payload the outcome must be one of:
      * CLEANERROR  — the loader rejected it with a catchable Lua error (the expected case), or
      * PARSED      — the loader accepted it (a flip that happened to stay valid syntax).

    Anything else — a crash, a hang, or an abort — fails the run.  A fixed seed makes the
    mutations reproducible: `-Seed` changes which offsets and bits are chosen, and the matrix
    printed at the end is exact for that seed.

.PARAMETER Version
    Restrict to one release.  Empty runs every release against one shared file set.

.PARAMETER Seed
    Mutation seed.  Fixed by default so the run is reproducible.

.PARAMETER Limit
    Maximum number of source files per release (default 120).  The `wx/` tree is 1,061 files
    and parsing each twice under five ABIs is minutes, so the sample is bounded and the bound
    is printed; a `Limit` of 0 means "every file".

.PARAMETER TimeoutSeconds
    Per-payload deadline.  A payload that exceeds it is a hang and fails the run.

.PARAMETER HostPath
    Override the host executable path.

.EXAMPLE
    pwsh -NoProfile -ExecutionPolicy Bypass -File tools\fuzz-lexer.ps1

.EXAMPLE
    pwsh -NoProfile -ExecutionPolicy Bypass -File tools\fuzz-lexer.ps1 -Seed 12345 -Version 5.4
#>

[CmdletBinding()]
param(
    [ValidateSet('', '5.1', '5.2', '5.3', '5.4', '5.5')]
    [string] $Version = '',
    [int] $Seed = 20261209,
    [int] $Limit = 120,
    [int] $TimeoutSeconds = 20,
    [string] $HostPath = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$RepoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrEmpty($HostPath)) {
    $HostPath = Join-Path $RepoRoot 'target/x86_64-pc-windows-gnullvm/debug/kwxlua.exe'
}

$versions = @(if ($Version -eq '') { @('5.1', '5.2', '5.3', '5.4', '5.5') } else { @($Version) })

# The loader harness.  `KWX_FUZZ_FILE` names the payload so the chunk itself stays constant and
# no quoting is needed inside Lua.  `load` returns `nil, message` on a syntax error; the harness
# prints a distinguishable token for each outcome.
$driver = "local f=assert(io.open(os.getenv('KWX_FUZZ_FILE'),'rb'));" +
    "local s=f:read('*a');f:close();" +
    "local d=false;local function r() if d then return nil end d=true return s end;" +
    "local c=load(r,'@fuzz');io.write(c and 'PARSED' or 'CLEANERROR')"

# Runs the driver against `payloadPath` and returns `{ ExitCode, StdOut, StdErr, TimedOut }`.
#
# `ProcessStartInfo.ArgumentList` is used instead of `Start-Process -ArgumentList`: the latter
# re-quotes the list into one command line, which mangles a `-e` chunk containing spaces.  Each
# entry here is passed through as a single argv element, the same bytes bash would deliver.
function Invoke-Driver {
    param([string] $PayloadPath, [string] $VersionLabel)

    $startInfo = [System.Diagnostics.ProcessStartInfo]::new()
    $startInfo.FileName = $HostPath
    $startInfo.WorkingDirectory = $RepoRoot
    $startInfo.UseShellExecute = $false
    $startInfo.RedirectStandardOutput = $true
    $startInfo.RedirectStandardError = $true
    $startInfo.CreateNoWindow = $true
    foreach ($argument in @('--lua', $VersionLabel, '-e', $driver)) {
        [void]$startInfo.ArgumentList.Add($argument)
    }

    $process = [System.Diagnostics.Process]::Start($startInfo)
    $stdoutTask = $process.StandardOutput.ReadToEndAsync()
    $stderrTask = $process.StandardError.ReadToEndAsync()
    $finished = $process.WaitForExit($TimeoutSeconds * 1000)
    if (-not $finished) {
        try { $process.Kill($true) } catch { }
        [void]$process.WaitForExit(5000)
        return [pscustomobject]@{ ExitCode = -1; StdOut = ''; StdErr = ''; TimedOut = $true }
    }
    [pscustomobject]@{
        ExitCode = $process.ExitCode
        StdOut   = $stdoutTask.Result
        StdErr   = $stderrTask.Result
        TimedOut = $false
    }
}

$results = [System.Collections.Generic.List[string]]::new()
$script:Passed = $true

function Add-Result {
    param([string] $State, [string] $Detail)
    if ($State -ne 'PASS' -and $State -ne 'SKIP') { $script:Passed = $false }
    $script:results.Add(('{0,-6} {1}' -f $State, $Detail))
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
    Add-Result 'FAIL' "missing host: $HostPath (cargo build -p kwxlua --target x86_64-pc-windows-gnullvm)"
    Write-Verdict
}

# Deterministic source list: directories in a fixed order, files sorted, so the same seed always
# selects the same corpus regardless of filesystem enumeration order.
$sources = @()
foreach ($root in @('wx', 'lua')) {
    $full = Join-Path $RepoRoot $root
    if (-not (Test-Path -LiteralPath $full)) { continue }
    $sources += @(Get-ChildItem -LiteralPath $full -Recurse -Filter '*.lua' -File | Sort-Object FullName)
}
if ($sources.Count -eq 0) {
    Add-Result 'FAIL' 'no *.lua found under wx/ or lua/'
    Write-Verdict
}

$corpus = if ($Limit -gt 0 -and $sources.Count -gt $Limit) { @($sources | Select-Object -First $Limit) } else { @($sources) }

# A list that collapses to one entry is still a collection for `.Count` and `foreach`.
$corpus = @($corpus)

$random = [System.Random]::new($Seed)
$payload = Join-Path ([System.IO.Path]::GetTempPath()) 'kwxlua-fuzz-payload.lua'

$env:KWX_FUZZ_FILE = $payload
$payloadCount = 0
$parsed = 0
$cleaned = 0
$failures = 0

foreach ($versionLabel in $versions) {
    foreach ($source in $corpus) {
        $original = [System.IO.File]::ReadAllBytes($source.FullName)
        if ($original.Length -eq 0) { continue }

        # Two mutations per file, seeded: a truncation and a single-bit flip.  A flip in a
        # comment is harmless; a flip inside a token is what exercises the lexer.
        $truncateAt = $random.Next(1, $original.Length)
        $flipAt = $random.Next(0, $original.Length)
        $flipBit = 1 -shl $random.Next(0, 8)

        foreach ($mutation in @('truncated', 'flipped')) {
            $bytes = [System.IO.File]::ReadAllBytes($source.FullName)
            if ($mutation -eq 'truncated') {
                if ($truncateAt -ge $bytes.Length) { continue }
                $bytes = $bytes[0..($truncateAt - 1)]
            }
            else {
                $bytes[$flipAt] = [byte]($bytes[$flipAt] -bxor $flipBit)
            }
            [System.IO.File]::WriteAllBytes($payload, $bytes)
            $payloadCount++

            $run = Invoke-Driver -PayloadPath $payload -VersionLabel $versionLabel
            if ($run.TimedOut) {
                $failures++
                Add-Result 'FAIL' ('{0} {1} {2}: HANG past {3}s' -f $versionLabel, $mutation, $source.Name, $TimeoutSeconds)
                continue
            }

            if ($run.ExitCode -eq 0 -and $run.StdOut -match 'PARSED') { $parsed++; continue }
            if ($run.ExitCode -eq 0 -and $run.StdOut -match 'CLEANERROR') { $cleaned++; continue }

            $cause = 'unrecognised outcome'
            if ($run.StdErr -match 'overflowed its stack') { $cause = 'stack overflow (crash)' }
            elseif ($run.StdErr -match 'access violation') { $cause = 'access violation (crash)' }
            elseif ($run.StdErr.Trim()) { $cause = $run.StdErr.Trim().Split("`n")[0] }
            elseif ($run.StdOut.Trim()) { $cause = $run.StdOut.Trim().Split("`n")[0] }
            $failures++
            Add-Result 'FAIL' ('{0} {1} {2}: CRASH exit {3}: {4}' -f $versionLabel, $mutation, $source.Name, $run.ExitCode, $cause)
        }
    }
}

if ($failures -gt 0) {
    $script:results.Add(('SUMMARY seed={0} files={1} payloads={2} parsed={3} clean-errors={4} failures={5}' -f `
                $Seed, $corpus.Count, $payloadCount, $parsed, $cleaned, $failures))
    Write-Verdict
}

$scope = if ($corpus.Count -lt $sources.Count) { "first $($corpus.Count) of $($sources.Count)" } else { "all $($sources.Count)" }
Add-Result 'PASS' ('seed={0}: {1} files ({2}) x 2 mutations x {3} release(s) = {4} payloads; {5} parsed, {6} clean errors, 0 crashes, 0 hangs' -f `
        $Seed, $corpus.Count, $scope, $versions.Count, $payloadCount, $parsed, $cleaned)
Write-Verdict
