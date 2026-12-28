# Local macOS bundles and development signing

The scripts in this directory package a built executable as `Tetituts.app` with bundle identifier `local.tetituts.desktop`, sign it, install it in a fixed location, and launch it for testing.

macOS privacy permissions (TCC), including Accessibility, Input Monitoring, Local Network, and Bluetooth, are tied to the **bundle identifier and designated requirement**. With ad-hoc signing, that requirement uses a `cdhash` that changes with each build and invalidates permissions. The self-signed `Tetituts Local Dev` identity makes the requirement `identifier "local.tetituts.desktop" and certificate leaf = H"…"` stable across builds, so you can grant permissions once.

These scripts cover local development and testing. See [desktop releases and updates](#desktop-releases-and-updates) for production packaging, Developer ID signing, entitlements, and notarization.

## Scripts

| Script | Purpose |
|---|---|
| `create-dev-identity.sh [--name <CN>] [--keychain <path>] [--no-trust] [--check] [--dry-run]` | Create the self-signed `Tetituts Local Dev` code signing identity in the login keychain (H-1a). Repeated runs are safe and reapply `codesign` access (the partition list). The directory and any existing keychain file passed to `--keychain` must belong to the current user. The script resolves symlinks before checking ownership regardless of case, `//`, or `/Volumes/<disk>/…` in the path. Rejected paths exit 2, or 1 with `--check`. `--check` uses 0 or 1 for results. Invalid arguments exit 2. |
| `build-macos-app.sh <executable> <output-dir> [--bundle-version X.Y.Z] [--identity <name>] [--keychain <path>] [--replace]` | Package an executable as `<output-dir>/Tetituts.app` with the desktop icon and version from `desktop/Cargo.toml`. For a separately versioned test binary, supply its numeric version explicitly. Without `--identity`, the script signs ad hoc. A name must match exactly one keychain signing identity. Zero or multiple matches exit 1. You can also supply a 40-digit hexadecimal SHA-1. Use `--replace` to overwrite an existing bundle. |
| `verify-requirement.sh <app-a> <app-b>` | Pass if both bundles have the same designated requirement and it contains no `cdhash`. |
| `install-dev.sh <executable\|Tetituts.app> [--identity <name>] [--keychain <path>] [--replace]` | Install one bundle in `~/Applications/Tetituts-dev/Tetituts.app` or the location selected by `$TETITUTS_DEV_HOME`. |
| `run-profile.sh <profile> <port> [VAR=value…]` | Launch the installed bundle through `open -n --env …` with `--profile` and `--port`. |
| `selftest.sh [--expect-identity <name> \| --allow-adhoc] [--timeout <seconds>] <mode> [VAR=value…]` | Launch the installed bundle with `--self-test <mode> --report <file>`, verify its bundle identifier and signing identity, then read the report. The Authority and `certificate leaf = H"<SHA-1>"` must match the current identity with that exact name. Set `TETITUTS_KEYCHAIN=<path>` to search one keychain. Exit codes are 0 for pass, 1 for a failed action, 2 for a prerequisite failure, 3 for a missing or invalid report or timeout, and 4 for an inconclusive result with skipped actions. |

The desktop uses `--port` when initializing a profile without saved settings. An existing profile keeps its saved port on relaunch and upgrade. Use **Settings → Network → Connection port** to update it.

The bundle executable is always `Contents/MacOS/tetituts-desktop`, regardless of the source filename. `Info.plist` includes `NSLocalNetworkUsageDescription`, `NSBonjourServices` (`_tetituts._tcp`), `NSBluetoothAlwaysUsageDescription`, `LSMinimumSystemVersion` 11.0, and `NSHighResolutionCapable`. Development bundles omit entitlements and hardened runtime.

Launch the installed bundle through `open`, `run-profile.sh`, or `selftest.sh` so macOS attributes permissions to Tetituts. Running `~/Applications/Tetituts-dev/Tetituts.app/Contents/MacOS/tetituts-desktop` directly attributes them to the terminal. `open` does not inherit shell environment variables. Pass them as `VAR=value` arguments and the scripts convert them to `open --env VAR=value`.

`selftest.sh` reads the following `--report` JSON format.

```json
{"version": 1, "mode": "input", "actions": [
  {"name": "click", "status": "pass", "detail": "free text"},
  {"name": "capture-tap", "status": "skip", "detail": "Input Monitoring permission is missing"}
]}
```

The `status` field is `pass`, `fail`, or `skip`. With `TETITUTS_REQUIRE_TCC=1`, missing permissions produce `fail`.

## H-1a — Create the signing identity once

Run these commands from the repository root in Terminal. The dry run prints the planned operations.

```sh
desktop/packaging/create-dev-identity.sh --dry-run
desktop/packaging/create-dev-identity.sh
```

The script creates a self-signed `Tetituts Local Dev` certificate (RSA 2048, valid for ten years, for code signing only). It imports the signing identity into the **login keychain**, grants `codesign` access, and trusts it for code signing in the current user's trust settings. It leaves the system keychain untouched. Expect the following prompts.

1. `security set-key-partition-list` asks for the password to unlock `…login.keychain-db`. Enter your Mac login password so `codesign` can use the key without repeated prompts. The script updates only the key labeled `Tetituts Local Dev` and reports that exactly one key was affected. It does not store the password.
2. macOS asks for authorization to change certificate trust settings. Enter your password or use Touch ID.
3. If final verification or the first signed build says *“codesign wants to access key 'Tetituts Local Dev'”*, choose **Always Allow**.

A repeated run reuses the existing certificate and asks for the keychain password again to reapply the partition list. If the password is incorrect or you cancel, the script exits 1 and reports that the identity was imported but `codesign` access could not be configured. Rerun the script, then verify it.

```sh
desktop/packaging/create-dev-identity.sh --check && echo ready
security find-identity -v -p codesigning     # Includes "Tetituts Local Dev"
```

`--check` is read-only and verifies that the identity exists and is trusted. Confirm `codesign` access using the message that one key was affected, the identity readiness message, and exit status 0 from the last full run. If multiple certificates have the same name, the script asks you to remove the duplicates in Keychain Access.

## H-1b — Install the signed bundle and grant permissions

After H-1a, install the test bundle with the new identity.

```sh
# Self-test bundle built with dev-hooks
sh desktop/packaging/install-dev.sh platform/macos/target/debug/tetituts-selftest \
  --identity "Tetituts Local Dev" --replace
open -n -W ~/Applications/Tetituts-dev/Tetituts.app --args request
```

The pre-WS-01 MacProbe supports only `status`, `capture`, and `self-test`. It does not request permissions or support `--self-test <mode> --report`, so check permissions for the bundle through LaunchServices with these commands.

```sh
open -n -W --stdout "$(tty)" --stderr "$(tty)" \
  ~/Applications/Tetituts-dev/Tetituts.app --args status      # Accessibility/ListenEvent/PostEvent
open -n -W --stdout "$(tty)" --stderr "$(tty)" \
  ~/Applications/Tetituts-dev/Tetituts.app --args self-test   # Optional
```

`install-dev.sh` prints the Authority (`Tetituts Local Dev`) and designated requirement. An ad-hoc warning means H-1a has yet to succeed and permissions will be lost between builds.

In **System Settings → Privacy & Security**, grant these permissions to `~/Applications/Tetituts-dev/Tetituts.app`.

- **Accessibility** allows input injection.
- **Input Monitoring** allows keyboard and mouse capture.
- **Local Network** allows mDNS and LAN connections. The entry appears after the app first uses the local network. Grant access when prompted.
- Grant pasteboard access if the WS-21 clipboard test reports that macOS asked for it.
- **Bluetooth** is required only for H-2 (WS-74).

If Tetituts is missing from Accessibility or Input Monitoring, select **+** and add the bundle from `~/Applications/Tetituts-dev/`. On the first signed desktop launch, Keychain may prompt for the `device-identity-v1` entry created by a previous ad-hoc build. Choose **Always Allow**.

Future bundles installed with `--identity "Tetituts Local Dev"` inherit permissions through the same bundle identifier and signing identity. Starting with WS-01, use the following check with the `tetituts-selftest` bundle or the desktop app built with `dev-hooks`.

```sh
sh desktop/packaging/selftest.sh input TETITUTS_REQUIRE_TCC=1
```

Exit 0 means the check passed. Exit 2 means the bundle or identity does not match. This includes a bundle signed with an old certificate of the same name after recreating an identity. TCC permissions are tied to the old certificate's SHA-1, so reinstall the bundle and grant permissions again. Exit 1 means at least one action failed. Read the per-action summary to identify missing permissions or other causes. Exit 3 means a missing report or timeout. Exit 4 means at least one action was skipped.

## Host application permissions

The scripts use `open`, so macOS treats Tetituts as responsible for its own permissions. Terminal and coding-agent hosts such as T3 Code can run without Accessibility or Input Monitoring. If a signed build waits for a `codesign` key access prompt, complete step 3 of H-1a by choosing **Always Allow**, then rerun the build.

## Revoke permissions and remove the identity

```sh
tccutil reset Accessibility local.tetituts.desktop
tccutil reset ListenEvent   local.tetituts.desktop   # Input Monitoring
tccutil reset PostEvent     local.tetituts.desktop   # Event posting
security delete-identity -t -c "Tetituts Local Dev" ~/Library/Keychains/login.keychain-db
                                                      # Certificate, key, and trust settings
rm -rf ~/Applications/Tetituts-dev                    # Installed bundle
```

Revoke Local Network and Bluetooth access in **System Settings → Privacy & Security**.

## Test the scripts

The tests leave the actual login keychain, trust settings, and `~/Applications/Tetituts-dev` untouched. Keychain tests create a temporary keychain, restore the keychain search list immediately, and address all operations by explicit path. This keeps the test keychain out of the search list even if the test is forcibly stopped. A cleanup trap removes it on normal termination.

```sh
bash desktop/packaging/tests/test-build.sh            # Ad-hoc bundle, Info.plist, --replace
bash desktop/packaging/tests/test-identity.sh         # create-dev-identity.sh with a temporary keychain
bash desktop/packaging/tests/test-launch.sh           # install-dev, run-profile, selftest with a stub bundle
bash desktop/packaging/tests/test-identity-bundle.sh  # End-to-end --identity path with an untrusted test identity
bash desktop/packaging/tests/test-sign-notarize.sh    # Stubbed signing and notarization without credentials
bash desktop/packaging/tests/test-dist.sh             # Distribution binary and bundle without test hooks
```

When using the orchestrator, run each line through `~/.claude/skills/orchestrator/jalankan-aman.sh`. Run tests that launch bundles one at a time because they share the GUI session.

# Distribution (WS-77)

These instructions cover distributable artifacts. Local packaging scripts leave publication to the separate release workflow.

## Windows x64 installer

On Windows x64, install Rust with the x64 MSVC toolchain, Visual Studio Build Tools with **Desktop development with C++** and the Windows SDK, and Node.js with npm. [Tauri prerequisites for Windows](https://v2.tauri.app/start/prerequisites/#windows).

Run these commands in PowerShell from the repository root.

```powershell
Set-Location desktop
npm.cmd ci --prefix packaging/cli --ignore-scripts --no-audit
node packaging/cli/node_modules/@tauri-apps/cli/tauri.js build --bundles nsis -- --locked
```

Find `Tetituts_<version>_x64-setup.exe` in `desktop/target/release/bundle/nsis/`. The version for both platforms comes from `desktop/Cargo.toml`. Windows installer settings are in `desktop/tauri.windows.conf.json`. The installer installs for the current user and downloads WebView2 when needed. [Tauri Windows installer options](https://v2.tauri.app/distribute/windows-installer/#webview2-installation-options).

In GitHub, open **Actions → Windows installer → Run workflow**. After the installation and uninstallation test passes, download the **Tetituts-Windows-x64** artifact and extract the installer from the ZIP file.

### Test the packaged Windows updater

Dispatch **Windows installer** with `qa_runtime=true` on the candidate source SHA. The jobs build two disposable current-user NSIS versions with `windows-update-qa`, sign the newer installer with a temporary Tauri updater key, and serve the test feed on loopback. They exercise launch refusal, upgrade and restart, offline repair after keeper interruption, and reconciliation after a manual installer repairs a missing executable. Check that all matrix jobs pass on the same SHA. The jobs keep the temporary packages inside the runners.

Ordinary Windows installers use manual updates. The protected candidate workflow offers an explicit `windows_delivery=updater` option for current-user NSIS installations at `%LOCALAPPDATA%\Tetituts`. It builds with the `windows-update` feature, the production trust root and the production HTTPS feed. Qualify both the timestamped Windows signature and the Tauri package signature, then repeat the two-version tests with the exact candidate installer.

During an admitted update, Tetituts keeps the old profile and package locks until the helper can start the verified installer. The helper runs from `%APPDATA%\local.tetituts.desktop\package-locks` outside the installation being replaced. If the installed executable still runs, reopening Tetituts after an interruption attempts repair from the cached installer after checking the version-bound Tauri signature again. If the executable is missing or cannot start, repair using Tetituts’ official signed installer. The application keeps profiles closed until it verifies the NSIS receipt and installed files. Keep the transaction directory available while investigating an interrupted qualified update.

For manual repair of a pending transaction, use an official installer for the pending version or a newer version. Verify its published SHA-256 and confirm `Get-AuthenticodeSignature` reports a valid signature from the release’s expected certificate. Wait until Tetituts and its update helper and installer have stopped, then run the verified installer in the standard current-user directory. Verify the installed executable’s signature before starting it with `--reconcile-windows-manual-install=<installed-version>` using `Start-Process -Wait -PassThru`. The operator performs the certificate and digest verification. Exit code `0` means Tetituts checked the installed version, uninstall registration and package locks, then archived the transaction beside the package lock files. Launch Tetituts normally afterwards. Keep the transaction files if reconciliation fails or needs investigation.

## Desktop releases and updates

A change to application or packaging code on `main` builds test packages for macOS universal, Windows x64 and Linux x64. Sign in to GitHub, open the successful run for your commit, download the ZIP under **Artifacts** and extract it. A test macOS DMG uses ad hoc signing. An extracted AppImage needs executable permission (`chmod +x Tetituts-QA_*.AppImage`). The test packages have in-app updates disabled. [Desktop test packages](https://github.com/rutofui/Tetituts/actions/workflows/desktop-release.yml)

The test package workflow and the production build check the embedded Tauri asset names against the runtime files in `desktop/ui`. The check expects the native transport at `/lib/ipc.js` and rejects test pages and fixtures. Run `python3 -B desktop/packaging/verify_ui_assets.py PATH_TO_EXECUTABLE` to check a local build. For a universal Mac executable, add `--universal` to check each architecture with `lipo`. This check covers file names. Launch the package to verify that its pages and commands work together.

The Linux package test requires GNU binutils and the matching executable next to the `bundle` directory. Before installing anything it checks the Debian executable, the AppImage code and data sections, and the embedded UI paths against the build. It accounts for Tauri's package tag and the library search paths set by linuxdeploy. The test also compares the installed executable with the extracted one. These checks cover the application payload. Verify the downloaded package hash separately.

Run the QA login check on an isolated Xvfb display without a tray host. It needs `python3-pyatspi` and `python3-xlib`. After checking restart, login recovery and compact headings, it asks the QA window to close via `WM_DELETE_WINDOW` and requires a zero exit code.

### Desktop pre-release mirror

To build an alpha that updates a regular installation, run **Desktop test packages** manually on `main` with a numeric `alpha_version` such as `0.1.34`. Leave `linux_smoke_only` off. The three `Tetituts-alpha` artifacts use the usual app ID, executable and installation paths. Push builds and runs with an empty version keep the separate QA identity. Neither mode signs for production or publishes a release.

Before publishing a pre-release, check all three `test-package.json` files against the same commit, numeric version, `alpha` mode and installer digests. Include the four installers and their `SHA256SUMS.txt` in a GitHub pre-release tagged `vX.Y.Z-alpha`. State the signing and device testing limits in its release notes.

[GitHub Releases](https://github.com/rutofui/Tetituts/releases) hosts individual public downloads. The [GitHub Packages mirror](https://github.com/users/rutofui/packages/container/package/tetituts) distributes the four installers and `SHA256SUMS.txt` together as a versioned OCI artifact. Use [ORAS](https://oras.land/docs/commands/oras_pull/) to extract the files.

The package is public. No GitHub account, registry login or Docker daemon is required. Run the following in an empty directory. Replace the example tag with a version listed on the package page.

```sh
oras pull ghcr.io/rutofui/tetituts:v0.1.32-alpha
sha256sum --check SHA256SUMS.txt
```

On macOS, use `shasum -a 256 -c SHA256SUMS.txt` for the second command. In PowerShell, run `Get-FileHash Tetituts_* -Algorithm SHA256` and compare the four values with `Get-Content SHA256SUMS.txt`.

The [mirror workflow](../../.github/workflows/desktop-packages.yml) checks that the tag points to a commit on `main`, verifies the release assets and compares a fresh pull with the downloads. To copy an earlier pre-release or retry an interrupted upload, run **Mirror desktop pre-releases to GHCR** from `main` with the exact tag. If an existing tag has a different digest, investigate the discrepancy and publish corrections with a new version. The mirror leaves the production updater and `latest` untouched.

### Create a production candidate

A repository administrator dispatches **Desktop production** on protected `main` in `candidate` mode with the exact main SHA, an explicit version and the CI run ID. Use a new version with three decimal components in the range 0–65535. Check the latest run attempt for all required macOS, Windows and UI jobs. If GitHub failed to allocate a runner, record the run ID and job, then rerun all CI jobs on the same SHA so the latest attempt includes the complete check set. Investigate a test failure before retrying.

The workflow reserves a draft before building. The compile job runs with read-only repository access and no signing environment. It uploads the executable with a receipt for the approved SHA, target triple and SHA-256. A clean signing runner checks that receipt, regenerates the same configuration and uses the locked Tauri CLI to bundle the existing executable. A third runner verifies the signed packages before uploading them to the draft. Candidate promotion checks the original receipts, asset IDs and digests again against the published release response before probing the public downloads.

The unsigned and signed intermediate artifacts expire after seven days. Restrict artifact access to authorized repository users. Use the draft and the sealed receipts for qualification.

The candidate contains a Developer ID signed universal DMG, a signed macOS updater archive and a timestamped Authenticode signed Windows x64 installer. Windows delivery defaults to `manual`. Selecting `updater` also signs the final NSIS setup bytes with the version-bound Tauri key and includes them in the updater manifest. Linux packages remain Actions artifacts. A failed or interrupted candidate keeps its draft for investigation. Make corrections in a new candidate with a fresh version. Preserve the build run and its native receipt digests through the pilot.

Configure the `desktop-production` GitHub Environment to allow deployments only from protected main, require an independent reviewer, prevent self-review and restrict bypass. Protect release tags and workflow changes. The authorization check requires a host-recorded review, administrator dispatch, protected ref and successful CI at the specified SHA. If the built-in read token lacks access to environment protection rules or collaborator permissions, provision a read-only `RELEASE_AUDIT_TOKEN` for those endpoints. Keep the signing secrets exclusively in the protected environment.

| Environment setting | Purpose |
| --- | --- |
| Variable `TAURI_UPDATER_PUBLIC_KEY` | Contents of the Tauri updater public key file |
| Variable `REVIEWED_UPDATER_SHA256` | Lowercase SHA-256 of the base64-decoded public key file, independently verified by the release reviewer |
| Secrets `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Sign macOS updater archives and updater-enabled Windows installers |
| Secrets `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY` | Base64 Developer ID Application P12, export password and signing identity |
| Secrets `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | Apple notarization account, app-specific password and team |
| Secrets `WINDOWS_CERTIFICATE`, `WINDOWS_CERTIFICATE_PASSWORD` | Base64 code-signing PFX and export password |
| Variables `WINDOWS_CERTIFICATE_THUMBPRINT`, `WINDOWS_TIMESTAMP_URL` | Expected signing identity and trusted HTTPS timestamp service |

Before enabling production, have a reviewer calculate the fingerprint from the approved offline public key. Record it in the protected environment separately from the public key. A missing or mismatched value blocks authorization. During rotation, first ship a transition build using the previous signing identity, verify updates from each supported installed version, then review and update the key and fingerprint together. Regenerate candidate receipts after any rotation.

### Qualify and promote the same bytes

Run clean install, profile-preserving upgrade and uninstall/reinstall checks for each target. For every updater-enabled target, use a controlled HTTPS pilot feed with eligible clients N and P pointing to the exact archived bytes of B. Record each client version, SHA, artifact hash, endpoint, signing key ID and outcome. For Windows, test relaunch, interruption and repair using the candidate NSIS in its standard installation directory. Attach the diagnostic binary D hash and source SHA separately when a bundled claim uses dev-hooks. Production package hashes always identify B. Keep credentials, personal identifiers and raw logs out of release assets. [Physical release gates](../../docs/gerbang/README.md)

Keep the reviewed `qa.json` in the private QA records. Set the protected environment secret `QA_RECEIPT_B64` to the single-line base64 encoding of those exact file bytes. Provide short evidence references to fit within the GitHub secret size limit. Only the receipt digest enters the promotion artifact. Signed installers and archives stay in the reserved draft until publication. Its top-level fields are `sha`, `version`, `candidate_run` (string), `files`, `targets` and `native_drag`. The verifier rejects repeated JSON keys at any level. Under `files`, map every installer, updater archive, native receipt and `latest.json` filename to its lowercase SHA-256. Under `targets.darwin` and `targets.windows`, use each applicable gate name below. Each entry contains `"result": "pass"` and `"evidence"` with a reference to the exact passing record. The release owner reviews the referenced records and the frozen target scope.

| Targets | Required QA records |
| --- | --- |
| Both | `clean_install`, `upgrade`, `uninstall_reinstall`, `no_hooks`, `native_signature`, `accessibility`, `bundled_claims`, `dependency_review` |
| macOS and updater-enabled Windows | `pilot_n_to_b`, `pilot_p_to_b`, `relaunch` |
| Updater-enabled Windows | `interruption`, `repair` |

For [Q-10(b)](../../docs/gerbang/GF-DRAG.md#pass-criteria), include one reviewed physical results sheet in `native_drag`. Set `direction` to its `X-DRAG-<source>-<target>` identifier and `route` to `lan`, `tailscale` or `ble`. Use two different operating systems from `macos`, `windows` and `linux` (X11). Set `result` to `pass` only after all steps meet their criteria. Set `evidence` to the private record reference for this candidate. Verify both device builds, file hashes, consent, cancellation and recovery in the referenced sheet. A two-step copy or a probe run cannot qualify.

The promotion check requires `drag_native` implementation entries for both systems on that route in the candidate's [capability matrix](../support-matrix.json). It checks the record and the code status. The reviewer verifies the underlying physical evidence. One passing direction satisfies Q-10(b) while full [matrix support](../../docs/gerbang/GF-DRAG.md#matrix-cells-covered) requires additional tests. With the gesture still unimplemented, candidate builds and private checks can proceed but promotion remains blocked.

The dependency reviewer records Rust and frontend advisory triage, pinned action revisions and the integrity-locked packaging CLI against the candidate SHA. Assign any actionable advisory to a named maintainer before approval. Keep the evidence outside the frozen source commit.

Dispatch `promote` with that candidate's SHA, version, original successful candidate run ID, latest successful CI run ID and SHA-256 of the reviewed QA receipt. Leave the candidate-only `windows_delivery` input at its default for promotion. The environment reviewer checks the dispatch inputs. Promotion reads Windows delivery from the original candidate receipt, matches the draft bytes against the original native receipt digests, verifies each updater signature, and checks release asset IDs and digests immediately before changing visibility. A newer stable version keeps its latest designation. Inspect the public download checks and the `promotion-receipt` run artifact after publication. A failed public download probe requires an operator to investigate the published release immediately.

Keep encrypted offline backups of signing keys under release-owner control. On suspected compromise, suspend production dispatches, revoke the affected signing credentials and timestamped access tokens as applicable, and review existing releases and audit records. Distribute a replacement updater trust root through a verified manual installer or an explicitly tested transition from a still-trusted client. Recheck N→B and P→B with the replacement credentials before resuming promotion.

## macOS bundles

Build a local macOS bundle with `build-macos-app.sh` and ad-hoc or development-identity signing. Follow GF-DIST for Developer ID release checks.

For production builds, the Tauri CLI reads the same `APPLE_*` variables and signs and notarizes the `.app` itself. Leave those variables set during bundling and skip `sign-notarize.sh` on an app Tauri already notarized. `sign-notarize.sh` handles `.app` bundles. Sign, notarize, and staple a separately produced `.dmg` using `codesign`, `notarytool submit`, and `stapler staple` on the disk image.

Build distribution binaries without `dev-hooks`.

```sh
cargo build --release --locked --manifest-path desktop/Cargo.toml   # Creates desktop/target/release/tetituts-desktop
bash desktop/packaging/tests/test-dist.sh desktop/target/release/tetituts-desktop
```

GF-DIST step 0 uses `--release`. With no arguments, `test-dist.sh` checks the debug binary at `desktop/target/debug/tetituts-desktop`.

## Developer ID signing and notarization with sign-notarize.sh

```sh
desktop/packaging/sign-notarize.sh <Tetituts.app> [--entitlements <plist>] [--dry-run]
```

The script runs `codesign --options runtime --timestamp` using `desktop/packaging/entitlements.plist` if present, creates a ZIP with `ditto`, submits it with `xcrun notarytool submit --wait`, staples and validates the result with `xcrun stapler`, and runs `codesign --verify --deep --strict` and `spctl -a -vv`. It requires notarization status `Accepted` because `notarytool` may exit 0 even when a submission is rejected. Credentials come from the environment and use the same names as the Tauri CLI. The script reports any missing variable and exits 1 before running `codesign` or `xcrun`. Invalid arguments exit 2. `--dry-run` prints commands with passwords masked as `***` without running them.

Before signing, including for a dry run, the script rejects bundles containing `*selftest*` files or executables whose `strings` output matches `desktop/packaging/hook-markers.txt`, the same list that `test-dist.sh` uses. It exits 1 without signing or notarizing. It also rejects a bundle if `strings` fails (for example with inactive Xcode Command Line Tools or an unaccepted license), its output lacks the `/index.html` asset key, or `Contents/MacOS/` has no executable.

| Variable | Purpose |
|---|---|
| `APPLE_SIGNING_IDENTITY` | Required. For example, `Developer ID Application: Name (TEAMID)` or a SHA-1. |
| `APPLE_API_KEY`, `APPLE_API_ISSUER`, `APPLE_API_KEY_PATH` | Recommended App Store Connect API key option. It keeps secrets off the command line. Setting any of these variables selects this option and requires all three. |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | Apple ID option using an app-specific password. This script sends it to `notarytool` with `--password`, which exposes it in the process list during notarization. On a shared machine, use the API key option, or use `xcrun notarytool store-credentials` and `--keychain-profile` outside this script to keep credentials in Keychain. |

**H-DIST is a pending manual step.** Production signing requires Apple Developer Program access, a Developer ID Application signing identity in Keychain, and credentials for notarization, which can use an API key. Build the distribution bundle and inspect the commands with `sign-notarize.sh --dry-run`. Run the script with the configured variables, then continue with [GF-DIST.2](../../docs/gerbang/GF-DIST.md). For a rejected submission, save the full notarization log with `xcrun notarytool log <id>`.

## Verify distribution binaries and bundles with test-dist.sh

```sh
bash desktop/packaging/tests/test-dist.sh [binary]           # Defaults to desktop/target/debug/tetituts-desktop
TETITUTS_DEVHOOKS_BIN=<dev-hooks-binary> bash desktop/packaging/tests/test-dist.sh
```

The check verifies GF-DIST.4/.5 and X-DIST-NOHOOKS.

- **a.** `--self-test input` and `--self-test ui` exit with code 2, report that the command requires a build with the `dev-hooks` feature, and leave stdout empty without starting a self-test.
- **b.** The release build ignores K-9 variables (`TETITUTS_SINK=record`, `TETITUTS_RECORD_PATH`, `TETITUTS_SOURCE=script`, `TETITUTS_SCRIPT_PATH`, and `TETITUTS_LATENCY_LOG`). It creates no recording, log, report, or `dev-hooks-active.json`. Temporary `HOME` and `TMPDIR` values and the profile `wsdist<pid>` protect the default profile and its keyring account if an app ignores `--self-test`. A temporary home does not isolate WebKit (`~/Library/WebKit/<binary-name>` and `~/Library/Caches/<binary-name>`), Keychain, or TCC. The test avoids a GUI launch, which would require a display session and write `device-identity-v1/<profile>` to the actual login keyring. It checks `strings` for every entry in `desktop/packaging/hook-markers.txt`, including `dev_fixtures`, `selftest_ui_report`, `dev-hooks-active.json`, `dev-selftest`, `tetituts-selftest`, `selftest.(html|js)`, and `TETITUTS_*` test hooks such as `_SINK`, `_SOURCE`, `_RECORD_PATH`, `_RECORD_DETAIL`, `_SCRIPT_PATH`, `_LATENCY_LOG`, `_REQUIRE_TCC`, `_CLIPBOARD`, `_CLIPBOARD_SEED`, and `_CAPTURE_MAX_SECS`. The absence of the compiled hooks prevents the binary from using those variables. Full GF-DIST.5 still requires a manual launch with K-9 variables on a clean machine using the installed artifact.
- **c.** `selftest.html` and `selftest.js` are absent. In builds without `dev-hooks`, `build.rs` copies `ui/` without `selftest.*`.
- **d.** Bundles built by `build-macos-app.sh` contain no `*selftest*` files or hook names in the binary and pass `codesign --verify --deep --strict`.

If `TETITUTS_DEVHOOKS_BIN` is set, the same checks must reject that binary as a control. Without it, the control is skipped. The control never executes a binary containing hooks because its `--self-test` can inject input or open a real WebKit window. The `strings` output must match every hook marker except `dev-selftest`, which only appears in debug builds. When `strings` fails or `/index.html` is absent, the test rejects the binary before execution. The broken-`strings` control uses stubs that exit 1 or return no output, plus a fake binary, to exercise both `check_binary` and `check_bundle`.

[`build.rs`](../build.rs) writes command permissions and capabilities to Cargo’s `OUT_DIR` for each build. Older builds may have left files under `desktop/permissions/autogenerated/`. The current build reads permissions from `OUT_DIR/profile-commands.toml`. Use an existing `dev-hooks` binary for the control or build it in a separate target directory to avoid replacing the distribution binary.

## Linux tray library dependency

Tetituts checks for a tray host and AppIndicator before creating the tray icon. If either is missing, the app opens without a tray and closing the last window exits. The pinned Tauri CLI adds WebKitGTK, GTK and `libayatana-appindicator3-1` to Debian packages. The Linux packaging test checks that each dependency appears once. The release workflow also includes AppIndicator and its copyright file in the AppImage. Test tray visibility and reopening on each physical desktop in GF-DIST.3.

## Preserve data during upgrades

Upgrading from version N to N+1 preserves pairing when the data location and keyring account stay the same. Keep the regular bundle identifier `local.tetituts.desktop` stable in `desktop/tauri.conf.json` and `build-macos-app.sh`. The app uses the running bundle identifier as the credential service and derives each account from the profile name.

By default the test workflow uses `local.tetituts.desktop.qa`, product name `Tetituts-QA`, and executable `tetituts-qa` (`tetituts-qa.exe` on Windows). The separate product name keeps the Windows installation directory, Debian package and macOS app bundle distinct. The Linux smoke test also checks the QA login item, retry button and error description in an isolated AT-SPI session. [Manual alpha installers](#desktop-pre-release-mirror) use the regular product and executable names and update the existing installation.

Release builds embed the native IPC module directly. The test transport, fixture module and UI self-test are excluded. The desktop asset test checks the embedded module bytes before packaging.

The test workflow uses a separate credential service. A test profile must never fall back to the main app’s credential, even if their profile names match. A previously paired test profile without its own credential requires [recovery or a fresh test profile](../../docs/troubleshooting.md#change-builds-or-recover-from-an-upgrade). The Linux package smoke test checks the profile directory and the presence of a matching credential on the temporary Secret Service bus without reading secret bytes.

| Item | Location | Source |
|---|---|---|
| Default profile configuration | `app_config_dir()` resolves to `~/Library/Application Support/local.tetituts.desktop/` on macOS and the platform's Tauri equivalent on other operating systems. It contains `peers.json`, `settings.json`, and `layout.json`, plus recovery copies such as `*.corrupt`, `*.corrupt.1`, `layout.before-recovery.json` and `layout.v1.bak`. | `desktop/src/store.rs` (`PEERS`, `SETTINGS`, `LAYOUT`), `runtime.rs` |
| Named profile | `<app_config_dir>/profiles/<profile>/` | `Profile::subdir` in `desktop/src/profile.rs` |
| Device private key | OS keyring service `local.tetituts.desktop`, account `device-identity-v1` for the default profile or `device-identity-v1/<profile>` for a named profile. | `runtime.rs` (`app.config().identifier`), `store.rs` (`keyring_identity`), `profile.rs` (`KEYRING_ACCOUNT`, `keyring_account`) |
| Receive folder | `Downloads` by default or `Downloads/Tetituts-<profile>`. Users can change the location in `settings.json`. | `Profile::dirs` |
| Cache | `app_cache_dir()`. The cache can be removed. | `runtime.rs` |

Installers and uninstallers should operate on the app and preserve configuration directories and keyring entries. MacOS Accessibility, Input Monitoring, and Local Network permissions follow the bundle identifier and designated requirement. If the signing identity changes from N to N+1, macOS requests permission again and may prompt once for Keychain access. GF-DIST.7–.8 describe the tests. Verification across two installed releases still needs signed H-DIST artifacts.

## C-4 manual test — Reopen after a startup failure (K-10/T-30)

In `desktop/src/runtime.rs`, `start` calls `app.manage(rt)` after `Bridge::spawn` succeeds. `RunEvent::Reopen` in `main.rs` shows the window only when Tauri manages `Rt`. If `fail_start` displays a fatal dialog, clicking the Dock icon should leave the main window closed. Code inspection establishes the expected behavior. This check still requires a GUI session and debugger.

1. Build a debug binary without `dev-hooks` with `cargo build --locked --manifest-path desktop/Cargo.toml`.
2. Package it with the stable development signing identity and launch under a debugger. For example, run `lldb desktop/target/debug/tetituts-desktop -- --profile c4`. Use the `c4` profile for this test only and remove its `device-identity-v1/c4` keyring entry afterward.
3. In LLDB, run `breakpoint set --name 'tetituts_desktop::runtime::start'` and then `run`. After the breakpoint hits, continue to the bridge `.spawn()` call with `breakpoint set --file runtime.rs --line <line-of-spawn>`. Make `Bridge::spawn` return `Err` using `thread return` in its frame or by editing the result register with `expr` so the `map_err` for the event bridge thread runs. If necessary, temporarily change `Bridge::spawn` to return `Err` on a working branch and leave that change uncommitted.
4. Run `continue` and check that `fail_start` opens the fatal **Tetituts** dialog.
5. While that dialog remains open, click the Tetituts Dock icon.
6. The fatal dialog should remain the only window. Closing it should end the process with exit code 1. Check `process status` in LLDB, or run the temporary failure build without the debugger and use `echo $?`.
7. Run the control without forcing a failure. Close the main window so it is hidden. Clicking the Dock icon should show it again.

Record the result, version, and date in GF-DIST or on the project board.
