#!/usr/bin/env bash
# Import an Apple Developer ID Application certificate into a throwaway CI keychain.
#
# Env (all optional):
#   APPLE_CERTIFICATE            base64-encoded .p12
#   APPLE_CERTIFICATE_PASSWORD   .p12 password
#   APPLE_SIGNING_IDENTITY       e.g. "Developer ID Application: Name (TEAMID)"
#
# Signing is strictly best-effort: unsigned (ad-hoc signed) DMGs are a supported
# release path. If the secrets are missing OR any import step fails, this script
# prints a warning and exits 0 WITHOUT exporting APPLE_SIGNING_IDENTITY, so
# scripts/build-macos-dmg.sh falls back to ad-hoc signing and the release
# continues. On success it exports APPLE_SIGNING_IDENTITY to $GITHUB_ENV.
set -uo pipefail

if [ -z "${APPLE_CERTIFICATE:-}" ] || [ -z "${APPLE_SIGNING_IDENTITY:-}" ]; then
  echo "::notice::APPLE_CERTIFICATE / APPLE_SIGNING_IDENTITY not configured; building an unsigned (ad-hoc signed) DMG."
  exit 0
fi

TMP_DIR="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
KEYCHAIN="$TMP_DIR/autocompare-signing.keychain-db"
CERT="$TMP_DIR/autocompare-cert.p12"
KC_PASS="$(openssl rand -hex 24)"
trap 'rm -f "$CERT"' EXIT

fallback() {
  echo "::warning::Apple certificate import failed ($1); falling back to an unsigned (ad-hoc signed) DMG."
  exit 0
}

printf '%s' "$APPLE_CERTIFICATE" | base64 --decode > "$CERT" 2>/dev/null || fallback "invalid base64 APPLE_CERTIFICATE"
security create-keychain -p "$KC_PASS" "$KEYCHAIN" || fallback "create-keychain"
security set-keychain-settings -lut 21600 "$KEYCHAIN" || fallback "set-keychain-settings"
security unlock-keychain -p "$KC_PASS" "$KEYCHAIN" || fallback "unlock-keychain"
security import "$CERT" -P "${APPLE_CERTIFICATE_PASSWORD:-}" -A -t cert -f pkcs12 -k "$KEYCHAIN" \
  || fallback "import .p12 (wrong password or corrupt certificate?)"
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$KC_PASS" "$KEYCHAIN" >/dev/null \
  || fallback "set-key-partition-list"

# Prepend the CI keychain to the user search list, keeping the existing ones.
EXISTING=()
while IFS= read -r kc; do
  kc="${kc//\"/}"
  kc="${kc#"${kc%%[![:space:]]*}"}"
  [ -n "$kc" ] && EXISTING+=("$kc")
done < <(security list-keychains -d user)
security list-keychains -d user -s "$KEYCHAIN" "${EXISTING[@]+"${EXISTING[@]}"}" || fallback "list-keychains"

if ! grep -Fq "$APPLE_SIGNING_IDENTITY" <<<"$(security find-identity -v -p codesigning "$KEYCHAIN")"; then
  fallback "identity '$APPLE_SIGNING_IDENTITY' not found in the imported certificate"
fi

if [ -n "${GITHUB_ENV:-}" ]; then
  echo "APPLE_SIGNING_IDENTITY=$APPLE_SIGNING_IDENTITY" >> "$GITHUB_ENV"
fi
echo "Imported Developer ID signing certificate; DMG will be Developer ID signed."
