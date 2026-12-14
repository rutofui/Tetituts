#!/bin/bash
set -euo pipefail
umask 077
work=$(mktemp -d)
trap 'security delete-keychain "$work/signing.keychain-db" 2>/dev/null || true; rm -rf "$work"' EXIT
dmg=(release/*.dmg)
keychain="$work/signing.keychain-db"
pass=$(openssl rand -hex 32)
security create-keychain -p "$pass" "$keychain"
security unlock-keychain -p "$pass" "$keychain"
printf '%s' "$APPLE_CERTIFICATE" | base64 -D > "$work/identity.p12"
security import "$work/identity.p12" -k "$keychain" -P "$APPLE_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
rm -f "$work/identity.p12"
security set-key-partition-list -S apple-tool:,apple: -s -k "$pass" "$keychain" >/dev/null
codesign --force --keychain "$keychain" --sign "$APPLE_SIGNING_IDENTITY" --timestamp "${dmg[0]}"
xcrun notarytool submit "${dmg[0]}" --apple-id "$APPLE_ID" --password "$APPLE_PASSWORD" --team-id "$APPLE_TEAM_ID" --wait --output-format json > "$work/notary.json"
jq -e '.status == "Accepted"' "$work/notary.json"
xcrun stapler staple "${dmg[0]}"
