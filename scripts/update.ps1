# Pixora portable updater for Windows (PowerShell 5+ / PowerShell 7).
# Checks GitHub Releases for a newer version, verifies SHA-256 checksums and
# replaces the binaries/docs in the bundle directory. Unsigned builds: Windows
# SmartScreen may still prompt for the downloaded archive; checksums are verified.
param(
    [string]$InstallDir = "",
    [switch]$CheckOnly,
    [switch]$Force,
    [string]$Repository = "Z1pP/pixora"
)

$ErrorActionPreference = "Stop"
try { [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 } catch {}

function Fail([string]$Message) {
    Write-Error $Message
    exit 1
}

function Compare-PixoraVersion([string]$A, [string]$B) {
    $pa = $A.Split(".")
    $pb = $B.Split(".")
    $count = [Math]::Max($pa.Length, $pb.Length)
    for ($i = 0; $i -lt $count; $i++) {
        $na = 0
        $nb = 0
        if ($i -lt $pa.Length -and $pa[$i] -match "^\d+$") { $na = [int]$pa[$i] }
        if ($i -lt $pb.Length -and $pb[$i] -match "^\d+$") { $nb = [int]$pb[$i] }
        if ($na -gt $nb) { return 1 }
        if ($na -lt $nb) { return -1 }
    }
    return 0
}

if (-not $InstallDir) {
    $scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
    if ((Test-Path (Join-Path $scriptDir "pixora-desktop.exe")) -or (Test-Path (Join-Path $scriptDir "pixora-desktop"))) {
        $InstallDir = $scriptDir
    } else {
        Fail "Specify -InstallDir <path to the Pixora bundle>."
    }
}
if (-not (Test-Path -LiteralPath $InstallDir)) { Fail "Install directory not found: $InstallDir" }
$InstallDir = (Resolve-Path -LiteralPath $InstallDir).Path

$desktopExe = Join-Path $InstallDir "pixora-desktop.exe"
if (-not (Test-Path -LiteralPath $desktopExe)) { $desktopExe = Join-Path $InstallDir "pixora-desktop" }
if (-not (Test-Path -LiteralPath $desktopExe)) { Fail "pixora-desktop binary not found in $InstallDir" }

$versionOutput = (& $desktopExe --version 2>&1 | Out-String).Trim()
if ($LASTEXITCODE -ne 0) { Fail "Cannot determine current Pixora version (exit $LASTEXITCODE)." }
if ($versionOutput -notmatch "pixora-desktop\s+([0-9]+(\.[0-9]+)+)") { Fail "Unexpected --version output: $versionOutput" }
$currentVersion = $Matches[1]

$headers = @{ "User-Agent" = "pixora-updater"; "Accept" = "application/vnd.github+json" }
try {
    $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repository/releases/latest" -Headers $headers -TimeoutSec 30
} catch {
    Fail "Cannot check GitHub releases: $($_.Exception.Message)"
}
$latestVersion = ([string]$release.tag_name).TrimStart("v")
if ((Compare-PixoraVersion $latestVersion $currentVersion) -le 0 -and -not $Force) {
    Write-Output "Pixora $currentVersion is up to date (latest release: $latestVersion)."
    exit 0
}
if ($CheckOnly) {
    Write-Output "Update available: Pixora $currentVersion -> $latestVersion."
    exit 10
}

$runtimeOs = "linux"
if ($env:OS -eq "Windows_NT") {
    $runtimeOs = "windows"
} elseif (Get-Variable -Name IsMacOS -ErrorAction SilentlyContinue) {
    if ($IsMacOS) { $runtimeOs = "darwin" }
}
$asset = $release.assets | Where-Object {
    $_.name -like "*$runtimeOs-*" -and ($_.name -like "*.zip" -or $_.name -like "*.tar.gz")
} | Select-Object -First 1
if (-not $asset) { Fail "No portable bundle for $runtimeOs in release $latestVersion." }
Write-Output "Latest release: $latestVersion ($($asset.name))"

$tmp = Join-Path ([IO.Path]::GetTempPath()) ("pixora-update-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $tmp | Out-Null
try {
    $archivePath = Join-Path $tmp $asset.name
    try {
        Invoke-WebRequest -Uri $asset.browser_download_url -Headers @{ "User-Agent" = "pixora-updater" } -OutFile $archivePath -UseBasicParsing
    } catch {
        Fail "Cannot download $($asset.name): $($_.Exception.Message)"
    }

    $sumsAsset = $release.assets | Where-Object { $_.name -eq "release-archives.sha256" } | Select-Object -First 1
    if ($sumsAsset) {
        $sumsPath = Join-Path $tmp "release-archives.sha256"
        Invoke-WebRequest -Uri $sumsAsset.browser_download_url -Headers @{ "User-Agent" = "pixora-updater" } -OutFile $sumsPath -UseBasicParsing
        $expected = $null
        foreach ($line in Get-Content -LiteralPath $sumsPath) {
            if ($line -match "^([0-9a-fA-F]{64})\s+\*?(.+)$" -and $Matches[2].Trim() -eq $asset.name) {
                $expected = $Matches[1].ToLower()
                break
            }
        }
        if (-not $expected) { Fail "No checksum for $($asset.name) in release-archives.sha256." }
        $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $archivePath).Hash.ToLower()
        if ($actual -ne $expected) { Fail "Archive checksum mismatch for $($asset.name)." }
        Write-Output "Archive checksum verified."
    } else {
        Write-Output "Warning: release-archives.sha256 asset not found; skipping archive checksum."
    }

    $extractDir = Join-Path $tmp "extract"
    if ($asset.name -like "*.zip") {
        Expand-Archive -Path $archivePath -DestinationPath $extractDir -Force
    } else {
        New-Item -ItemType Directory -Force -Path $extractDir | Out-Null
        & tar -xzf $archivePath -C $extractDir
        if ($LASTEXITCODE -ne 0) { Fail "Cannot extract $($asset.name) (tar exit $LASTEXITCODE)." }
    }
    $bundleDir = Get-ChildItem -Directory -Path $extractDir | Select-Object -First 1
    if (-not $bundleDir) { Fail "Extracted archive does not contain a bundle directory." }
    $bundleDesktop = Join-Path $bundleDir.FullName "pixora-desktop.exe"
    if (-not (Test-Path -LiteralPath $bundleDesktop)) { $bundleDesktop = Join-Path $bundleDir.FullName "pixora-desktop" }
    if (-not (Test-Path -LiteralPath $bundleDesktop)) { Fail "Extracted archive does not look like a Pixora bundle." }

    $sumsFile = Join-Path $bundleDir.FullName "SHA256SUMS.txt"
    if (Test-Path -LiteralPath $sumsFile) {
        foreach ($line in Get-Content -LiteralPath $sumsFile) {
            if ($line -match "^([0-9a-fA-F]{64})\s+\*?(.+)$") {
                $exp = $Matches[1].ToLower()
                $rel = $Matches[2].Trim()
                if ($rel.StartsWith("./")) { $rel = $rel.Substring(2) }
                $file = Join-Path $bundleDir.FullName ($rel -replace "/", "\")
                if (Test-Path -LiteralPath $file) {
                    $act = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLower()
                    if ($act -ne $exp) { Fail "Bundle checksum mismatch: $rel" }
                }
            }
        }
        Write-Output "Bundle checksums verified."
    }

    Write-Output "Close Pixora before updating if it is running."
    $backupDir = Join-Path $InstallDir (".backup-" + $currentVersion)
    New-Item -ItemType Directory -Force -Path $backupDir | Out-Null
    foreach ($name in @("pixora-desktop.exe", "pixora-desktop-native.exe", "pixora-mcp.exe")) {
        $src = Join-Path $InstallDir $name
        if (Test-Path -LiteralPath $src) { Copy-Item -LiteralPath $src -Destination (Join-Path $backupDir $name) -Force }
    }
    Copy-Item -Path (Join-Path $bundleDir.FullName "*") -Destination $InstallDir -Recurse -Force
    Write-Output "Updated Pixora $currentVersion -> $latestVersion in $InstallDir"
    Write-Output "Previous binaries backed up to $backupDir"
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
