#!/usr/bin/env sh
# Pixora portable updater for Linux/macOS.
# Checks GitHub Releases, verifies SHA-256 checksums and updates a portable bundle.
# Usage: ./update.sh [--check] [--force] [--dir <Pixora bundle directory>]
set -eu

REPO="${PIXORA_REPOSITORY:-Z1pP/pixora}"
CHECK_ONLY=0
FORCE=0
INSTALL_DIR=""

while [ "$#" -gt 0 ]; do
  case "$1" in
    --check) CHECK_ONLY=1 ;;
    --force) FORCE=1 ;;
    --dir)
      shift
      [ "$#" -gt 0 ] || { echo "error: --dir requires a path" >&2; exit 2; }
      INSTALL_DIR=$1
      ;;
    -h|--help)
      sed -n '2,5p' "$0"
      exit 0
      ;;
    *)
      echo "error: unknown argument: $1" >&2
      exit 2
      ;;
  esac
  shift
done

if [ -z "$INSTALL_DIR" ]; then
  SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
  if [ -x "$SCRIPT_DIR/pixora-desktop" ]; then
    INSTALL_DIR=$SCRIPT_DIR
  else
    echo "error: specify --dir <Pixora bundle directory>" >&2
    exit 2
  fi
fi

if [ ! -x "$INSTALL_DIR/pixora-desktop" ]; then
  echo "error: pixora-desktop binary not found in $INSTALL_DIR" >&2
  exit 1
fi
INSTALL_DIR=$(CDPATH= cd -- "$INSTALL_DIR" && pwd)

CURRENT=$("$INSTALL_DIR/pixora-desktop" --version | awk '{print $2}')
case "$CURRENT" in
  [0-9]*.[0-9]*) ;;
  *) echo "error: cannot determine current version: $CURRENT" >&2; exit 1 ;;
esac

OS=$(uname -s | tr '[:upper:]' '[:lower:]')
ARCH=$(uname -m)
case "$OS" in
  linux)
    case "$ARCH" in
      x86_64|amd64) KEY="linux-x86_64" ;;
      aarch64|arm64) KEY="linux-arm64" ;;
      *) KEY="$OS-$ARCH" ;;
    esac
    ;;
  darwin)
    case "$ARCH" in
      arm64) KEY="darwin-arm64" ;;
      x86_64) KEY="darwin-x86_64" ;;
      *) KEY="$OS-$ARCH" ;;
    esac
    ;;
  *)
    echo "error: unsupported operating system: $OS" >&2
    exit 2
    ;;
esac

version_gt() {
  awk -v a="$1" -v b="$2" 'BEGIN {
    na = split(a, x, "."); nb = split(b, y, "."); n = (na > nb ? na : nb);
    for (i = 1; i <= n; i++) {
      xi = (i <= na ? x[i] + 0 : 0); yi = (i <= nb ? y[i] + 0 : 0);
      if (xi > yi) exit 0;
      if (xi < yi) exit 1;
    }
    exit 1;
  }'
}

if command -v curl >/dev/null 2>&1; then
  HTTP=$(curl -fsSL -H 'User-Agent: pixora-updater' -H 'Accept: application/vnd.github+json' \
    "https://api.github.com/repos/$REPO/releases/latest") || {
    echo "error: cannot query GitHub releases" >&2
    exit 1
  }
else
  HTTP=$(wget -qO- --header='User-Agent: pixora-updater' --header='Accept: application/vnd.github+json' \
    "https://api.github.com/repos/$REPO/releases/latest") || {
    echo "error: cannot query GitHub releases (curl/wget required)" >&2
    exit 1
  }
fi
TAG=$(printf '%s\n' "$HTTP" | sed -n 's/^[[:space:]]*"tag_name":[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)
if [ -z "$TAG" ]; then
  echo "error: cannot parse latest release tag" >&2
  exit 1
fi
LATEST=${TAG#v}

if version_gt "$LATEST" "$CURRENT"; then
  :
elif [ "$FORCE" -eq 1 ]; then
  :
else
  echo "Pixora $CURRENT is up to date (latest release: $LATEST)."
  exit 0
fi

if [ "$CHECK_ONLY" -eq 1 ]; then
  echo "Update available: Pixora $CURRENT -> $LATEST."
  exit 10
fi

TMP=$(mktemp -d 2>/dev/null || mktemp -d -t pixora-update)
trap 'rm -rf "$TMP"' EXIT INT TERM
BASE_URL="https://github.com/$REPO/releases/download/$TAG"
ASSET="pixora-$LATEST-$KEY.tar.gz"
echo "Latest release: $LATEST ($ASSET)"

if command -v curl >/dev/null 2>&1; then
  curl -fsSL -H 'User-Agent: pixora-updater' -o "$TMP/$ASSET" "$BASE_URL/$ASSET" || {
    echo "error: failed to download $ASSET" >&2
    exit 1
  }
else
  wget -qO "$TMP/$ASSET" --header='User-Agent: pixora-updater' "$BASE_URL/$ASSET" || {
    echo "error: failed to download $ASSET" >&2
    exit 1
  }
fi

fetch_optional() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL -H 'User-Agent: pixora-updater' -o "$2" "$1" 2>/dev/null
  else
    wget -qO "$2" --header='User-Agent: pixora-updater' "$1" 2>/dev/null
  fi
}

sha256_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

if fetch_optional "$BASE_URL/release-archives.sha256" "$TMP/release-archives.sha256"; then
  EXPECTED=$(awk -v f="$ASSET" '$2 == f { print $1; exit }' "$TMP/release-archives.sha256")
  if [ -z "$EXPECTED" ]; then
    echo "error: no checksum for $ASSET in release-archives.sha256" >&2
    exit 1
  fi
  ACTUAL=$(sha256_file "$TMP/$ASSET")
  if [ "$ACTUAL" != "$EXPECTED" ]; then
    echo "error: archive checksum mismatch for $ASSET" >&2
    exit 1
  fi
  echo "Archive checksum verified."
else
  echo "warning: release-archives.sha256 not found; skipping archive checksum." >&2
fi

mkdir -p "$TMP/extract"
tar -xzf "$TMP/$ASSET" -C "$TMP/extract"
BUNDLE=$(find "$TMP/extract" -mindepth 1 -maxdepth 1 -type d -name 'pixora-*' | head -n 1)
if [ -z "$BUNDLE" ]; then
  echo "error: archive does not contain a bundle directory" >&2
  exit 1
fi

if [ -f "$BUNDLE/SHA256SUMS.txt" ]; then
  if command -v sha256sum >/dev/null 2>&1; then
    (cd "$BUNDLE" && sha256sum -c SHA256SUMS.txt >/dev/null) || {
      echo "error: bundle checksum mismatch" >&2
      exit 1
    }
  else
    (cd "$BUNDLE" && shasum -a 256 -c SHA256SUMS.txt >/dev/null) || {
      echo "error: bundle checksum mismatch" >&2
      exit 1
    }
  fi
  echo "Bundle checksums verified."
fi

echo "Close Pixora before updating if it is running."
BACKUP="$INSTALL_DIR/.backup-$CURRENT"
mkdir -p "$BACKUP"
for name in pixora-desktop pixora-desktop-native pixora-mcp; do
  if [ -f "$INSTALL_DIR/$name" ]; then
    cp -p "$INSTALL_DIR/$name" "$BACKUP/$name"
  fi
done
cp -R "$BUNDLE/." "$INSTALL_DIR/"
echo "Updated Pixora $CURRENT -> $LATEST in $INSTALL_DIR"
echo "Previous binaries backed up to $BACKUP"
