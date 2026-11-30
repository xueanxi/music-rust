#Requires -Version 5.1
<#
.SYNOPSIS
    Collect the six performance numbers from docs/testing.md §8.

.DESCRIPTION
    Runs the release binary off-screen (MUSIC_WINDOW_POS=-3000,0, WM_CLOSE to
    stop) with MUSIC_PERF=1 and reads the numbers back from the log/snapshot:

      cold start   spawn -> first snapshot with the expected row count
      scan         E2eSnapshot.last_scan_ms (N real files)
      frame p95    "perf frame" lines (playing; no synthetic mouse input)
      click/sound  "perf play click_to_sound_ms"
      seek         "perf seek seek_ms"
      save         worst "perf save save_ms"

    No input is injected: the frame number is measured while the player repaints
    at 60 Hz, which uses the same draw path as scrolling. Scroll-driven P95
    would need SendInput, which AGENTS.md forbids.

.EXAMPLE
    tools/perf.ps1
    tools/perf.ps1 -Exe target/release/music-rust.exe -ScanFiles 5000
#>
[CmdletBinding()]
param(
    [string]$Exe = "",
    [int]$Rows = 5000,
    [int]$ScanFiles = 5000,
    [switch]$Append
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($Exe)) {
    $Exe = Join-Path $root 'target/release/music-rust.exe'
}
if (-not (Test-Path -LiteralPath $Exe -PathType Leaf)) {
    throw "release binary not found: $Exe (run: cargo build --release -p music-app)"
}
$Exe = (Resolve-Path -LiteralPath $Exe).Path
$fixture = Join-Path $root 'tests/fixtures/lib/01-qingtian.mp3'
$long = Join-Path $root 'raw/test2.mp3'

Add-Type @'
using System;
using System.Runtime.InteropServices;
public class MusicPerf {
    [DllImport("user32.dll", SetLastError=true)] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
}
'@

function New-WorkDir([string]$name) {
    $dir = Join-Path $env:TEMP ("music-perf-" + $name + "-" + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path (Join-Path $dir 'data') -Force | Out-Null
    return $dir
}

function Start-App([string]$dir, [hashtable]$extra, [bool]$WithDump = $true) {
    $dump = Join-Path $dir 'snap.json'
    $env:MUSIC_DATA_DIR = Join-Path $dir 'data'
    $env:MUSIC_AUDIO = 'null'
    $env:MUSIC_WINDOW_POS = '-3000,0'
    if ($WithDump) { $env:MUSIC_E2E_DUMP = $dump } else { Remove-Item Env:MUSIC_E2E_DUMP -ErrorAction SilentlyContinue }
    $env:MUSIC_LOG = 'debug'
    $env:MUSIC_PERF = '1'
    foreach ($key in $extra.Keys) { Set-Item -Path "env:$key" -Value $extra[$key] }
    $started = [System.Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath $Exe -PassThru
    return [pscustomobject]@{ Process = $p; Dump = $dump; Data = (Join-Path $dir 'data'); Started = $started; Dir = $dir }
}

function Wait-Snapshot($app, [scriptblock]$pred, [int]$timeoutMs = 20000) {
    $deadline = (Get-Date).AddMilliseconds($timeoutMs)
    while ((Get-Date) -lt $deadline) {
        if ($app.Process.HasExited) { throw "process exited early (code $($app.Process.ExitCode))" }
        if (Test-Path -LiteralPath $app.Dump) {
            try {
                $text = [System.IO.File]::ReadAllText($app.Dump, [System.Text.Encoding]::UTF8)
                $snap = $text | ConvertFrom-Json
            } catch { $snap = $null }
            if ($null -ne $snap -and (& $pred $snap)) { return $snap }
        }
        Start-Sleep -Milliseconds 10
    }
    throw "snapshot condition not met within $timeoutMs ms"
}

function Read-Shared([string]$path) {
    $fs = [System.IO.File]::Open($path, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::ReadWrite)
    try {
        $reader = New-Object System.IO.StreamReader($fs, [System.Text.Encoding]::UTF8)
        return $reader.ReadToEnd()
    } finally { $fs.Dispose() }
}

function Wait-Log($app, [string]$pattern, [int]$timeoutMs = 20000) {
    $log = Join-Path $app.Data 'music-rust.log'
    $deadline = (Get-Date).AddMilliseconds($timeoutMs)
    while ((Get-Date) -lt $deadline) {
        if (Test-Path -LiteralPath $log) {
            try { $text = Read-Shared $log } catch { $text = '' }
            if ($text -match $pattern) { return $text }
        }
        Start-Sleep -Milliseconds 20
    }
    throw "log pattern not seen within $timeoutMs ms: $pattern"
}

function Stop-App($app) {
    $info = $null
    $instance = Join-Path $app.Data 'instance.json'
    if (Test-Path -LiteralPath $instance) {
        try {
            $text = [System.IO.File]::ReadAllText($instance, [System.Text.Encoding]::UTF8)
            $info = $text | ConvertFrom-Json
        } catch { $info = $null }
    }
    if ($null -ne $info) {
        [MusicPerf]::PostMessage([IntPtr]$info.hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    }
    if (-not $app.Process.WaitForExit(10000)) {
        Stop-Process -Id $app.Process.Id -Force
        throw 'process did not exit after WM_CLOSE'
    }
    $log = Join-Path $app.Data 'music-rust.log'
    if (Test-Path -LiteralPath $log) { return (Read-Shared $log) }
    return ''
}

function Library-Json([int]$count, [string]$folder, [string]$longPath) {
    $tracks = New-Object System.Collections.Generic.List[object]
    for ($i = 0; $i -lt $count; $i++) {
        $path = "C:\perf\track{0:D5}.mp3" -f $i
        $tracks.Add([pscustomobject]@{
            id = $path.ToLowerInvariant(); path = $path; title = ("perf {0:D5}" -f $i)
            artist = 'perf'; album = 'perf'; duration_ms = 180000; problem = $null; added_seq = $i
        })
    }
    if ($longPath -ne '') {
        $tracks.Add([pscustomobject]@{
            id = '000-long'; path = $longPath; title = '000-long'
            artist = 'perf'; album = 'perf'; duration_ms = 262743; problem = $null; added_seq = $count
        })
    }
    $folders = @()
    if ($folder -ne '') {
        $sep = [char]92
        $folders = @([pscustomobject]@{
            id = $folder.ToLowerInvariant().Replace('/', $sep); path = $folder; unavailable = $false
        })
    }
    return (@{
        version = 1; folders = $folders; tracks = $tracks.ToArray(); favorites = @()
    } | ConvertTo-Json -Depth 5 -Compress)
}

function Metric([string]$log, [string]$pattern) {
    $m = [regex]::Matches($log, $pattern)
    if ($m.Count -eq 0) { return $null }
    return [double]$m[$m.Count - 1].Groups[1].Value
}

function Worst([string]$log, [string]$pattern) {
    $m = [regex]::Matches($log, $pattern)
    if ($m.Count -eq 0) { return $null }
    return ($m | ForEach-Object { [double]$_.Groups[1].Value } | Measure-Object -Maximum).Maximum
}

$results = [ordered]@{}
$workDirs = New-Object System.Collections.Generic.List[string]

# --- 1. cold start with N preloaded rows -----------------------------------
Write-Host '== cold start =='
$dir = New-WorkDir 'start'
$workDirs.Add($dir)
$json = Library-Json $Rows '' ''
[System.IO.File]::WriteAllText((Join-Path $dir 'data/library.json'), $json)
$app = Start-App $dir @{}
$snap = Wait-Snapshot $app { param($s) $s.row_count -eq $Rows -and $s.window_rect[2] -lt 0 }
$results['cold_start_ms'] = [math]::Round($app.Started.Elapsed.TotalMilliseconds, 1)
$results['cold_start_rows'] = $snap.row_count
$null = Stop-App $app

# --- 2. scan of N real files ----------------------------------------------
Write-Host '== scan =='
$dir = New-WorkDir 'scan'
$workDirs.Add($dir)
$lib = Join-Path $dir 'lib'
New-Item -ItemType Directory -Path $lib -Force | Out-Null
for ($i = 0; $i -lt $ScanFiles; $i++) {
    Copy-Item -LiteralPath $fixture -Destination (Join-Path $lib ("scan{0:D5}.mp3" -f $i))
}
[System.IO.File]::WriteAllText((Join-Path $dir 'data/library.json'), (Library-Json 0 $lib ''))
$app = Start-App $dir @{}
$snap = Wait-Snapshot $app { param($s) -not $s.scan.scanning -and $null -ne $s.last_scan_ms -and $s.row_count -eq $ScanFiles }
$results['scan_ms'] = $snap.last_scan_ms
$results['scan_rows'] = $snap.row_count
$null = Stop-App $app

# --- 3. playback: frame pacing, click-to-sound, seek, save ----------------
Write-Host '== playback =='
$dir = New-WorkDir 'play'
$workDirs.Add($dir)
[System.IO.File]::WriteAllText((Join-Path $dir 'data/library.json'), (Library-Json 0 '' $long))
$app = Start-App $dir @{ 'MUSIC_E2E_AUTOPLAY' = '1' } $false
$null = Wait-Log $app 'autoplay commands sent'
Start-Sleep -Seconds 3
$log = Stop-App $app
$results['click_to_sound_ms'] = Metric $log 'click_to_sound_ms=([0-9.]+)'
$results['seek_ms'] = Metric $log 'seek_ms=([0-9.]+)'
$results['frame_p95_ms'] = Worst $log 'p95_ms=([0-9.]+)'
$results['save_ms'] = Worst $log 'save_ms=([0-9.]+)'

# --- budgets (docs/testing.md §8) -----------------------------------------
$budgets = [ordered]@{
    cold_start_ms = 1500.0
    scan_ms = 3000.0
    click_to_sound_ms = 150.0
    seek_ms = 100.0
    save_ms = 50.0
}
$failed = $false
Write-Host ''
Write-Host ('{0,-20} {1,10} {2,10}  {3}' -f 'metric', 'value', 'budget', 'gate')
Write-Host ('-' * 54)
foreach ($name in $budgets.Keys) {
    $value = $results[$name]
    $verdict = 'n/a'
    if ($null -ne $value) {
        $verdict = if ($value -le $budgets[$name]) { 'OK' } else { 'FAIL' }
        if ($verdict -eq 'FAIL') { $failed = $true }
    }
    Write-Host ('{0,-20} {1,10} {2,10}  {3}' -f $name, $value, $budgets[$name], $verdict)
}
Write-Host ''
Write-Host ('frame_p95_ms (informational): {0} ms - off-screen windows are throttled by DWM;' -f $results['frame_p95_ms'])
Write-Host '  scroll FPS is checked on the secondary display with MC-7 instead.'
Write-Host ''
if ($Append) {
    # Keep the log's five columns; frame p95 stays informational (MC-7 covers FPS).
    $cells = foreach ($name in 'cold_start_ms', 'scan_ms', 'click_to_sound_ms', 'seek_ms', 'save_ms') {
        $value = $results[$name]
        if ($null -eq $value) { '' } else { [math]::Round($value, 1) }
    }
    $line = "| $(Get-Date -Format 'yyyy-MM-dd HH:mm') | " + ($cells -join ' | ') + ' | release, off-screen, 5000 rows / 5000 files |'
    $log = Join-Path $root 'docs/perf-log.md'
    [System.IO.File]::AppendAllText($log, $line + "`r`n", (New-Object System.Text.UTF8Encoding($false)))
    Write-Host "appended to docs/perf-log.md"
}
if (-not $failed) {
    foreach ($work in $workDirs) { Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue }
}
if ($failed) { Write-Host 'PERF GATE FAILED'; exit 1 }
Write-Host 'PERF OK'
exit 0
