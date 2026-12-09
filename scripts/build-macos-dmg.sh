#!/usr/bin/env bash
# AutoCompare — Clean, deterministic macOS DMG packager (Tauri v2 + native hdiutil).
#
# Why this script instead of Tauri's default Finder-AppleScript DMG step?
#   - Never hangs on Finder Automation permissions or leaves stale `rw.*.dmg` files.
#   - Works reliably both locally and in headless CI.
#   - Builds the v2 UI (`VITE_UI_VERSION=v2`), ad-hoc signs (or uses APPLE_SIGNING_IDENTITY),
#     packages `AutoCompare.app` + `/Applications` symlink into a compressed UDZO DMG,
#     and emits a `.sha256` checksum.
#
# Usage:
#   scripts/build-macos-dmg.sh [--arch native|aarch64|x86_64|universal] [--version X.Y.Z] [--skip-tests] [--open]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DESK="$ROOT/apps/desktop"
VERSION="${RELEASE_VERSION:-$(grep '^version = ' "$ROOT/Cargo.toml" | head -1 | cut -d'"' -f2)}"
HOST_ARCH="$(uname -m)"
ARCH_MODE="native"
SKIP_TESTS=0
OPEN_AFTER=0

while [ $# -gt 0 ]; do
  case "$1" in
    --arch)
      ARCH_MODE="${2:-native}"
      shift 2
      ;;
    --version)
      VERSION="${2#v}"
      shift 2
      ;;
    --skip-tests)
      SKIP_TESTS=1
      shift
      ;;
    --open)
      OPEN_AFTER=1
      shift
      ;;
    -h|--help)
      sed -n '2,14p' "$0"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

TARGET_ARGS=()
OUT_ARCH="$HOST_ARCH"
TARGET_TRIPLE=""
case "$ARCH_MODE" in
  native)
    ;;
  aarch64|arm64)
    TARGET_TRIPLE="aarch64-apple-darwin"
    TARGET_ARGS=(--target "$TARGET_TRIPLE")
    OUT_ARCH="aarch64"
    ;;
  x86_64)
    TARGET_TRIPLE="x86_64-apple-darwin"
    TARGET_ARGS=(--target "$TARGET_TRIPLE")
    OUT_ARCH="x86_64"
    ;;
  universal)
    TARGET_TRIPLE="universal-apple-darwin"
    TARGET_ARGS=(--target "$TARGET_TRIPLE")
    OUT_ARCH="universal"
    ;;
  *)
    echo "Unsupported --arch value: $ARCH_MODE (use native, aarch64, x86_64, or universal)" >&2
    exit 2
    ;;
esac

TAURI_CMD=()
if command -v cargo-tauri >/dev/null 2>&1; then
  TAURI_CMD=("$(command -v cargo-tauri)" tauri)
elif [ -x "$HOME/.cargo/bin/cargo-tauri" ]; then
  TAURI_CMD=("$HOME/.cargo/bin/cargo-tauri" tauri)
elif [ -x "$DESK/node_modules/.bin/tauri" ]; then
  TAURI_CMD=("$DESK/node_modules/.bin/tauri")
elif command -v tauri >/dev/null 2>&1; then
  TAURI_CMD=("$(command -v tauri)")
else
  echo "ERROR: Tauri CLI not found (install cargo-tauri or @tauri-apps/cli)" >&2
  exit 1
fi

# 1. Clean stale leftover rw.*.dmg artifacts from previous interrupted Tauri runs
rm -f "$ROOT"/target/release/bundle/macos/rw.*.dmg \
      "$DESK"/src-tauri/target/release/bundle/macos/rw.*.dmg 2>/dev/null || true

# 2. Ensure frontend deps are installed
if [ ! -x "$DESK/node_modules/.bin/tsc" ]; then
  echo "==> Installing desktop frontend dependencies..."
  (cd "$DESK" && npm ci --no-audit --no-fund)
fi

# 3. Run fast unit tests + build production v2 frontend
if [ "$SKIP_TESTS" -eq 0 ]; then
  echo "==> Running v2 unit tests..."
  (cd "$DESK" && npm test)
fi

echo "==> Building AutoCompare v2 frontend..."
(cd "$DESK" && VITE_UI_VERSION=v2 npm run build)

# 4. Build macOS .app bundle via Tauri (skipping flaky AppleScript DMG step)
echo "==> Building AutoCompare.app ($OUT_ARCH)..."
# Capture the signing identity, then hide it from Tauri: this script signs the
# bundle itself in step 5. An empty-but-set APPLE_SIGNING_IDENTITY (the value an
# unconfigured GitHub secret expands to) makes Tauri run `codesign -s ""`, which
# fails with "no identity found".
SIGN_ID="${APPLE_SIGNING_IDENTITY:-}"
TAURI_CFG='{"build":{"beforeBuildCommand":""}}'
if [ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ] && [ -n "${TAURI_UPDATER_PUBKEY:-}" ]; then
  echo "==> Enabling signed Tauri v2 updater archive (.app.tar.gz + .sig)..."
  TAURI_CFG="$(PUBKEY="$TAURI_UPDATER_PUBKEY" node -e '
    const host = "github.com";
    const endpoint = `https://${host}/Radical-AI-Tech/autocompare/releases/latest/download/latest.json`;
    console.log(JSON.stringify({
      build: { beforeBuildCommand: "" },
      bundle: { createUpdaterArtifacts: true },
      plugins: { updater: { pubkey: process.env.PUBKEY, endpoints: [endpoint] } },
    }));
  ')"
fi
(
  cd "$DESK"
  unset APPLE_SIGNING_IDENTITY APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD
  if [ -z "${TAURI_SIGNING_PRIVATE_KEY:-}" ]; then
    unset TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD
  fi
  TAURI_SKIP_UPDATE_CHECK=1 "${TAURI_CMD[@]}" build \
    --bundles app --ci \
    "${TARGET_ARGS[@]+"${TARGET_ARGS[@]}"}" \
    -c "$TAURI_CFG"
)

CANDIDATES=()
if [ -n "$TARGET_TRIPLE" ]; then
  CANDIDATES+=(
    "$ROOT/target/$TARGET_TRIPLE/release/bundle/macos/AutoCompare.app"
    "$DESK/src-tauri/target/$TARGET_TRIPLE/release/bundle/macos/AutoCompare.app"
  )
fi
CANDIDATES+=(
  "$ROOT/target/release/bundle/macos/AutoCompare.app"
  "$DESK/src-tauri/target/release/bundle/macos/AutoCompare.app"
)

APP_BUNDLE=""
for candidate in "${CANDIDATES[@]}"; do
  if [ -d "$candidate" ]; then
    APP_BUNDLE="$candidate"
    break
  fi
done

if [ -z "$APP_BUNDLE" ]; then
  echo "ERROR: AutoCompare.app bundle not found after Tauri build" >&2
  exit 1
fi
echo "==> Found bundle: $APP_BUNDLE"

# 5. Sign app bundle: Developer ID (hardened runtime + secure timestamp, required
#    for notarization) when APPLE_SIGNING_IDENTITY is set, else clean ad-hoc.
xattr -cr "$APP_BUNDLE" 2>/dev/null || true
if [ -n "$SIGN_ID" ]; then
  echo "==> Signing AutoCompare.app with Developer ID identity..."
  if ! codesign --force --deep --options runtime --timestamp --sign "$SIGN_ID" "$APP_BUNDLE"; then
    # Unsigned/ad-hoc is a supported release path: never block packaging on signing.
    echo "WARNING: Developer ID signing failed; falling back to ad-hoc signing." >&2
    [ -n "${GITHUB_ACTIONS:-}" ] && echo "::warning::Developer ID signing failed; DMG is ad-hoc signed (unsigned)."
    SIGN_ID=""
  fi
fi
if [ -z "$SIGN_ID" ]; then
  echo "==> Ad-hoc signing AutoCompare.app (unsigned build)..."
  codesign --force --deep --sign - "$APP_BUNDLE"
fi
codesign --verify --deep --strict --verbose=2 "$APP_BUNDLE"

# 6. Stage DMG contents with /Applications drag-install symlink
STAGE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/autocompare-dmg.XXXXXX")"
trap 'rm -rf "$STAGE_DIR"' EXIT

cp -R "$APP_BUNDLE" "$STAGE_DIR/AutoCompare.app"
ln -s /Applications "$STAGE_DIR/Applications"

OUT_DIR="$ROOT/dist"
mkdir -p "$OUT_DIR"
DMG_PATH="$OUT_DIR/AutoCompare-${VERSION}-macos-${OUT_ARCH}.dmg"
rm -f "$DMG_PATH" "${DMG_PATH}.sha256"

echo "==> Creating compressed UDZO DMG at $DMG_PATH..."
hdiutil create \
  -volname "AutoCompare ${VERSION}" \
  -srcfolder "$STAGE_DIR" \
  -ov \
  -format UDZO \
  -imagekey zlib-level=9 \
  "$DMG_PATH"

# Sign the DMG container too when a real identity exists (notarization prerequisite).
if [ -n "$SIGN_ID" ]; then
  codesign --force --timestamp --sign "$SIGN_ID" "$DMG_PATH" \
    || echo "WARNING: DMG container signing failed; continuing with unsigned DMG container." >&2
fi

# 7. Emit SHA-256 checksum
(cd "$OUT_DIR" && shasum -a 256 "$(basename "$DMG_PATH")" > "$(basename "$DMG_PATH").sha256")

DMG_SIZE="$(du -h "$DMG_PATH" | awk '{print $1}')"
echo ""
echo "DMG_OK: $DMG_PATH ($DMG_SIZE)"
echo "SHA256: $(cat "${DMG_PATH}.sha256")"

if [ "$OPEN_AFTER" -eq 1 ]; then
  open "$DMG_PATH"
fi
