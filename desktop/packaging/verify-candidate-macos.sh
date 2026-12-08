#!/bin/bash
# Verify the payloads that users actually receive on each macOS installation route.
set -euo pipefail
work=$(mktemp -d)
mounted=
cleanup() {
  if [[ -n "$mounted" ]]; then hdiutil detach "$mounted"; fi
  security delete-keychain "$work/signing.keychain-db" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT
verify_app() {
  local app=$1
  codesign --verify --deep --strict --verbose=2 "$app"
  codesign -dvv "$app" 2>&1 | grep -Fx "TeamIdentifier=$APPLE_TEAM_ID"
  spctl --assess --type execute -vv "$app"
  xcrun stapler validate "$app"
  test "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")" = "$VERSION"
  local exe="$app/Contents/MacOS/tetituts-desktop"
  python3 - "$exe" <<'PYTHON'
import os, sys
from pathlib import Path
binary = Path(sys.argv[1]).read_bytes()
for expected in (os.environ["PUBLIC_KEY"].strip(), f"https://github.com/{os.environ['GH_REPO']}/releases/latest/download/latest.json"):
    if expected.encode() not in binary:
        raise SystemExit("Missing production updater configuration in shipped executable")
PYTHON
  bash desktop/packaging/tests/test-dist.sh "$exe"
}
archive=(release/*.app.tar.gz)
tar -xzf "${archive[0]}" -C "$work"
verify_app "$work/Tetituts.app"
dmg=(release/*.dmg)
keychain="$work/signing.keychain-db"
pass=$(openssl rand -hex 32)
security create-keychain -p "$pass" "$keychain"
security unlock-keychain -p "$pass" "$keychain"
printf '%s' "$APPLE_CERTIFICATE" | base64 -D > "$work/identity.p12"
security import "$work/identity.p12" -k "$keychain" -P "$APPLE_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
security set-key-partition-list -S apple-tool:,apple: -s -k "$pass" "$keychain" >/dev/null
codesign --force --keychain "$keychain" --sign "$APPLE_SIGNING_IDENTITY" --timestamp "${dmg[0]}"
xcrun notarytool submit "${dmg[0]}" --apple-id "$APPLE_ID" --password "$APPLE_PASSWORD" --team-id "$APPLE_TEAM_ID" --wait --output-format json > "$work/notary.json"
jq -e '.status == "Accepted"' "$work/notary.json"
xcrun stapler staple "${dmg[0]}"
codesign --verify --strict "${dmg[0]}"
xcrun stapler validate "${dmg[0]}"
spctl --assess --type open --context context:primary-signature -vv "${dmg[0]}"
mkdir "$work/mount"
hdiutil attach "${dmg[0]}" -readonly -nobrowse -mountpoint "$work/mount"
mounted="$work/mount"
verify_app "$mounted/Tetituts.app"
printf 'VERIFIED_PUBLISHER=%s\n' "$APPLE_TEAM_ID" >> "$GITHUB_ENV"
shasum -a 256 "$mounted/Tetituts.app/Contents/MacOS/tetituts-desktop" | awk '{print "VERIFIED_EXE_SHA256="$1}' >> "$GITHUB_ENV"
