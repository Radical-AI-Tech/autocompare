#!/usr/bin/env bash
# Best-effort notarize + staple of the built DMG (dist/AutoCompare-*-macos-*.dmg).
#
# Skips (exit 0) when the DMG is not Developer ID signed (i.e. the unsigned /
# ad-hoc path) or when APPLE_ID / APPLE_APP_SPECIFIC_PASSWORD / APPLE_TEAM_ID are
# missing. A notarization failure is reported as a warning and never blocks the
# release: the signed-but-not-notarized DMG is still shipped.
set -uo pipefail

shopt -s nullglob
DMGS=(dist/AutoCompare-*-macos-*.dmg)
if [ "${#DMGS[@]}" -eq 0 ]; then
  echo "ERROR: no DMG found under dist/" >&2
  exit 1
fi
DMG_FILE="${DMGS[0]}"

if ! grep -q "Authority=Developer ID Application" <<<"$(codesign -dv --verbose=2 "$DMG_FILE" 2>&1)"; then
  echo "::notice::$DMG_FILE is not Developer ID signed (unsigned/ad-hoc build); skipping notarization."
  exit 0
fi
if [ -z "${APPLE_ID:-}" ] || [ -z "${APPLE_APP_SPECIFIC_PASSWORD:-}" ] || [ -z "${APPLE_TEAM_ID:-}" ]; then
  echo "::notice::Notarization secrets not configured; shipping signed but un-notarized DMG."
  exit 0
fi

warn() {
  echo "::warning::Notarization failed ($1); shipping signed but un-notarized DMG."
  exit 0
}

xcrun notarytool submit "$DMG_FILE" \
  --apple-id "$APPLE_ID" \
  --password "$APPLE_APP_SPECIFIC_PASSWORD" \
  --team-id "$APPLE_TEAM_ID" \
  --wait || warn "notarytool submit"
xcrun stapler staple "$DMG_FILE" || warn "stapler staple"
spctl -a -t open --context context:primary-signature -v "$DMG_FILE" || warn "spctl assessment"
(cd "$(dirname "$DMG_FILE")" && shasum -a 256 "$(basename "$DMG_FILE")" > "$(basename "$DMG_FILE").sha256")
echo "Notarized and stapled $DMG_FILE"
