#Requires -Version 5.1
<#
.SYNOPSIS
    Measure the private working set of a music-rust process (the Task Manager
    "Memory (private working set)" column).

.DESCRIPTION
    Metric: K32GetProcessMemoryInfo + PROCESS_MEMORY_COUNTERS_EX2.PrivateWorkingSetSize.
    Do NOT use PrivateUsage (that is commit charge: 60 MB vs 44 MB on the same
    process) and do NOT use localized PDH counter names.

    The process is identified by the PID returned from Start-Process, never by
    image name, so a stale off-screen instance cannot pollute the numbers.

    Protocol (docs/testing.md §7): warm up, then N samples at a fixed interval,
    report median + max. Peak is sampled from launch, so it also covers startup.

.EXAMPLE
    tools/mem-baseline.ps1 -Exe target/release/music-rust.exe -Label "idle 900x600"
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [string]$DataDir = "",
    [int]$WarmupSeconds = 8,
    [int]$Samples = 40,
    [int]$IntervalMs = 250,
    [string]$Label = "baseline",
    [switch]$Append
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

Add-Type @"
using System;
using System.Runtime.InteropServices;
public class MusicMem {
    [StructLayout(LayoutKind.Sequential)]
    public struct PMC_EX2 {
        public uint cb; public uint PageFaultCount;
        public UIntPtr PeakWorkingSetSize; public UIntPtr WorkingSetSize;
        public UIntPtr QuotaPeakPagedPoolUsage; public UIntPtr QuotaPagedPoolUsage;
        public UIntPtr QuotaPeakNonPagedPoolUsage; public UIntPtr QuotaNonPagedPoolUsage;
        public UIntPtr PagefileUsage; public UIntPtr PeakPagefileUsage; public UIntPtr PrivateUsage;
        public UIntPtr PrivateWorkingSetSize; public UIntPtr SharedCommitUsage;
    }
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool K32GetProcessMemoryInfo(IntPtr h, ref PMC_EX2 p, uint cb);
    [DllImport("kernel32.dll")] public static extern IntPtr OpenProcess(uint a, bool i, int pid);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
}
"@

function Get-PrivateWs([int]$ProcessId) {
    $h = [MusicMem]::OpenProcess(0x1000, $false, $ProcessId)
    if ($h -eq [IntPtr]::Zero) { return $null }
    try {
        $s = New-Object MusicMem+PMC_EX2
        $s.cb = [uint32][System.Runtime.InteropServices.Marshal]::SizeOf($s)
        if (-not [MusicMem]::K32GetProcessMemoryInfo($h, [ref]$s, $s.cb)) { return $null }
        return [double]$s.PrivateWorkingSetSize.ToUInt64()
    }
    finally { [MusicMem]::CloseHandle($h) | Out-Null }
}

if (-not (Test-Path $Exe)) { Write-Host "error: exe not found: $Exe"; exit 2 }
$Exe = (Resolve-Path $Exe).Path

$saved = @{
    MUSIC_DATA_DIR       = $env:MUSIC_DATA_DIR
    MUSIC_AUDIO          = $env:MUSIC_AUDIO
    MUSIC_WINDOW_POS     = $env:MUSIC_WINDOW_POS
    MUSIC_E2E_DUMP       = $env:MUSIC_E2E_DUMP
    MUSIC_NO_SINGLE_INSTANCE = $env:MUSIC_NO_SINGLE_INSTANCE
}

if ($DataDir -eq "") { $DataDir = Join-Path $env:TEMP ("music-mem-" + [guid]::NewGuid().ToString('N')) }
New-Item -ItemType Directory -Force -Path $DataDir | Out-Null

$env:MUSIC_DATA_DIR = $DataDir
$env:MUSIC_AUDIO = 'null'
$env:MUSIC_WINDOW_POS = '-3000,0'
$env:MUSIC_NO_SINGLE_INSTANCE = '1'
$env:MUSIC_E2E_DUMP = Join-Path $DataDir 'snapshot.json'

$p = Start-Process -FilePath $Exe -PassThru
$peak = 0.0
$readings = New-Object System.Collections.Generic.List[double]
$deadline = (Get-Date).AddSeconds($WarmupSeconds)
try {
    while ((Get-Date) -lt $deadline) {
        if ($p.HasExited) { break }
        $v = Get-PrivateWs $p.Id
        if ($null -ne $v -and $v -gt $peak) { $peak = $v }
        Start-Sleep -Milliseconds $IntervalMs
    }
    for ($i = 0; $i -lt $Samples; $i++) {
        if ($p.HasExited) { break }
        $v = Get-PrivateWs $p.Id
        if ($null -ne $v) { $readings.Add($v); if ($v -gt $peak) { $peak = $v } }
        Start-Sleep -Milliseconds $IntervalMs
    }
}
finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    foreach ($k in $saved.Keys) { Set-Item -Path "env:$k" -Value $saved[$k] }
}

if ($readings.Count -eq 0) { Write-Host "error: no samples (process exited early?)"; exit 1 }
$sorted = @($readings | Sort-Object)
$idx = [int][math]::Floor($sorted.Count / 2)
$median = $sorted[$idx]
$mb = { param($b) [math]::Round($b / 1MB, 2) }

$row = "| $(Get-Date -Format 'yyyy-MM-dd HH:mm') | $Label | $(& $mb $median) | $(& $mb $peak) | $($readings.Count) |"
Write-Host ("median={0} MB  peak={1} MB  samples={2}" -f (& $mb $median), (& $mb $peak), $readings.Count)

if ($Append) {
    $log = Join-Path (Split-Path -Parent $PSScriptRoot) 'docs/memory-log.md'
    Add-Content -Path $log -Value $row -Encoding UTF8
    Write-Host "appended to $log"
}
else {
    Write-Host $row
}
