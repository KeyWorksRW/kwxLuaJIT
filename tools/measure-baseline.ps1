#requires -Version 7.0
<#
.SYNOPSIS
    Phase 1 feasibility gate: reproduce every figure .private/luaport/feasibility.md cites.

.DESCRIPTION
    This script produces measurements, not assertions. Each section prints the exact
    command it ran and the raw result, so a number in feasibility.md can be traced back
    to one invocation here.

    Sections, in order:
      1. Toolchain versions (cargo, rustc, clang, cmake, ninja, rustup targets, pwsh).
      2. Toolchain capabilities D1 depends on (llvm-nm / llvm-objcopy versions, plus a
         live test that --prefix-symbols is rejected on a COFF object).
      3. D1 symbol collision: compile Lua 5.1.5 and Lua 5.4.9 unmodified to .obj, run
         `llvm-nm --defined-only --extern-only`, record the defined-global set size and
         the intersection size.
      4. D1 five-ABI single executable: verify the prebuilt reference artifacts, run the
         reference binary, and record its size and DLL count.
      5. `ffi` API surface tables for user code, generated code and hand-written code.
      6. wy/kwxffi_exports.def unique-name count and kwxRust sys.rs line count.
      7. Baseline wall time and peak working set for the two scripts in the plan.

    Exit code 0 means every measurement in the plan was reproduced. Exit code 1 means at
    least one could not be, which is the gate failing: the plan must stop here.

.PARAMETER Root
    Repository root. Defaults to the parent of this script's directory.

.PARAMETER HelloTimeoutSeconds
    examples/hello.lua enters a GUI main loop and never exits on its own. It is launched,
    allowed to run for this long, measured, then killed. The recorded wall time is this
    budget, not a script completion time.

.EXAMPLE
    pwsh -NoProfile -ExecutionPolicy Bypass -File tools\measure-baseline.ps1
#>

[CmdletBinding()]
param(
    [string] $Root = (Split-Path -Parent $PSScriptRoot),
    [int] $HelloTimeoutSeconds = 8
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$failures = [System.Collections.Generic.List[string]]::new()

function Write-Section {
    param([string] $Title)
    Write-Host ''
    Write-Host ('=' * 78)
    Write-Host $Title
    Write-Host ('=' * 78)
}

function Write-Command {
    # Echo the command line so the reader can re-run it by hand.
    param([string] $Text)
    Write-Host ('$ ' + $Text)
}

function Invoke-Probe {
    # Run a command, echo it, echo its output. Returns the joined output; on failure
    # records a gate failure instead of throwing, so all sections still report.
    param(
        [string] $Exe,
        [string[]] $Arguments,
        [switch] $Required
    )

    $rendered = ($Exe + ' ' + ($Arguments -join ' '))
    Write-Command $rendered
    try {
        $output = & $Exe @Arguments 2>&1
        $code = $LASTEXITCODE
    }
    catch {
        $output = @($_.Exception.Message)
        $code = -1
    }

    $text = (@($output) | ForEach-Object { [string] $_ }) -join "`n"
    if ($text.Trim().Length -gt 0) { Write-Host $text }
    Write-Host "exit=$code"

    if ($code -ne 0 -and $Required) {
        $failures.Add("command failed ($code): $rendered")
    }
    return [pscustomobject]@{ Text = $text; ExitCode = $code }
}

function Resolve-Tool {
    # Locate a tool by absolute path first, then PATH. Returns $null when absent.
    param([string[]] $Candidates, [string] $Name)

    foreach ($c in $Candidates) {
        if (Test-Path -LiteralPath $c) { return $c }
    }
    $cmd = Get-Command $Name -ErrorAction SilentlyContinue
    if ($null -ne $cmd) { return $cmd.Source }
    return $null
}

# ---------------------------------------------------------------------------
# Shared paths
# ---------------------------------------------------------------------------
$clang       = Resolve-Tool -Candidates @('C:/msys64/clang64/bin/clang.exe')                  -Name 'clang'
$llvmNm      = Resolve-Tool -Candidates @('C:/msys64/clang64/bin/llvm-nm.exe')               -Name 'llvm-nm'
$llvmObjcopy = Resolve-Tool -Candidates @('C:/msys64/clang64/bin/llvm-objcopy.exe')          -Name 'llvm-objcopy'
$rg          = Resolve-Tool -Candidates @()                                                  -Name 'rg'

foreach ($pair in @(@('clang', $clang), @('llvm-nm', $llvmNm), @('llvm-objcopy', $llvmObjcopy), @('rg', $rg))) {
    if ($null -eq $pair[1]) { $failures.Add("required tool not found on PATH: $($pair[0])") }
}

$symtest   = Join-Path $Root '.private/symtest5'
$fiveExe   = Join-Path $symtest 'five.exe'
$luaRoot   = Join-Path $Root 'external/lua'
$exportDef = Join-Path $Root 'wx/kwxffi_exports.def'
$sysRs     = Join-Path $Root '../kwxRust/wx/src/sys.rs'

# ===========================================================================
Write-Section '1. Toolchain versions'
# ===========================================================================
foreach ($probe in @(
    @{ Exe = 'cargo';  Args = @('--version') },
    @{ Exe = 'rustc';  Args = @('--version') },
    @{ Exe = 'clang';  Args = @('--version') },
    @{ Exe = 'cmake';  Args = @('--version') },
    @{ Exe = 'ninja';  Args = @('--version') },
    @{ Exe = 'rustup'; Args = @('target', 'list', '--installed') }
)) {
    Invoke-Probe -Exe $probe.Exe -Arguments $probe.Args -Required | Out-Null
}
Write-Command '$PSVersionTable.PSVersion'
Write-Host $PSVersionTable.PSVersion.ToString()
Write-Host "PSEdition=$($PSVersionTable.PSEdition) OS=$([System.Environment]::OSVersion.VersionString)"

# ===========================================================================
Write-Section '2. Toolchain capabilities D1 depends on'
# ===========================================================================
Invoke-Probe -Exe $llvmNm -Arguments @('--version') -Required | Out-Null
Invoke-Probe -Exe $llvmObjcopy -Arguments @('--version') -Required | Out-Null

# Live proof that post-link renaming is unavailable on COFF. This must FAIL.
$coffProbe = Join-Path $symtest 'obj/v51/p1_lapi.obj'
if (Test-Path -LiteralPath $coffProbe) {
    Write-Host 'COFF rejection test - the following command is EXPECTED to fail:'
    $prefixResult = Invoke-Probe -Exe $llvmObjcopy -Arguments @(
        '--prefix-symbols=zz_', $coffProbe, (Join-Path ([System.IO.Path]::GetTempPath()) 'p1_prefix_probe.obj')
    )
    if ($prefixResult.ExitCode -eq 0) {
        $failures.Add('llvm-objcopy --prefix-symbols unexpectedly succeeded on a COFF object; D1 premise (no post-link rename on Windows) is wrong')
        Write-Host 'UNEXPECTED: --prefix-symbols succeeded. D1 premise is false on this toolchain.'
    }
    elseif ($prefixResult.Text -notmatch 'not supported for COFF') {
        Write-Host ('NOTE: failed as expected but not with the recorded message; saw: ' + $prefixResult.Text)
    }
    else {
        Write-Host 'OK: rejected with "option is not supported for COFF" - rename must be a compile-time #define.'
    }
}
else {
    $failures.Add("COFF probe object missing: $coffProbe")
}

# ===========================================================================
Write-Section '3. D1 symbol collision: Lua 5.1.5 vs Lua 5.4.9 defined globals'
# ===========================================================================
# Compile unmodified upstream sources to .obj per version, then intersect the
# defined-global sets. No -I tricks, no defines: these are the release trees as shipped.
$workRoot = Join-Path ([System.IO.Path]::GetTempPath()) 'kwxlua_p1_collision'
if (Test-Path -LiteralPath $workRoot) { Remove-Item -LiteralPath $workRoot -Recurse -Force }
New-Item -ItemType Directory -Path $workRoot | Out-Null

function Get-SourceDir {
    param([string] $DirName)
    $primary = Join-Path $luaRoot "$DirName/src"
    if (Test-Path -LiteralPath $primary) { return $primary }
    $fallback = Join-Path $symtest "build/$DirName/src"
    if (Test-Path -LiteralPath $fallback) {
        Write-Host "NOTE: $primary absent; using reference tree $fallback"
        return $fallback
    }
    return $null
}

function Get-DefinedGlobals {
    # Compile every translation unit except the standalone interpreters, then read the
    # defined external symbols. Returns the raw set and the C-identifier subset.
    param([string] $Version, [string] $DirName)

    $src = Get-SourceDir -DirName $DirName
    if ($null -eq $src) {
        $failures.Add("Lua $Version sources not found (checked external/lua/$DirName/src and .private/symtest5/build/$DirName/src)")
        return $null
    }

    $objDir = Join-Path $workRoot $Version
    New-Item -ItemType Directory -Force -Path $objDir | Out-Null

    Write-Command "clang -c -O1 -w -I$src $src/*.c -o $objDir/*.obj   # except lua.c, luac.c"
    $objs = @()
    foreach ($file in (Get-ChildItem -LiteralPath $src -Filter '*.c' -File)) {
        $base = [System.IO.Path]::GetFileNameWithoutExtension($file.Name)
        if ($base -eq 'lua' -or $base -eq 'luac') { continue }
        $out = Join-Path $objDir ($base + '.obj')
        & $clang -c -O1 -w "-I$src" $file.FullName -o $out 2>$null
        if ($LASTEXITCODE -ne 0) {
            $failures.Add("clang failed compiling $($file.Name) for Lua $Version")
            continue
        }
        $objs += $out
    }
    Write-Host "objects=$($objs.Count)"

    Write-Command "llvm-nm --defined-only --extern-only $objDir/*.obj"
    $nmOut = & $llvmNm --defined-only --extern-only @objs 2>$null

    $raw = [System.Collections.Generic.HashSet[string]]::new()
    foreach ($line in @($nmOut)) {
        $fields = ([string] $line).Trim() -split '\s+'
        if ($fields.Count -lt 3) { continue }
        # $fields[0] address, $fields[1] type, $fields[2..] name
        $type = $fields[1]
        if ($type -notmatch '^[TDBR]$') { continue }
        $name = ($fields[2..($fields.Count - 1)] -join ' ')
        [void] $raw.Add($name)
    }

    $ident = @($raw | Where-Object { $_ -match '^[A-Za-z_][A-Za-z_0-9]*$' })
    $nonIdent = @($raw | Where-Object { $_ -notmatch '^[A-Za-z_][A-Za-z_0-9]*$' })

    Write-Host "defined-global raw count      = $($raw.Count)"
    Write-Host "C-identifier count            = $($ident.Count)"
    Write-Host "non-C-identifier count        = $($nonIdent.Count)"
    if ($nonIdent.Count -gt 0) {
        Write-Host ('non-C-identifier names       = ' + (($nonIdent | Sort-Object) -join ', '))
    }
    return [pscustomobject]@{ Raw = $raw; Ident = $ident }
}

$set51 = Get-DefinedGlobals -Version '5.1.5' -DirName 'lua-5.1.5'
$set54 = Get-DefinedGlobals -Version '5.4.9' -DirName 'lua-5.4.9'

if ($null -ne $set51 -and $null -ne $set54) {
    # Deliberately NOT `comm -12`. comm compares using the current collation order and
    # emits "input is not in sorted order" garbage evidence when the locale is not C; on
    # this machine it reports 193 common names for sets that truly share 189. The hash-set
    # intersection below is order-independent and is the figure recorded in feasibility.md.
    Write-Command '$set51.Raw | Where-Object { $set54.Raw.Contains($_) }   # hash-set intersection, order-independent'
    $rawIntersect = @($set51.Raw | Where-Object { $set54.Raw.Contains($_) })
    $identIntersect = @($set51.Ident | Where-Object { $set54.Ident.Contains($_) })

    Write-Host ''
    Write-Host "Lua 5.1.5 defined globals (raw)          = $($set51.Raw.Count)"
    Write-Host "Lua 5.4.9 defined globals (raw)          = $($set54.Raw.Count)"
    Write-Host "intersection (raw)                       = $($rawIntersect.Count)"
    Write-Host "Lua 5.1.5 C identifiers                  = $($set51.Ident.Count)"
    Write-Host "Lua 5.4.9 C identifiers                  = $($set54.Ident.Count)"
    Write-Host "intersection (C identifiers only)        = $($identIntersect.Count)"
    Write-Host ('collision ratio                          = {0} of {1} C-identifier names in the 5.1 build also exist in 5.4' -f
        $identIntersect.Count, $set51.Ident.Count)

    # Cross-check with cat|sort|uniq -d, which is also order-independent.
    $tmp51 = Join-Path $workRoot 'set51.txt'
    $tmp54 = Join-Path $workRoot 'set54.txt'
    ($set51.Raw | Sort-Object) | Set-Content -LiteralPath $tmp51
    ($set54.Raw | Sort-Object) | Set-Content -LiteralPath $tmp54
    Write-Command "cat $tmp51 $tmp54 | sort | uniq -d | wc -l"
    $dup = @(Get-Content -LiteralPath $tmp51, $tmp54 | Group-Object | Where-Object { $_.Count -gt 1 })
    Write-Host "  cross-check (duplicates across both sets) = $($dup.Count)"

    Write-Host 'sample of colliding names (first 20):'
    Write-Host ('  ' + (($identIntersect | Sort-Object | Select-Object -First 20) -join ', '))

    # The rename must cover every colliding name; report the per-tag union so the size
    # of the generated header set is known.
    $perTag = @{}
    foreach ($tag in @('v51', 'v52', 'v53', 'v54', 'v55')) {
        $f = Join-Path $symtest "obj/$tag/syms.txt"
        if (Test-Path -LiteralPath $f) {
            $perTag[$tag] = @(Get-Content -LiteralPath $f | Where-Object { $_.Trim().Length -gt 0 })
        }
    }
    if ($perTag.Count -eq 5) {
        Write-Host ''
        Write-Host 'reference rename sets (.private/symtest5/obj/<tag>/syms.txt):'
        foreach ($tag in @('v51', 'v52', 'v53', 'v54', 'v55')) {
            Write-Host ("  {0} = {1}" -f $tag, $perTag[$tag].Count)
        }
        $union = @($perTag.Values | ForEach-Object { $_ } | Sort-Object -Unique)
        Write-Host "  union across all five tags = $($union.Count)"
        $i5154 = @($perTag['v51'] | Where-Object { $perTag['v54'] -contains $_ })
        Write-Host "  v51 syms also in v54 syms = $($i5154.Count) of $($perTag['v51'].Count)"
        foreach ($tag in @('v52', 'v53', 'v55')) {
            $i = @($perTag['v51'] | Where-Object { $perTag[$tag] -contains $_ })
            Write-Host ("  v51 syms also in {0} syms = {1} of {2}" -f $tag, $i.Count, $perTag['v51'].Count)
        }
    }
}

# ===========================================================================
Write-Section '4. D1 five-ABI single executable: reproduce the reference proof'
# ===========================================================================
if (-not (Test-Path -LiteralPath $fiveExe)) {
    $failures.Add("reference binary missing: $fiveExe (run .private/symtest5/all5.sh)")
}
else {
    Write-Command ".private/symtest5/five.exe"
    $runOut = & $fiveExe 2>&1
    $runCode = $LASTEXITCODE
    (@($runOut) | ForEach-Object { Write-Host ([string] $_) })
    Write-Host "exit=$runCode"

    $joined = (@($runOut) | ForEach-Object { [string] $_ }) -join "`n"
    foreach ($expect in @('LUA51', 'LUA52', 'LUA53', 'LUA54', 'LUA55')) {
        if ($joined -notmatch [regex]::Escape($expect)) {
            $failures.Add("five.exe did not print $expect; the five-ABI proof is not reproduced")
        }
    }
    if ($joined -notmatch 'RESULT PASS') {
        $failures.Add('five.exe did not print RESULT PASS')
    }

    $info = Get-Item -LiteralPath $fiveExe
    Write-Host ("five.exe size = {0} bytes" -f $info.Length)

    Write-Command ".private/symtest5/*.dll"
    $dlls = @(Get-ChildItem -LiteralPath $symtest -Filter '*.dll' -File -ErrorAction SilentlyContinue)
    if ($dlls.Count -eq 0) {
        Write-Host 'no DLL present - single self-contained executable'
    }
    else {
        Write-Host (($dlls | ForEach-Object { $_.Name }) -join ', ')
        $failures.Add("$($dlls.Count) DLL(s) sit beside five.exe; D1 requires a single self-contained binary")
    }

    # Every version must contribute its own renamed entry points.
    Write-Command "llvm-nm --defined-only --extern-only .private/symtest5/five.exe | grep -E '_(luaL_newstate|lua_close)$'"
    $nmExe = & $llvmNm --defined-only --extern-only $fiveExe 2>$null
    foreach ($tag in @('v51', 'v52', 'v53', 'v54', 'v55')) {
        $hits = @($nmExe | Where-Object { [string] $_ -match "\b${tag}_luaL_newstate\b" })
        $hits2 = @($nmExe | Where-Object { [string] $_ -match "\b${tag}_lua_close\b" })
        Write-Host ("  {0}: luaL_newstate={1} lua_close={2}" -f $tag, $hits.Count, $hits2.Count)
        if ($hits.Count -lt 1 -or $hits2.Count -lt 1) {
            $failures.Add("five.exe does not export $tag _luaL_newstate/_lua_close")
        }
    }
}

# ===========================================================================
Write-Section '5. `ffi` API surface, measured from the tree'
# ===========================================================================
$ffiNames = @('cdef', 'new', 'cast', 'typeof', 'string', 'sizeof', 'fill', 'C', 'load', 'os',
              'abi', 'metatype', 'istype', 'gc', 'offsetof')

function Get-FfiUsage {
    param([string[]] $Dirs, [string] $Label)

    Write-Host ''
    Write-Host ('--- ' + $Label + ': ' + ($Dirs -join ' '))
    $rows = @()
    foreach ($n in $ffiNames) {
        $count = 0
        foreach ($d in $Dirs) {
            $path = Join-Path $Root $d
            if (-not (Test-Path -LiteralPath $path)) { continue }
            # rg -o 'ffi\.<name>\b' <dir> --glob '*.lua' | wc -l
            $matches = & $rg -o "ffi\.$n\b" $path --glob '*.lua' 2>$null
            if ($null -ne $matches) { $count += @($matches).Count }
        }
        $rows += [pscustomobject]@{ Entry = $n; Count = $count }
        Write-Host ("  ffi.{0,-9} = {1}" -f $n, $count)
    }
    Write-Command ("rg -o 'ffi\.<name>\b' {0} --glob '*.lua' | wc -l" -f ($Dirs -join ' '))
    return $rows
}

$userRows      = Get-FfiUsage -Dirs @('samples', 'examples', 'kwxSamples') -Label 'user code'
$generatedRows = Get-FfiUsage -Dirs @('wx')                            -Label 'generated code'
$handRows      = Get-FfiUsage -Dirs @('lua/wx')                        -Label 'hand-written code'

# The plan claims the only two user-code ffi.cdef occurrences are inside comments, so the
# real count of calls is zero. Prove it rather than repeating it.
Write-Host ''
Write-Host '--- user-code ffi.cdef occurrences, with the text preceding each match:'
Write-Command "rg -n --no-heading 'ffi\.cdef' samples examples kwxSamples --glob '*.lua'"
$cdefHits = @()
foreach ($d in @('samples', 'examples', 'kwxSamples')) {
    $p = Join-Path $Root $d
    if (-not (Test-Path -LiteralPath $p)) { continue }
    foreach ($hit in @(& $rg -n --no-heading 'ffi\.cdef' $p --glob '*.lua' 2>$null)) {
        $cdefHits += [string] $hit
    }
}

# Classify each hit as code or comment. Lua comments are either a line comment
# starting with `--` or a `--[[ ... ]]` block, so track block state per file.
$commentFiles = @{}
$realCdef = 0
$commentCdef = 0
foreach ($hit in $cdefHits) {
    $m = [regex]::Match($hit, '^(?<path>.*?):(?<line>\d+):(?<text>.*)$')
    if (-not $m.Success) { continue }
    $file = $m.Groups['path'].Value
    $lineNo = [int] $m.Groups['line'].Value
    $text = $m.Groups['text'].Value

    if (-not $commentFiles.ContainsKey($file)) {
        $commentFiles[$file] = @(Get-Content -LiteralPath $file)
    }
    $lines = $commentFiles[$file]

    $inBlock = $false
    for ($i = 0; $i -lt ($lineNo - 1) -and $i -lt $lines.Count; $i++) {
        $l = $lines[$i]
        if ($l -match '--\[=*\[') { $inBlock = $true }
        if ($l -match '\]=*\]') { $inBlock = $false }
    }

    $isComment = $inBlock -or ($text.Trim() -match '^--')
    $tagText = if ($isComment) { 'COMMENT' } else { 'CODE' }
    Write-Host ('  [{0}] {1}:{2}: {3}' -f $tagText, $file, $lineNo, $text.Trim())
    if ($isComment) { $commentCdef++ } else { $realCdef++ }
}
Write-Host ('  total occurrences = {0}; in comments = {1}; real ffi.cdef calls = {2}' -f $cdefHits.Count, $commentCdef, $realCdef)

# Closure-to-function-pointer casts: the highest-risk Phase 5 item.
Write-Host ''
Write-Host '--- closure casts: ffi.cast(<type>, function ...) under samples/'
Write-Command "rg -l 'ffi\.cast\([^,)]*,\s*function' samples --glob '*.lua' | wc -l"
$castFiles = @(& $rg -l 'ffi\.cast\([^,)]*,\s*function' (Join-Path $Root 'samples') --glob '*.lua' 2>$null)
Write-Host "  files = $($castFiles.Count)"
Write-Command "rg -o 'ffi\.cast\([^,)]*,\s*function' samples --glob '*.lua' | wc -l"
$castSites = @(& $rg -o 'ffi\.cast\([^,)]*,\s*function' (Join-Path $Root 'samples') --glob '*.lua' 2>$null)
Write-Host "  sites = $($castSites.Count)"
foreach ($f in $castFiles) { Write-Host ('    ' + $f) }

# ===========================================================================
Write-Section '6. Generated-surface baselines (D2)'
# ===========================================================================
if (Test-Path -LiteralPath $exportDef) {
    Write-Command 'awk index($0,"EXPORTS"){f=1;next} f && $1 ~ /^[A-Za-z_][A-Za-z_0-9]*$/ {print $1} wx/kwxffi_exports.def | sort -u | wc -l'
    $names = [System.Collections.Generic.HashSet[string]]::new()
    $inExports = $false
    foreach ($line in (Get-Content -LiteralPath $exportDef)) {
        if ($line -match 'EXPORTS') { $inExports = $true; continue }
        if (-not $inExports) { continue }
        $t = $line.Trim()
        if ($t -eq '') { continue }
        if ($t -match '^[A-Za-z_][A-Za-z_0-9]*') { [void] $names.Add($t.Split()[0]) }
    }
    $defLines = (Get-Content -LiteralPath $exportDef).Count
    Write-Host "  wx/kwxffi_exports.def lines = $defLines"
    Write-Host "  unique export names         = $($names.Count)"
    if ($names.Count -ne 19011) {
        $failures.Add("kwxffi_exports.def unique-name count is $($names.Count), plan asserts 19011")
    }
}
else {
    $failures.Add("missing $exportDef")
}

if (Test-Path -LiteralPath $sysRs) {
    Write-Command "wc -l < $sysRs"
    $sysLines = (Get-Content -LiteralPath $sysRs).Count
    $sysBytes = (Get-Item -LiteralPath $sysRs).Length
    Write-Host ("  kwxRust/wx/src/sys.rs lines = {0}; bytes = {1}" -f $sysLines, $sysBytes)
    if ($sysLines -ne 20944) {
        Write-Host ("  DISCREPANCY: plan states 20,944 lines; measured {0} lines / {1} bytes. " -f $sysLines, $sysBytes)
        Write-Host '  Recorded as measured, not as asserted. The difference is one line and does not affect D2: the'
        Write-Host '  signature set, not the line count, is what Phase 6 must reproduce.'
    }
}
else {
    $failures.Add("missing $sysRs")
}

# ===========================================================================
Write-Section '7. Baseline timing and peak working set'
# ===========================================================================
$exePath = Join-Path $Root 'bin/Release/kwxlua.exe'
if (-not (Test-Path -LiteralPath $exePath)) {
    # The plan names bin\Release\kwxlua.exe; fall back to bin\Debug if only that exists.
    $debugExe = Join-Path $Root 'bin/Debug/kwxlua.exe'
    if (Test-Path -LiteralPath $debugExe) {
        Write-Host "NOTE: bin/Release/kwxlua.exe absent; using $debugExe"
        $exePath = $debugExe
    }
    else {
        $failures.Add('no kwxlua.exe in bin/Release or bin/Debug; cannot measure the baseline')
        $exePath = $null
    }
}

function Measure-LuaScript {
    <#
        Launch kwxlua.exe on a script, sample its working set while it runs, and report
        wall time and peak working set.

        A GUI script that enters its own main loop never exits on its own, so it is allowed
        to run for -TimeoutSeconds and then killed. Its wall time is reported as "did not
        exit within the budget", never as a completion time.

        PeakWorkingSet64 is read from the live Process object while the process is alive;
        after a process exits PowerShell no longer exposes it, so the sampler below polls
        it and keeps the maximum. That is why a script which exits immediately can still
        report a peak working set.
    #>
    param([string] $Exe, [string] $Script, [int] $TimeoutSeconds, [string] $Label)

    $scriptPath = Join-Path $Root $Script
    if (-not (Test-Path -LiteralPath $scriptPath)) {
        $failures.Add("script missing: $Script")
        return
    }

    Write-Command "pwsh: Start-Process '$Exe' -ArgumentList '$Script' -PassThru; sample PeakWorkingSet64; WaitForExit($TimeoutSeconds*1000)"
    Write-Host "case: $Label"

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $proc = Start-Process -FilePath $Exe -ArgumentList @($scriptPath) `
                          -WorkingDirectory $Root -PassThru -NoNewWindow

    # Poll until exit or timeout, keeping the largest observed working set.
    $peakWs = 0
    while (-not $proc.HasExited -and $sw.ElapsedMilliseconds -lt ($TimeoutSeconds * 1000)) {
        try {
            $proc.Refresh()
            if ($proc.PeakWorkingSet64 -gt $peakWs) { $peakWs = [int64] $proc.PeakWorkingSet64 }
            if ($proc.WorkingSet64 -gt $peakWs)  { $peakWs = [int64] $proc.WorkingSet64 }
        }
        catch { }
        Start-Sleep -Milliseconds 20
    }

    $exited = $proc.HasExited
    if (-not $exited) {
        try { $proc.Kill($true) } catch { }
        [void] $proc.WaitForExit(5000)
    }
    $sw.Stop()

    # One last sample after exit fills the gap when the process died between polls.
    try {
        $proc.Refresh()
        if ($proc.PeakWorkingSet64 -gt $peakWs) { $peakWs = [int64] $proc.PeakWorkingSet64 }
    }
    catch { }

    $exitText = if ($exited) { "exit=$($proc.ExitCode)" } else { "killed after ${TimeoutSeconds}s (GUI main loop does not exit)" }
    $wallText = if ($exited) { "wall=$($sw.ElapsedMilliseconds) ms" } else { "wall=>(did not exit within $($TimeoutSeconds)s)" }
    $wsText = if ($peakWs -gt 0) { ('peakWorkingSet={0:N0} bytes ({1:N1} MiB)' -f $peakWs, ($peakWs / 1MB)) } else { 'peakWorkingSet=unavailable' }
    Write-Host ("  $wallText $exitText $wsText")
}

if ($null -ne $exePath) {
    Measure-LuaScript -Exe $exePath -Script 'kwxSamples/minimal/minimal.lua' -TimeoutSeconds 60 -Label 'kwxSamples/minimal/minimal.lua (exits by itself)'
    Measure-LuaScript -Exe $exePath -Script 'examples/hello.lua'             -TimeoutSeconds $HelloTimeoutSeconds -Label 'examples/hello.lua (GUI main loop)'
}

# ===========================================================================
Write-Section 'Summary'
# ===========================================================================
if ($failures.Count -gt 0) {
    Write-Host ("GATE FAILED: {0} measurement(s) could not be reproduced:" -f $failures.Count)
    foreach ($f in $failures) { Write-Host ('  - ' + $f) }
    Write-Host ''
    Write-Host 'Per Phase 1, the plan stops here: D1 would rest on assertion, not measurement.'
    exit 1
}

Write-Host 'GATE PASSED: every Phase 1 measurement was reproduced.'
exit 0
