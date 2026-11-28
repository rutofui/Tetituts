# Local macOS app bundle

`build-macos-app.sh` wraps an already-built Tauri executable in a minimal
`Tetituts.app` and applies an ad-hoc signature. It does not build the app or
request entitlements. No microphone or other unsupported entitlements are
added. The bundle has no custom icon.

Run from the repository root, passing the executable and an existing or new
output directory:

```sh
desktop/packaging/build-macos-app.sh \
  desktop/target/debug/tetituts-desktop \
  /tmp/tetituts-packaging
```

The script refuses to replace an existing `Tetituts.app`. Ad-hoc signing is
for local packaging and verification only. Production Developer ID signing,
entitlements review, and notarization require a separate release workflow.
