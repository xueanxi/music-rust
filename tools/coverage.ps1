#Requires -Version 5.1
<#
.SYNOPSIS
    Line-coverage gate for music-rust: llvm-cov + positive per-file whitelist + baseline.

.DESCRIPTION
    Runs `cargo llvm-cov --workspace --all-targets --lcov` and parses the lcov
    `SF:`/`DA:` records directly (no external modules). Every path listed in
    tools/coverage-whitelist.txt must have an lcov record and 100% line coverage;
    a missing record is a failure so a rename cannot silently disable the gate.

    The global line percentage must stay >= -MinGlobal (default 90), and, when a
    baseline exists, must not drop by more than -MaxDrop points (default 0.5).

.PARAMETER Update
    Rewrite tools/coverage-baseline.json with the current numbers. The gate result
    is still reported and the exit code still reflects it.

.PARAMETER SelfTest
    Parse tools/tests/sample-100.lcov and sample-90.lcov and assert the gate
    passes 100% and fails 90% / a missing record. Does not run cargo.

.PARAMETER LcovPath
    lcov output path, relative to the repository root.

.PARAMETER WhitelistPath
    Positive whitelist, relative to the repository root.

.PARAMETER BaselinePath
    Baseline JSON, relative to the repository root.

.PARAMETER MinGlobal
    Minimum global line percentage (default 90).

.PARAMETER MaxDrop
    Maximum allowed drop from the baseline, in percentage points (default 0.5).

.EXIT CODES
    0  gate passed
    1  gate failed (whitelist, global threshold, baseline drop, cargo failure)
    2  coverage tool missing (cargo or cargo-llvm-cov)
#>
[CmdletBinding()]
param(
    [switch]$Update,
    [switch]$SelfTest,
    [string]$LcovPath = 'target/coverage.lcov',
    [string]$WhitelistPath = 'tools/coverage-whitelist.txt',
    [string]$BaselinePath = 'tools/coverage-baseline.json',
    [string]$ExcludePath = 'tools/coverage-exclude.txt',
    [double]$MinGlobal = 90.0,
    [double]$MaxDrop = 0.5
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

$script:Root = Split-Path -Parent $PSScriptRoot

function Resolve-RepoPath {
    param([string]$Path)
    if ([System.IO.Path]::IsPathRooted($Path)) {
        return [System.IO.Path]::GetFullPath($Path)
    }
    return [System.IO.Path]::GetFullPath((Join-Path $script:Root $Path))
}

# lcov emits the absolute path it saw, which on Windows uses backslashes and may
# differ in case from the whitelist. Normalize once and compare lower-case.
function ConvertTo-NormalizedPath {
    param([string]$Path)
    return ($Path.Trim() -replace '\\', '/').ToLowerInvariant()
}

# Keep the baseline portable: never write this worktree's absolute path into a
# committed JSON file. Paths outside the repo stay absolute on purpose.
function ConvertTo-RepoRelativePath {
    param([string]$Path)
    $normalized = $Path -replace '\\', '/'
    $rootNormalized = ($script:Root -replace '\\', '/').TrimEnd('/')
    $prefix = $rootNormalized + '/'
    if ($normalized.StartsWith($prefix, [System.StringComparison]::OrdinalIgnoreCase)) {
        return $normalized.Substring($prefix.Length)
    }
    return $normalized
}

function Read-Whitelist {
    param([string]$Path)
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "whitelist not found: $Path"
    }
    $entries = @()
    $seen = @{}
    $lineNo = 0
    foreach ($raw in [System.IO.File]::ReadAllLines($Path)) {
        $lineNo++
        $line = $raw.Trim()
        if ($line.Length -eq 0 -or $line.StartsWith('#')) { continue }
        $normalized = ConvertTo-NormalizedPath $line
        if ($seen.ContainsKey($normalized)) { continue }
        $seen[$normalized] = $true
        $entries += $line
    }
    return $entries
}

function Read-Lcov {
    param([string]$Path)
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "lcov file not found: $Path"
    }

    $files = @{}
    $order = New-Object 'System.Collections.Generic.List[string]'
    $current = $null
    $lineNo = 0

    foreach ($raw in [System.IO.File]::ReadAllLines($Path)) {
        $lineNo++
        $line = $raw.Trim()
        if ($line.StartsWith('SF:')) {
            $sf = $line.Substring(3).Trim()
            if ($sf.Length -eq 0) { throw "lcov:$lineNo empty SF record" }
            $key = ConvertTo-NormalizedPath $sf
            if (-not $files.ContainsKey($key)) {
                # Keep the first spelling for display; the key handles case/slashes.
                $files[$key] = @{
                    Path  = ($sf -replace '\\', '/')
                    Lines = @{}
                }
                $order.Add($key)
            }
            $current = $files[$key]
        }
        elseif ($line.StartsWith('DA:')) {
            if ($null -eq $current) { throw "lcov:$lineNo DA record before SF record" }
            $parts = $line.Substring(3).Split(',')
            if ($parts.Length -lt 2) { throw "lcov:$lineNo malformed DA record: $line" }
            $lineNumber = [int]0
            $hitCount = [long]0
            if (-not [int]::TryParse($parts[0], [ref]$lineNumber) -or $lineNumber -le 0) {
                throw "lcov:$lineNo bad line number: $($parts[0])"
            }
            if (-not [long]::TryParse($parts[1], [ref]$hitCount) -or $hitCount -lt 0) {
                throw "lcov:$lineNo bad hit count: $($parts[1])"
            }
            $lines = $current['Lines']
            # The same file can appear more than once after merging; a line counts
            # as covered if any record hit it.
            if (-not $lines.ContainsKey($lineNumber) -or $hitCount -gt $lines[$lineNumber]) {
                $lines[$lineNumber] = $hitCount
            }
        }
        elseif ($line -eq 'end_of_record') {
            $current = $null
        }
    }

    $summaries = @()
    foreach ($key in $order) {
        $lines = $files[$key]['Lines']
        $covered = 0
        $total = 0
        $uncovered = New-Object 'System.Collections.Generic.List[int]'
        foreach ($lineNumber in ($lines.Keys | Sort-Object)) {
            $total++
            if ($lines[$lineNumber] -gt 0) {
                $covered++
            }
            else {
                $uncovered.Add([int]$lineNumber)
            }
        }
        $percent = 0.0
        if ($total -gt 0) { $percent = 100.0 * $covered / $total }
        $summaries += [pscustomobject]@{
            Path      = $files[$key]['Path']
            Key       = $key
            Covered   = $covered
            Total     = $total
            Percent   = $percent
            Uncovered = @($uncovered)
        }
    }
    return $summaries
}

function Get-GlobalSummary {
    param([object[]]$Summaries)
    $covered = 0
    $total = 0
    foreach ($summary in $Summaries) {
        $covered += $summary.Covered
        $total += $summary.Total
    }
    $percent = 0.0
    if ($total -gt 0) { $percent = 100.0 * $covered / $total }
    return [pscustomobject]@{
        Covered = $covered
        Total   = $total
        Percent = $percent
    }
}

function Invoke-WhitelistGate {
    param([string[]]$Entries, [object[]]$Summaries)

    $rows = @()
    $failures = @()
    $coveredTotal = 0
    $lineTotal = 0
    $matchedKeys = @{}

    foreach ($entry in $Entries) {
        $needle = ConvertTo-NormalizedPath $entry
        $found = @($Summaries | Where-Object { $_.Key.Contains($needle) })

        if ($found.Count -eq 0) {
            $rows += [pscustomobject]@{
                Entry = $entry; Path = $entry; Covered = 0; Total = 0
                Percent = $null; Status = 'MISSING'
            }
            $failures += "missing lcov record for whitelist entry: $entry"
            continue
        }

        if ($found.Count -gt 1) {
            $paths = ($found | ForEach-Object { $_.Path }) -join '; '
            $rows += [pscustomobject]@{
                Entry = $entry; Path = $entry; Covered = 0; Total = 0
                Percent = $null; Status = 'AMBIGUOUS'
            }
            $failures += "ambiguous whitelist entry '$entry' matches $($found.Count) files: $paths"
            continue
        }

        $summary = $found[0]
        $coveredTotal += $summary.Covered
        $lineTotal += $summary.Total
        $matchedKeys[$summary.Key] = $true

        $status = 'OK'
        if ($summary.Total -le 0) {
            $status = 'EMPTY'
            $failures += "no executable lines in whitelisted file: $entry"
        }
        elseif ($summary.Covered -ne $summary.Total) {
            $status = 'FAIL'
            $pct = '{0:N2}' -f $summary.Percent
            $failures += ("{0}: {1}/{2} lines ({3}%), uncovered: {4}" -f `
                $entry, $summary.Covered, $summary.Total, $pct, ($summary.Uncovered -join ','))
        }

        $rows += [pscustomobject]@{
            Entry   = $entry
            Path    = $summary.Path
            Covered = $summary.Covered
            Total   = $summary.Total
            Percent = $summary.Percent
            Status  = $status
        }
    }

    $percent = 0.0
    if ($lineTotal -gt 0) { $percent = 100.0 * $coveredTotal / $lineTotal }
    return [pscustomobject]@{
        Rows         = $rows
        Failures     = $failures
        Covered      = $coveredTotal
        Total        = $lineTotal
        Percent      = $percent
        MatchedKeys  = $matchedKeys
    }
}

function Write-CoverageTable {
    param($Gate, [object[]]$Summaries)
    Write-Host ''
    Write-Host ('{0,-64} {1,11} {2,8}  {3}' -f 'file', 'lines', 'pct', 'gate')
    Write-Host ('-' * 98)
    foreach ($row in $Gate.Rows) {
        $lines = '-'
        if ($row.Total -gt 0) { $lines = "$($row.Covered)/$($row.Total)" }
        $pct = 'n/a'
        if ($null -ne $row.Percent) { $pct = '{0:N2}%' -f $row.Percent }
        Write-Host ('{0,-64} {1,11} {2,8}  {3}' -f $row.Path, $lines, $pct, $row.Status)
    }
    Write-Host ('-' * 98)

    $whitelistPct = '{0:N2}' -f $Gate.Percent
    Write-Host ("whitelisted files: {0}  lines: {1}/{2} ({3}%)" -f `
        $Gate.Rows.Count, $Gate.Covered, $Gate.Total, $whitelistPct)

    $ignored = @($Summaries | Where-Object { -not $Gate.MatchedKeys.ContainsKey($_.Key) })
    $ignoredSummary = Get-GlobalSummary $ignored
    Write-Host ("ignored (not whitelisted): {0} files, {1}/{2} lines" -f `
        $ignored.Count, $ignoredSummary.Covered, $ignoredSummary.Total)
}

function Read-Baseline {
    param([string]$Path)
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { return $null }
    $text = [System.IO.File]::ReadAllText($Path)
    try {
        $baseline = $text | ConvertFrom-Json
    }
    catch {
        throw "baseline is not valid JSON: $Path ($($_.Exception.Message))"
    }
    if ($null -eq $baseline.global -or $null -eq $baseline.global.percent) {
        throw "baseline has no global.percent: $Path"
    }
    return $baseline
}

function Write-Baseline {
    param([string]$Path, $Global, [object[]]$Summaries)
    $fileMap = [ordered]@{}
    foreach ($summary in $Summaries) {
        $fileMap[(ConvertTo-RepoRelativePath $summary.Path)] = [ordered]@{
            covered = $summary.Covered
            total   = $summary.Total
            percent = [math]::Round($summary.Percent, 4)
        }
    }
    $baseline = [ordered]@{
        schema       = 1
        generated_at = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
        metric       = 'lines'
        command      = 'cargo llvm-cov --workspace --all-targets --lcov --output-path target/coverage.lcov'
        global       = [ordered]@{
            covered = $Global.Covered
            total   = $Global.Total
            percent = [math]::Round($Global.Percent, 4)
        }
        files        = $fileMap
    }
    $json = $baseline | ConvertTo-Json -Depth 6
    $directory = Split-Path -Parent $Path
    if ($directory -and -not (Test-Path -LiteralPath $directory -PathType Container)) {
        $null = New-Item -ItemType Directory -Path $directory -Force
    }
    [System.IO.File]::WriteAllText(
        $Path,
        $json + [Environment]::NewLine,
        (New-Object System.Text.UTF8Encoding($false))
    )
    Write-Host "baseline written: $Path"
}

function Invoke-SelfTest {
    $tests = Join-Path $PSScriptRoot 'tests'
    $passed = 0
    $failed = 0

    # 1) 100% sample: backslash path + upper-case spelling must still match.
    $summaries = @(Read-Lcov -Path (Join-Path $tests 'sample-100.lcov'))
    $gate = Invoke-WhitelistGate -Entries @('sample100/src/lib.rs') -Summaries $summaries
    if ($gate.Total -eq 3 -and $gate.Covered -eq 3 -and @($gate.Failures).Count -eq 0) {
        Write-Host 'PASS  sample-100.lcov -> 3/3 (100.00%), gate OK'
        $passed++
    }
    else {
        Write-Host ('FAIL  sample-100.lcov -> {0}/{1}, expected 3/3 with no failures' -f `
            $gate.Covered, $gate.Total)
        foreach ($failure in $gate.Failures) { Write-Host "      $failure" }
        $failed++
    }

    # 2) 90% sample must fail the per-file 100% rule and name the dead lines.
    $summaries = @(Read-Lcov -Path (Join-Path $tests 'sample-90.lcov'))
    $gate = Invoke-WhitelistGate -Entries @('sample90/src/lib.rs') -Summaries $summaries
    $failureText = @($gate.Failures) -join ' '
    if ($gate.Total -eq 20 -and $gate.Covered -eq 18 -and @($gate.Failures).Count -eq 1 -and
        $failureText -match '19,20') {
        Write-Host 'PASS  sample-90.lcov -> 18/20 (90.00%), gate correctly FAIL (lines 19,20)'
        $passed++
    }
    else {
        Write-Host ('FAIL  sample-90.lcov -> {0}/{1}, expected 18/20, one failure, lines 19,20' -f `
            $gate.Covered, $gate.Total)
        foreach ($failure in $gate.Failures) { Write-Host "      $failure" }
        $failed++
    }

    # 3) A whitelist entry with no lcov record must fail, not be skipped.
    $summaries = @(Read-Lcov -Path (Join-Path $tests 'sample-100.lcov'))
    $gate = Invoke-WhitelistGate -Entries @('sample-missing/src/lib.rs') -Summaries $summaries
    if (@($gate.Failures).Count -eq 1 -and $gate.Rows[0].Status -eq 'MISSING') {
        Write-Host 'PASS  missing record -> gate correctly FAIL (MISSING)'
        $passed++
    }
    else {
        Write-Host 'FAIL  missing record -> expected one MISSING failure'
        foreach ($failure in $gate.Failures) { Write-Host "      $failure" }
        $failed++
    }

    Write-Host ''
    Write-Host ("SelfTest: {0} passed, {1} failed" -f $passed, $failed)
    if ($failed -gt 0) { return 1 }
    return 0
}

if ($SelfTest) {
    $selfTestCode = Invoke-SelfTest
    exit $selfTestCode
}

try {
    $lcovFull = Resolve-RepoPath $LcovPath
    $whitelistFull = Resolve-RepoPath $WhitelistPath
    $baselineFull = Resolve-RepoPath $BaselinePath

    $cargo = Get-Command cargo -ErrorAction SilentlyContinue
    if ($null -eq $cargo) {
        Write-Host 'coverage tool missing: cargo is not on PATH'
        exit 2
    }
    $null = & cargo llvm-cov --version 2>&1
    if ($LASTEXITCODE -ne 0) {
        Write-Host 'coverage tool missing: cargo-llvm-cov is not installed (cargo install cargo-llvm-cov)'
        exit 2
    }

    Write-Host "== llvm-cov (workspace, all targets) =="
    Push-Location $script:Root
    try {
        & cargo llvm-cov --workspace --all-targets --lcov --output-path $LcovPath
        $covExit = $LASTEXITCODE
    }
    finally {
        Pop-Location
    }
    if ($covExit -ne 0) {
        Write-Host "coverage run failed (exit $covExit); see the test output above"
        exit 1
    }

    if (-not (Test-Path -LiteralPath $lcovFull -PathType Leaf)) {
        Write-Host "coverage run produced no lcov file: $lcovFull"
        exit 1
    }

    $entries = @(Read-Whitelist $whitelistFull)
    if ($entries.Count -eq 0) {
        Write-Host "whitelist is empty: $whitelistFull"
        exit 1
    }

    $summaries = @(Read-Lcov -Path $lcovFull)
    $excludeFull = Join-Path $script:Root $ExcludePath
    if (-not (Test-Path -LiteralPath $excludeFull -PathType Leaf)) {
        Write-Host "exclude list is missing: $excludeFull"
        exit 1
    }
    $excludePatterns = @(Get-Content -LiteralPath $excludeFull |
        ForEach-Object { $_.Trim() } |
        Where-Object { $_ -ne '' -and -not $_.StartsWith('#') } |
        ForEach-Object { '*crates/' + ($_.Replace([char]92, '/')) })
    $isExcluded = {
        param($key)
        $normalized = $key.Replace([char]92, '/')
        foreach ($pattern in $excludePatterns) {
            if ($normalized -like $pattern) { return $true }
        }
        return $false
    }
    $excluded = @($summaries | Where-Object { & $isExcluded $_.Key })
    $kept = @($summaries | Where-Object { -not (& $isExcluded $_.Key) })
    $excludedSummary = Get-GlobalSummary $excluded
    $global = Get-GlobalSummary $kept
    $gate = Invoke-WhitelistGate -Entries $entries -Summaries $summaries

    Write-CoverageTable -Gate $gate -Summaries $summaries
    Write-Host ("excluded from global: {0} files, {1}/{2} lines (desktop glue)" -f `
        $excluded.Count, $excludedSummary.Covered, $excludedSummary.Total)
    Write-Host ("global lines: {0}/{1} ({2:N2}%)" -f `
        $global.Covered, $global.Total, $global.Percent)

    $failed = $false

    if (@($gate.Failures).Count -gt 0) {
        $failed = $true
        foreach ($failure in $gate.Failures) { Write-Host "FAIL: $failure" }
    }

    if ($global.Total -eq 0) {
        $failed = $true
        Write-Host 'FAIL: no coverage data in lcov'
    }
    elseif ($global.Percent -lt $MinGlobal) {
        $failed = $true
        Write-Host ("FAIL: global {0:N2}% is below the {1:N2}% minimum" -f `
            $global.Percent, $MinGlobal)
    }
    else {
        Write-Host ("global gate: {0:N2}% >= {1:N2}%" -f $global.Percent, $MinGlobal)
    }

    if ($Update) {
        if ($global.Total -gt 0) {
            Write-Baseline -Path $baselineFull -Global $global -Summaries $summaries
        }
        else {
            $failed = $true
            Write-Host 'FAIL: refusing to write a baseline without coverage data'
        }
    }
    else {
        $baseline = Read-Baseline $baselineFull
        if ($null -eq $baseline) {
            Write-Host "baseline: none at $baselineFull (first run; use -Update once green)"
        }
        else {
            $baselinePercent = [double]$baseline.global.percent
            $drop = $baselinePercent - $global.Percent
            if ($drop -gt $MaxDrop) {
                $failed = $true
                Write-Host ("FAIL: global dropped {0:N2} points ({1:N2}% -> {2:N2}%), allowed {3:N2}" -f `
                    $drop, $baselinePercent, $global.Percent, $MaxDrop)
            }
            else {
                Write-Host ("baseline: {0:N2}%, current {1:N2}% (drop {2:N2}, allowed {3:N2})" -f `
                    $baselinePercent, $global.Percent, $drop, $MaxDrop)
            }
        }
    }

    if ($failed) {
        Write-Host 'GATE FAILED'
        exit 1
    }
    Write-Host 'GATE PASSED'
    exit 0
}
catch {
    Write-Host "ERROR: $($_.Exception.Message)"
    exit 1
}
