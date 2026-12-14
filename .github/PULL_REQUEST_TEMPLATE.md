## Summary

Describe the behavior this pull request changes and why.

## Related issue

- Closes # (if applicable)

## Platforms and routes verified

Check what was tested and note whether verification used physical devices, a VM, or simulated peers/CI:

- [ ] macOS
- [ ] Windows x64
- [ ] Linux (X11)
- [ ] Linux (Wayland)
- Routes: <!-- e.g. LAN, Tailscale direct/relay, Bluetooth LE, loopback/simulated -->

## Verification checklist

- [ ] `cargo fmt --check` passes across touched crates
- [ ] Relevant `cargo test --locked` and `node --test` suites pass (paste commands and summary below)
- [ ] `cargo clippy --locked --all-targets -- -D warnings` passes with no warnings
- [ ] Updated documentation, contracts (`docs/kontrak/`), or `desktop/support-matrix.json` if behavior or capabilities changed
- [ ] Attachments and logs contain no credentials, pairing codes, private keys, personal addresses, clipboard contents, or typed text

### Commands run

```sh
# Paste verification commands and results here
```
