# Tetituts

Tetituts shares a keyboard, mouse, clipboard and files between computers. The [Rust core](src/lib.rs) runs behind a [Tauri desktop app](desktop/) and [native adapters](platform/).

| Task | Start here |
| --- | --- |
| Plan, implement and verify one change | [Change workflow](CONTEXT.md) |
| Identify a type or follow a user action | [ICM system map](docs/map/AGENTS.md) |
| Find affected callers, boundaries and tests | [Change impact](docs/map/effects/CONTEXT.md) |
| Change a port, protocol, IPC payload or layout format | [Contract owners and change procedure](docs/kontrak/README.md) |
| Work on a desktop panel, wording, styles or help | [UI conventions](CONTRIBUTING.md#words-in-the-interface) |
| Build or test a crate or the UI | [Commands and prerequisites](CONTRIBUTING.md#build-and-test) |
| Assess platform support or record a device test | [Capability matrix](docs/matriks-kemampuan.md) and [hardware gates](docs/gerbang/README.md) |
| Package or distribute the app | [Packaging guide](desktop/packaging/README.md) and [workflows](.github/workflows/) |
| Update user or contributor documentation | [Documentation index](docs/README.md) and [contribution guide](CONTRIBUTING.md) |
| Maintain the system map | [Map workflow](docs/map/CONTEXT.md) |

Follow the route for the current task. Check the linked source before editing. The [security policy](SECURITY.md) covers private reports.
