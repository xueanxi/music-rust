param([switch]$Quick)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    Write-Host '== cargo metadata =='
    cargo metadata --locked --format-version 1 > $null
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }

    Write-Host '== fmt =='
    cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { throw 'rustfmt failed' }

    Write-Host '== clippy =='
    cargo clippy --workspace --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'clippy failed' }

    if (-not $Quick) {
        Write-Host '== test =='
        cargo test --workspace
        if ($LASTEXITCODE -ne 0) { throw 'tests failed' }
    }

    Write-Host 'OK'
}
finally {
    Pop-Location
}
