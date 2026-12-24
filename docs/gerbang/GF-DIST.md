# GF-DIST — Signed installers, notarization, Linux packages, upgrades, and builds without test hooks

Gate status is pending. No hardware runs are recorded. Leave capability-matrix cell statuses pending when only local evidence is available.

## Objective

Verify on clean machines that users can install and run the distribution artifacts. Cover the signed Windows installer, the notarized macOS bundle signed with Developer ID, Linux packages, upgrades that preserve pairing, and distribution builds that exclude `dev-hooks`. The source criteria are in sections 7 and 8 of `BUILDING_PLAN.md` and the WS-77 plan. The plan recorded no published artifacts. The local bundle signed with the “Tetituts Local Dev” identity is for local testing and does not count as evidence for this gate. See `desktop/packaging/README.md`.

## Devices and prerequisites

- Use a clean VM or device for each target, with no existing Tetituts installation or development toolchain. Record the Windows version, macOS version, and Linux distribution and version. Use signing credentials separate from the macOS development identity. Test both the Linux .deb package and AppImage.
- Obtaining signing credentials requires a manual step. The plan assigns no H-number yet. Where credentials are unavailable, mark the affected check `blocked-on-manual-step` and record what is missing.
  - Windows requires an Authenticode code-signing certificate and a way to sign the artifacts. Use the key format and storage required by the provider.
  - macOS requires an Apple developer “Developer ID Application” identity, notarization credentials for `notarytool`, and entitlements. The notarization host must be able to reach Apple's services.
  - The plan does not require a signature for Linux. For any signed package, record the key and verification method.
- Use the WS-77 signing and notarization scripts in `desktop/packaging/**` and the Tauri bundler configuration in `desktop/tauri.conf.json`. The scripts read credentials from the environment and stop with an explicit error when required values are missing. The packaging README identifies the scripts and records WS-77 status. Record whether the bundler has yet to run, as tracked in WS-77 subtask 6.
- Build the distribution configuration without `dev-hooks`, which Cargo disables by default. Check `[features]` in the [engine manifest](../../Cargo.toml) and the [desktop manifest](../../desktop/Cargo.toml).
- For the upgrade, have consecutive artifacts N and N+1 signed with the same identity.
- For GF-DIST.8, have a second paired device to check whether the peer stays online. Its build must be compatible with control ALPN `tetituts/control/2`.

## Step 0. Build and launch

Use each target's own CI runner, VM, or device to build its artifacts.

1. Build the distribution executable with `cargo build --release --locked --manifest-path desktop/Cargo.toml` and leave `--features dev-hooks` off. Run the WS-77 bundler or packaging script for the target.
2. Copy the resulting artifact to the clean machine and leave the source tree on the build machine. Install through the normal user flow. Use NSIS, drag the `.app` or open the `.dmg`, run `dpkg -i` or `apt install ./x.deb`, or make the AppImage executable with `chmod +x`, as appropriate.
3. Launch Tetituts and confirm it selected the native adapter. WS-40 and WS-77 track this step, and the plan specifies no adapter diagnostic flag. Record `AppState.support` labels, basic input capture and injection in the test window, and the outcome of the relevant OS functionality gate. If the evidence is insufficient, record “not verified.”
4. Record the artifact name, SHA-256 hash, version and size, and the clean machine's OS.

## Test steps

- **GF-DIST.1. Windows signature.** Run `signtool verify /pa /v <file>` or `Get-AuthenticodeSignature` on the installer and installed executable. The signature must be valid, timestamped, and chain to a trusted root. Install on a clean Windows machine and record the exact SmartScreen or publisher prompts before continuing. An “Unknown publisher” warning fails the check. Install, launch, and uninstall the app. Check that no processes or services remain.
- **GF-DIST.2. macOS signature, notarization, and Gatekeeper.** For the resulting app or disk image, run `codesign --verify --deep --strict --verbose=2 <app>`. Run `codesign -dv --verbose=4 <app>` and verify “Developer ID Application” as the authority. “Tetituts Local Dev” and ad-hoc signatures fail this check. Inspect the designated requirement and verify that it identifies the signing certificate. A `cdhash`-only requirement fails the check. Run `xcrun stapler validate <app>` and `spctl -a -vv -t exec <app>`. The last command must report “accepted ... source=Notarized Developer ID.” Download the artifact in a way that gives it a quarantine attribute. Open it on a clean Mac and check for any warning that Apple could not verify the app. Record the signing identity and notarization submission ID from the `notarytool` log.
- **GF-DIST.3. Linux packages.** Install the `.deb` on a clean Debian or Ubuntu machine and run the AppImage on a clean system. Record missing runtime dependencies. Installation should require only documented dependencies, and the app should launch on X11, Wayland, or both as covered by the related OS gates. Check the icon and menu entry. Verify that uninstall removes the package files and preserves user data. Record the version, `dpkg -I` or `dpkg -c` output, and the verification key if applicable.
- **GF-DIST.4. Test hook files and strings.** Inspect every distribution artifact. It must contain no `tetituts-selftest` file. Inspect the main executable with `strings` or `grep -a` for the K-9 variables read by test hooks, including `TETITUTS_SINK`, `TETITUTS_SOURCE`, `TETITUTS_LATENCY_LOG`, and `TETITUTS_REQUIRE_TCC`. Record anything present. Check whether any strings are active in GF-DIST.5 before treating their presence as a failure.
- **GF-DIST.5. Test hooks are inactive.** Launch the installed executable with `TETITUTS_SINK=record TETITUTS_RECORD_PATH=<file> TETITUTS_SOURCE=script TETITUTS_LATENCY_LOG=<file>`. Also try `--self-test input`. Under K-9 and WS-77 subtask 3, the executable ignores the variables, creates no recording or log, continues to use the native input sink, rejects `--self-test`, creates no `dev-hooks-active.json` in the profile directory, and does not register `dev_fixtures`. Confirm the running instance still works normally.
- **GF-DIST.6. User data excluded from distribution.** Verify that the artifacts contain no identity, peer data, or private keys. On first launch, the app creates a new identity and stores the private key in the OS keyring under `device-identity-v1` for the default profile. Named profiles append `/<profile>`. See [`Profile::keyring_account`](../../desktop/src/profile.rs). The configuration files must contain no private key.
- **GF-DIST.7. First pairing.** On the clean machine, pair with a second device using a six-digit code. Note the device fingerprint shown in the app and the contents of the app configuration directory. The relevant files are `peers.json`, `settings.json`, and `layout.json`. These files must contain no secrets. [Configuration directory lookup in `runtime::start`](../../desktop/src/runtime.rs)
- **GF-DIST.8. Upgrade preserves pairing.** With version N installed and paired as in GF-DIST.7, install N+1 over it using the installer or package, or by replacing the `.app`. Keep the previous user data and leave version N in place until the upgrade replaces it. Verify the fingerprint is unchanged, the peer stays paired and comes online, and the name, port, receive folder, shortcut, and layout are preserved. Record any unexpected Keychain prompt. The rollout plan allows a one-time prompt after a change of signing identity. On macOS, Accessibility, Input Monitoring, and Local Network permissions should persist under the same identity. Test recovery with disposable copies of the profile. For a v1 display layout, verify that `layout.v1.bak` preserves the original bytes. For malformed JSON, verify that a `.corrupt` copy preserves the original bytes and the app displays a recovery notice. Repeat with different invalid data to check that earlier backups survive. After settings recovery and another restart, confirm clipboard sharing stays paused and incoming connections and diagnostics stay off. See [profile recovery](../../desktop/src/store.rs). If you uninstall and reinstall without deleting user data, verify the keyring identity and paired peer survive.
- **GF-DIST.9. Smoke test each installation.** Launch each installed artifact and verify the tray icon appears. Start and stop control with the second device in a test area. Close the main window and verify the app stays in the tray. Quit from the tray. Complete the separate OS functionality gates for platform coverage.

## Measurements to record

| Measurement | Format | Step |
|---|---|---|
| Artifact name, version, SHA-256, and size by target | Text | 0 |
| Clean machine OS and version | Text | 0 |
| Signature verification output from signtool, codesign, spctl, and stapler | Text | GF-DIST.1–.2 |
| Signing identity and notarization ID | Text | GF-DIST.2 |
| Linux installation and removal outcomes and dependencies | Text | GF-DIST.3 |
| Test hook files found, with none expected | Text | GF-DIST.4 |
| Whether the distribution build ignored the K-9 variables and rejected `--self-test` | Yes/no per check | GF-DIST.5 |
| Fingerprint before and after upgrade, peer status, and settings | Text | GF-DIST.7–.8 |

## Pass criteria

1. X-DIST-WIN. GF-DIST.1 verifies a valid timestamped signature and installation on clean Windows without an unknown publisher warning.
2. X-DIST-MAC. GF-DIST.2 verifies that `codesign` accepts a Developer ID signature, notarization succeeds, the ticket is stapled, `spctl` accepts the app, and a clean Mac can open the quarantined app without a warning.
3. X-DIST-LINUX. GF-DIST.3 installs and runs each claimed package format on a clean system.
4. X-DIST-UPGRADE. GF-DIST.8 preserves the fingerprint, pairing, and settings on every claimed target.
5. X-DIST-NOHOOKS. GF-DIST.4–.5 find zero test hook files in all artifacts. K-9 variables are ignored, `--self-test` is rejected, and `dev-hooks-active.json` is absent.

A local developer-signed bundle, tests on the development Mac, and automated tests do not count toward this gate.

## Matrix cells covered

GF-DIST closes no grid cells. It covers Table B items X-DIST-WIN (GF-DIST.1), X-DIST-MAC (GF-DIST.2), X-DIST-LINUX (GF-DIST.3), X-DIST-UPGRADE (GF-DIST.8), and X-DIST-NOHOOKS (GF-DIST.4–.5). See [the capability matrix](../matriks-kemampuan.md). External release also depends on Q-10 and the other DS-F gates.

## If a test fails

Record the artifact hash, step, complete verification output, and logs. Mark the check `failed` and make no partial claim. Mark unavailable credentials or accounts `blocked-on-manual-step` and record what is missing. Keep the complete `notarytool` log if notarization fails. If a distribution artifact contains test hooks, treat this as a build configuration defect. Mark X-DIST-NOHOOKS `failed` on the results sheet, keep the matrix row `pending-validation` with evidence “GF-DIST failed <date>,” and withhold that artifact from distribution.

## Results sheet

```
Date:                   Commit:               Tester:
Target: Windows | macOS | Linux (deb) | Linux (AppImage)   (cross out any untested targets)
Clean machine: OS/version:                    Artifact N: name/version/SHA-256:     Artifact N+1:
Credentials available? (Windows certificate / Developer ID / notarytool):     If unavailable, name the credential preventing the test:
GF-DIST.1 : verification=        timestamp=      warnings=
GF-DIST.2 : codesign=     Authority=     stapler=     spctl=     notarization ID=     quarantine=
GF-DIST.3 : package=    dependencies=    launch=    uninstall=
GF-DIST.4 : test hook files found:         GF-DIST.5 : K-9 ignored?  --self-test rejected?  dev-hooks-active.json present?
GF-DIST.6 :     GF-DIST.7 : fingerprint=
GF-DIST.8 : fingerprint unchanged?  peer online without pairing again?  settings preserved?  Keychain prompt?  system permissions preserved?
GF-DIST.9 :
Table B items: X-DIST-WIN=  X-DIST-MAC=  X-DIST-LINUX=  X-DIST-UPGRADE=  X-DIST-NOHOOKS=
```
