# Tauri desktop host

The Tauri application owns one Rust Core process through DesktopHost. It reads
an initial local profile from `profile.yaml` in the Tauri app configuration
directory. Core writes runtime files to the separate `core` subdirectory.
Starting a session enables loopback listening. The Windows and macOS system
takeover adapters and subscription store have separate integration tasks.

## Build the desktop app

From `rewrite`, run:

```sh
npm run build:desktop
```

The build compiles `core/rust` with its committed lockfile and stages the
target-specific Core under `src-tauri/binaries/`. The release output contains
the Tauri executable and `FlClashCore` side by side. Installer packaging and
signing are tracked by the platform acceptance plan.
For development with the sidecar, run `node scripts/stage-core.mjs` before
`npm exec -- tauri dev --config src-tauri/tauri.core.conf.json`.

Launch with `--safe-mode` to open the window without loading the profile
or starting Core.

The Windows integration test uses the registered Tauri handlers, a MockRuntime
window, a temporary directory, and real loopback traffic through Core. Set
`FLCLASH_TEST_CORE` to the built Core and run
`cargo test --locked -p flclash-tauri --test app_flow -- --ignored`.
