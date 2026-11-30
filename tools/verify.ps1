#Requires -Version 5.1
<#
.SYNOPSIS
    Verification entry point for music-rust.

.DESCRIPTION
    Always checks the build drive has at least 5 GB free first: a full target dir is
    ~2.6 GB and a full disk leaves a half-written target behind rustc.

    Tiers:
      (default)   metadata + fmt + clippy + test
      -Quick      metadata + fmt + clippy
      -Full       metadata + fmt + clippy + test + coverage
      -Coverage   coverage only
      -E2E        the four process-level scenarios (music-app/tests/e2e.rs)
      -Mem        desktop memory baseline (release, off-screen window)

.EXIT CODES
    0  selected tier passed
    1  a check failed (including < 5 GB free on the build drive)
    2  conflicting switches
#>
[CmdletBinding()]
param(
    [switch]$Quick,
    [switch]$Full,
    [switch]$Coverage,
    [switch]$E2E,
    [switch]$Mem
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$minFreeBytes = 5GB

$modes = @()
if ($Quick) { $modes += 'Quick' }
if ($Full) { $modes += 'Full' }
if ($Coverage) { $modes += 'Coverage' }
if ($E2E) { $modes += 'E2E' }
if ($Mem) { $modes += 'Mem' }
if ($modes.Count -gt 1) {
    Write-Host "error: choose at most one of -Quick, -Full, -Coverage, -E2E, -Mem (got: $($modes -join ', '))"
    exit 2
}

function Get-BuildRoot {
    $target = $env:CARGO_TARGET_DIR
    if ([string]::IsNullOrWhiteSpace($target)) { return $root }
    if ([System.IO.Path]::IsPathRooted($target)) {
        return [System.IO.Path]::GetFullPath($target)
    }
    return [System.IO.Path]::GetFullPath((Join-Path $root $target))
}

function Assert-BuildDriveFreeSpace {
    $buildRoot = Get-BuildRoot
    $pathRoot = [System.IO.Path]::GetPathRoot($buildRoot)
    if ([string]::IsNullOrEmpty($pathRoot) -or $pathRoot.Length -lt 2 -or $pathRoot[1] -ne ':') {
        Write-Host "error: cannot determine the build drive from '$buildRoot'"
        exit 1
    }
    $driveName = $pathRoot.Substring(0, 1)
    $drive = Get-PSDrive -Name $driveName -ErrorAction SilentlyContinue
    if ($null -eq $drive -or $null -eq $drive.Free) {
        Write-Host "error: cannot read free space for build drive ${driveName}:"
        exit 1
    }
    $free = [double]$drive.Free
    $freeGb = $free / 1GB
    Write-Host ("== disk preflight == build drive {0}: {1:N2} GB free (need >= {2:N1} GB)" -f `
        $driveName, $freeGb, ($minFreeBytes / 1GB))
    if ($free -lt $minFreeBytes) {
        Write-Host ("error: build drive {0}: has only {1:N2} GB free; free at least {2:N1} GB first" -f `
            $driveName, $freeGb, ($minFreeBytes / 1GB))
        exit 1
    }
}

Assert-BuildDriveFreeSpace

$runMetadata = $modes.Count -eq 0 -or $Quick -or $Full
$runFmt = $modes.Count -eq 0 -or $Quick -or $Full
$runClippy = $modes.Count -eq 0 -or $Quick -or $Full
$runTests = $modes.Count -eq 0 -or $Full
$runCoverage = $Full -or $Coverage
$runE2E = $E2E
$runMem = $Mem

Push-Location $root
try {
    if ($runMetadata) {
        Write-Host '== cargo metadata =='
        cargo metadata --locked --format-version 1 > $null
        if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
    }

    if ($runFmt) {
        Write-Host '== fmt =='
        cargo fmt --all -- --check
        if ($LASTEXITCODE -ne 0) { throw 'rustfmt failed' }
    }

    if ($runClippy) {
        Write-Host '== clippy =='
        cargo clippy --workspace --all-targets -- -D warnings
        if ($LASTEXITCODE -ne 0) { throw 'clippy failed' }
    }

    if ($runTests) {
        Write-Host '== test =='
        cargo test --workspace
        if ($LASTEXITCODE -ne 0) { throw 'tests failed' }
    }

    if ($runE2E) {
        Write-Host '== e2e =='
        cargo test -p music-app --test e2e -- --test-threads=1
        if ($LASTEXITCODE -ne 0) { throw 'e2e failed' }
    }

    if ($runMem) {
        Write-Host '== memory =='
        $exe = Join-Path $root 'target/release/music-rust.exe'
        if (-not (Test-Path -LiteralPath $exe)) {
            throw "release binary missing: $exe (run: cargo build --release -p music-app)"
        }
        $memDir = Join-Path $root 'target/mem-data'
        $library = Join-Path $memDir 'library.json'
        if (-not (Test-Path -LiteralPath $library)) {
            New-Item -ItemType Directory -Path $memDir -Force | Out-Null
            $tracks = New-Object System.Collections.Generic.List[object]
            for ($i = 0; $i -lt 5000; $i++) {
                $path = "C:\perf	rack{0:D5}.mp3" -f $i
                $tracks.Add([pscustomobject]@{
                    id = $path.ToLowerInvariant(); path = $path; title = ("perf {0:D5}" -f $i)
                    artist = 'perf'; album = 'perf'; duration_ms = 180000; problem = $null; added_seq = $i
                })
            }
            $json = @{ version = 1; folders = @(); tracks = $tracks.ToArray(); favorites = @() } |
                ConvertTo-Json -Depth 5 -Compress
            [System.IO.File]::WriteAllText($library, $json)
        }
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File `
            (Join-Path $PSScriptRoot 'mem-baseline.ps1') -Exe $exe -DataDir $memDir `
            -Label 'idle 900x600, 5000 rows' -Append
        if ($LASTEXITCODE -ne 0) { throw 'memory baseline failed' }
    }

    if ($runCoverage) {
        Write-Host '== coverage =='
        $coverageScript = Join-Path $PSScriptRoot 'coverage.ps1'
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $coverageScript
        if ($LASTEXITCODE -ne 0) {
            throw "coverage gate failed (exit $LASTEXITCODE)"
        }
    }

    Write-Host 'OK'
}
finally {
    Pop-Location
}
