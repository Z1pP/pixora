# Local CI equivalent for Windows PowerShell: formatting, clippy and tests.
$ErrorActionPreference = "Stop"

function Invoke-Step {
    param([string]$Name, [scriptblock]$Command)
    Write-Host "==> $Name"
    # Windows PowerShell 5 turns native stderr progress output (cargo/clippy)
    # into terminating errors under ErrorActionPreference=Stop; rely on the
    # native exit code instead and restore the preference afterwards.
    $previous = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    & $Command
    $code = $LASTEXITCODE
    $ErrorActionPreference = $previous
    if ($code -ne 0) {
        Write-Host "FAILED: $Name (exit $code)"
        exit $code
    }
}

Invoke-Step "cargo fmt --check" { cargo fmt --all -- --check }
Invoke-Step "UI assets lint" { node scripts/check-ui.mjs }
Invoke-Step "cargo clippy -D warnings" { cargo clippy --workspace --all-targets -- -D warnings }
Invoke-Step "cargo test" { cargo test --workspace --all-targets --locked }
Invoke-Step "cargo doc" { cargo doc --workspace --no-deps --locked }
Write-Host "All checks passed."
