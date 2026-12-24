#!/usr/bin/env sh
# Builds release binaries and assembles a portable Pixora bundle with checksums.
# Usage: ./scripts/package.sh [output-dir]
set -eu
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
OUT_DIR=${1:-dist}
cd "$ROOT"
cargo build --release --locked -p pixora-desktop -p pixora-adapter-native -p pixora-mcp
VERSION=$(target/release/pixora-desktop --version | sed 's/^pixora-desktop[[:space:]]*//')
MCP_VERSION=$(target/release/pixora-mcp --version | sed 's/^pixora-mcp[[:space:]]*//')
NATIVE_VERSION=$(target/release/pixora-desktop-native --version | sed 's/^pixora-desktop-native[[:space:]]*//')
if [ "$VERSION" != "$MCP_VERSION" ] || [ "$VERSION" != "$NATIVE_VERSION" ]; then
  echo "Version mismatch: desktop=$VERSION mcp=$MCP_VERSION native=$NATIVE_VERSION" >&2
  exit 1
fi
OS=$(uname -s | tr '[:upper:]' '[:lower:]')
ARCH=$(uname -m)
BUNDLE="$OUT_DIR/pixora-$VERSION-$OS-$ARCH"
rm -rf "$BUNDLE"
mkdir -p "$BUNDLE"
cp target/release/pixora-desktop target/release/pixora-desktop-native target/release/pixora-mcp "$BUNDLE/"
cp README.md "$BUNDLE/"
cp LICENSE-MIT LICENSE-APACHE "$BUNDLE/"
cp Documentation/Implementation/P8_USER_GUIDE.md "$BUNDLE/"
cp Documentation/Implementation/P9_RELEASE_GUIDE.md "$BUNDLE/"
cp Documentation/Implementation/P9_CORE_REPORT.md "$BUNDLE/"
cp Documentation/Implementation/adr/IADR-0010-p9-integration-hardening-release.md "$BUNDLE/"
cp Documentation/Implementation/P10_PLAN.md "$BUNDLE/"
cp Documentation/Implementation/adr/IADR-0011-p10-desktop-app-window.md "$BUNDLE/"
cp Documentation/Implementation/adr/IADR-0012-p10-native-window-adapter.md "$BUNDLE/"
cp Documentation/Implementation/PRODUCT_READINESS_ASSESSMENT.md "$BUNDLE/"
cp Documentation/Implementation/STAGE12_RELEASE_READINESS_REPORT.md "$BUNDLE/"
cp Documentation/Implementation/STAGE13_FORMATS_REPORT.md "$BUNDLE/"
cp Documentation/Implementation/STAGE13_FORMATS_SPEC.md "$BUNDLE/"
cp Documentation/Implementation/STAGE14_RELEASE_E2E_REPORT.md "$BUNDLE/"
cp Documentation/Implementation/STAGE14_RELEASE_E2E_SPEC.md "$BUNDLE/"
cp Documentation/Implementation/STAGE15_RELEASE_PIPELINE_REPORT.md "$BUNDLE/"
cp Documentation/Implementation/STAGE15_RELEASE_PIPELINE_SPEC.md "$BUNDLE/"
cp Documentation/Implementation/UI_REDESIGN_REPORT.md "$BUNDLE/"
cp Documentation/Implementation/UX_POLISH_VALIDATION_REPORT.md "$BUNDLE/"
cp Documentation/Implementation/POST_1_1_0_READINESS_REPORT.md "$BUNDLE/"
cp Documentation/Implementation/RELEASE_NOTES_v1.1.0.md "$BUNDLE/"
# Keep screenshots at the README-relative path so images resolve inside the bundle too.
if [ -d Documentation/Implementation/screenshots ]; then
  mkdir -p "$BUNDLE/Documentation/Implementation/screenshots"
  cp Documentation/Implementation/screenshots/* "$BUNDLE/Documentation/Implementation/screenshots/"
fi
"$BUNDLE/pixora-desktop" --version
"$BUNDLE/pixora-desktop-native" --version
"$BUNDLE/pixora-mcp" --version
(
  cd "$BUNDLE"
  # Hash every bundled file recursively (never SHA256SUMS.txt itself).
  if command -v sha256sum >/dev/null 2>&1; then
    find . -type f ! -name SHA256SUMS.txt | LC_ALL=C sort | while IFS= read -r file; do sha256sum "$file"; done > ../.pixora-sha256.tmp
  else
    find . -type f ! -name SHA256SUMS.txt | LC_ALL=C sort | while IFS= read -r file; do shasum -a 256 "$file"; done > ../.pixora-sha256.tmp
  fi
  mv ../.pixora-sha256.tmp SHA256SUMS.txt
)
ARCHIVE="$OUT_DIR/pixora-$VERSION-$OS-$ARCH.tar.gz"
rm -f "$ARCHIVE"
tar -czf "$ARCHIVE" -C "$OUT_DIR" "$(basename "$BUNDLE")"
echo "Bundle ready: $BUNDLE"
echo "Archive: $ARCHIVE"
