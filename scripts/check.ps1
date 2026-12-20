# Local CI equivalent for Windows PowerShell: formatting, clippy and tests.
$ErrorActionPreference = "Stop"

function Invoke-Step {
    param([string]$Name, [scriptblock]$Command)
    Write-Host "==> $Name"
    & $Command
    if ($LASTEXITCODE -ne 0) {
        Write-Host "FAILED: $Name (exit $LASTEXITCODE)"
        exit $LASTEXITCODE
    }
}

Invoke-Step "cargo fmt --check" { cargo fmt --all -- --check }
Invoke-Step "cargo clippy -D warnings" { cargo clippy --workspace --all-targets -- -D warnings }
Invoke-Step "cargo test" { cargo test --workspace --all-targets --locked }
Invoke-Step "cargo doc" { cargo doc --workspace --no-deps --locked }
Write-Host "All checks passed."
