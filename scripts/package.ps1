# Builds the release binaries and assembles a portable Pixora bundle with checksums.
# Usage: .\scripts\package.ps1 [-OutputDir dist] [-SkipBuild]
param(
    [string]$OutputDir = "dist",
    [switch]$SkipBuild,
    [switch]$SkipInstaller
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    if (-not $SkipBuild) {
        Write-Host "==> cargo build --release --locked -p pixora-desktop -p pixora-adapter-native -p pixora-mcp"
        # Windows PowerShell 5 turns cargo's native stderr progress into a
        # terminating error under ErrorActionPreference=Stop; judge by exit code.
        $previousEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        cargo build --release --locked -p pixora-desktop -p pixora-adapter-native -p pixora-mcp
        $buildCode = $LASTEXITCODE
        $ErrorActionPreference = $previousEap
        if ($buildCode -ne 0) { exit $buildCode }
    }
    $ext = if ($env:OS -eq "Windows_NT") { ".exe" } else { "" }
    $desktop = Join-Path $root "target\release\pixora-desktop$ext"
    $native = Join-Path $root "target\release\pixora-desktop-native$ext"
    $mcp = Join-Path $root "target\release\pixora-mcp$ext"
    if (-not (Test-Path $desktop) -or -not (Test-Path $mcp) -or -not (Test-Path $native)) {
        throw "Release binaries not found under target/release; run without -SkipBuild first."
    }
    $desktopVersion = (& $desktop --version) -replace "^pixora-desktop\s+", ""
    $mcpVersion = (& $mcp --version) -replace "^pixora-mcp\s+", ""
    # The release native binary is a Windows GUI-subsystem app; capture its
    # stdout through cmd redirection because PowerShell does not capture GUI
    # process stdout with `& $exe`.
    $nativeRaw = (& cmd /c "`"$native`" --version" | Out-String).Trim()
    if ($LASTEXITCODE -ne 0) { throw "Native version check failed (exit $LASTEXITCODE)" }
    $nativeVersion = $nativeRaw -replace "^pixora-desktop-native\s+", ""
    if ([string]::IsNullOrWhiteSpace($nativeVersion)) { throw "Native binary returned no version" }
    if ($desktopVersion -ne $mcpVersion -or $desktopVersion -ne $nativeVersion) {
        throw "Version mismatch between binaries: desktop=$desktopVersion mcp=$mcpVersion native=$nativeVersion"
    }
    $os = if ($env:OS -eq "Windows_NT") { "windows" } else { "unix" }
    $arch = if ($env:PROCESSOR_ARCHITECTURE) { $env:PROCESSOR_ARCHITECTURE.ToLower() } else { "native" }
    $bundleName = "pixora-$desktopVersion-$os-$arch"
    $bundle = Join-Path (Join-Path $root $OutputDir) $bundleName
    if (Test-Path $bundle) { Remove-Item -Recurse -Force $bundle }
    New-Item -ItemType Directory -Force -Path $bundle | Out-Null

    Copy-Item $desktop (Join-Path $bundle "pixora-desktop$ext")
    Copy-Item $native (Join-Path $bundle "pixora-desktop-native$ext")
    Copy-Item $mcp (Join-Path $bundle "pixora-mcp$ext")
    Copy-Item (Join-Path $root "README.md") $bundle
    Copy-Item (Join-Path $root "LICENSE-MIT") $bundle
    Copy-Item (Join-Path $root "LICENSE-APACHE") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\P8_USER_GUIDE.md") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\P9_RELEASE_GUIDE.md") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\P9_CORE_REPORT.md") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\adr\IADR-0010-p9-integration-hardening-release.md") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\P10_PLAN.md") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\adr\IADR-0011-p10-desktop-app-window.md") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\adr\IADR-0012-p10-native-window-adapter.md") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\PRODUCT_READINESS_ASSESSMENT.md") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\STAGE12_RELEASE_READINESS_REPORT.md") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\STAGE13_FORMATS_REPORT.md") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\STAGE13_FORMATS_SPEC.md") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\STAGE14_RELEASE_E2E_REPORT.md") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\STAGE14_RELEASE_E2E_SPEC.md") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\STAGE15_RELEASE_PIPELINE_REPORT.md") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\STAGE15_RELEASE_PIPELINE_SPEC.md") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\UI_REDESIGN_REPORT.md") $bundle
    Copy-Item (Join-Path $root "Documentation\Implementation\UX_POLISH_VALIDATION_REPORT.md") $bundle
    $postReport = Join-Path $root "Documentation\Implementation\POST_1_1_0_READINESS_REPORT.md"
    if (Test-Path -LiteralPath $postReport) { Copy-Item $postReport $bundle }
    $round2Report = Join-Path $root "Documentation\Implementation\READINESS_ROUND_2_REPORT.md"
    if (Test-Path -LiteralPath $round2Report) { Copy-Item $round2Report $bundle }
    Get-ChildItem -LiteralPath (Join-Path $root "Documentation\Implementation") -Filter "RELEASE_NOTES_v*.md" |
        ForEach-Object { Copy-Item $_.FullName $bundle }
    if (Test-Path (Join-Path $root "scripts\update.ps1")) { Copy-Item (Join-Path $root "scripts\update.ps1") $bundle }
    if (Test-Path (Join-Path $root "scripts\update.sh")) { Copy-Item (Join-Path $root "scripts\update.sh") $bundle }
    # Keep screenshots at the README-relative path so images resolve inside the bundle too.
    $shotsSource = Join-Path $root "Documentation\Implementation\screenshots"
    if (Test-Path $shotsSource) {
        $shotsTarget = Join-Path $bundle "Documentation\Implementation\screenshots"
        New-Item -ItemType Directory -Force -Path $shotsTarget | Out-Null
        Copy-Item (Join-Path $shotsSource "*") $shotsTarget
    }

    # Smoke-check the packaged binaries.
    $dv = (& (Join-Path $bundle "pixora-desktop$ext") --version)
    $nativeBundle = Join-Path $bundle "pixora-desktop-native$ext"
    $nvRaw = (& cmd /c "`"$nativeBundle`" --version" | Out-String).Trim()
    if ($LASTEXITCODE -ne 0) { throw "Packaged native binary smoke check failed" }
    $nv = $nvRaw
    if ($nv -ne "pixora-desktop-native $desktopVersion") { throw "Packaged native version mismatch: $nv" }
    $mv = (& (Join-Path $bundle "pixora-mcp$ext") --version)
    if ($LASTEXITCODE -ne 0) { throw "Packaged binary smoke check failed" }
    Write-Host "Packaged desktop: $dv"
    Write-Host "Packaged native:  $nv"
    Write-Host "Packaged mcp:     $mv"

    $bundleFull = (Resolve-Path $bundle).Path
    $lines = Get-ChildItem -File -Recurse $bundle | Where-Object { $_.Name -ne "SHA256SUMS.txt" } | Sort-Object FullName | ForEach-Object {
        $hash = (Get-FileHash -Algorithm SHA256 -Path $_.FullName).Hash.ToLower()
        $relative = $_.FullName.Substring($bundleFull.Length + 1).Replace("\", "/")
        "$hash  $relative"
    }
    Set-Content -Path (Join-Path $bundle "SHA256SUMS.txt") -Value $lines -Encoding ASCII
    $archive = Join-Path (Join-Path $root $OutputDir) "$bundleName.zip"
    if (Test-Path $archive) { Remove-Item -Force $archive }
    Compress-Archive -Path $bundle -DestinationPath $archive -Force
    Write-Host "Bundle ready: $bundle"
    Write-Host "Checksums:    $(Join-Path $bundle 'SHA256SUMS.txt')"
    Write-Host "Archive:      $archive"

    if (-not $SkipInstaller) {
        $makensisPath = $null
        $makensisCmd = Get-Command makensis -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($makensisCmd) { $makensisPath = $makensisCmd.Source }
        if (-not $makensisPath) {
            $candidates = @(
                (Join-Path ${env:ProgramFiles(x86)} "NSIS\makensis.exe"),
                (Join-Path $env:ProgramFiles "NSIS\makensis.exe")
            )
            foreach ($candidate in $candidates) {
                if ($candidate -and (Test-Path -LiteralPath $candidate)) { $makensisPath = $candidate; break }
            }
        }
        if ($makensisPath) {
            $nsi = Join-Path $root "packaging\windows\pixora.nsi"
            if (-not (Test-Path $nsi)) { throw "NSIS script not found: $nsi" }
            $installer = Join-Path (Join-Path $root $OutputDir) "Pixora-$desktopVersion-windows-$arch-setup.exe"
            if (Test-Path $installer) { Remove-Item -Force $installer }
            & $makensisPath "/DBUNDLE_DIR=$bundleFull" "/DAPP_VERSION=$desktopVersion" "/DOUTFILE=$installer" $nsi
            if ($LASTEXITCODE -ne 0) { throw "NSIS installer build failed (exit $LASTEXITCODE)" }
            if (-not (Test-Path $installer)) { throw "NSIS installer was not produced: $installer" }
            Write-Host "Installer:    $installer"
        } else {
            Write-Host "NSIS (makensis) not found; skipping Windows installer (-SkipInstaller to silence)."
        }
    }
} finally {
    Pop-Location
}
