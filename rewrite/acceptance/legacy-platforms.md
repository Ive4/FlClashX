# FlClashX 0.9.5 acceptance baseline

The source baseline is `1f808e07816c6f2a0a3267170bdb484a9d25f3ea` (`0.9.5+2026112901`). That Git tree records mihomo `85f7521025906584e60bbfefa1317787457f48ed`. A shallow fetch of the exact object from MetaCubeX/mihomo into an isolated Git store succeeded. The baseline tree vendors parts of meow-rs 0.28.0 at upstream revision `80816302e7ad8f868fdf1619a11bf3c8121696dd`, with the registry and vendor sources resolved by the pinned Cargo lockfile. The rewrite fork commit is still pending. [Legacy fixtures](legacy-fixtures.json) · [Rust Core provenance](../../core/rust/README.md)

## Behavior evidence

The compatibility rows identify synthetic fixtures embedded in the pinned tests. Their SHA-256 values cover the original Git blobs, so working-copy line endings do not affect verification. `expected` summarizes the assertions or source paths and `observed` is unset pending matching archived outputs. The portable fixtures under `rewrite/fixtures/v1/` are owned by I0.2. Add a `portable-fixture` entry with the Git blob's SHA-256 once its bytes are available. [Compatibility rows](compatibility.json)

Historical GitHub Actions run `46347817193` reports a failed build at the pinned commit and zero available artifacts. The Core test steps succeeded on the Ubuntu, Windows x64 and both macOS package runners. The overall Go job later failed at Helper validation. The Dart step ran analysis successfully, then skipped its test suite after changelog verification failed. The Android JVM test job passed, including the fake-host suite used to characterize VPN permission handling. The Windows x64 and both macOS package jobs failed at package validation. The Linux debug build succeeded. The tag-only build and upload jobs were skipped. These are job-level results. Per-case outputs and exact target OS versions are still needed to populate the corresponding observations. [Historical build run](https://github.com/Ive4/FlClashX/actions/runs/46347817193) · [Workflow](../../.github/workflows/build.yaml)

The planned historical Core comparison uses `go test -tags=with_gvisor -run "TestProfileFusion|TestLocalHTTPProxies" ./...` from `core/`. Local execution of this command and of the legacy Flutter suites that invoke native Go hooks is pending. The focused tests cover profile refresh failure, desktop app-rule projection, node selection, settings migration, SQLite migration, XZ decoding, tar.xz staging, and TV phone transfer. App routing assertions that use synthetic ingress or loopback sockets and the Android fake permission test cover those conditions only. [Core fusion](../../core/profile_fusion_test.go) · [SQLite migration](../../test/database/migration_v1_to_v2_test.dart) · [Backup restore](../../test/common/backup_task_test.dart) · [Android permission](../../android/tests/app/ServiceStateMachineTest.kt)

A local cross-check decoded the pinned test's embedded XZ bytes with Python's standard-library decoder and confirmed that the damaged input was rejected. The compatibility row records this as `local-environment` evidence. The Rust backup contract test was blocked before execution by missing NASM and libclang on the Windows development host.

## Historical platform coverage

| Platform | Baseline source evidence |
| --- | --- |
| Windows | README lists Windows 10 and later with x64 and ARM64 installers and portable archives. The stable workflow packages EXEs for both architectures and the branch workflow adds an x64 ZIP. |
| macOS | README lists macOS 12 and later. The stable and branch workflows assemble Intel and Apple Silicon DMGs. |
| Android | The stable workflow verifies split APKs for `arm64-v8a`, `armeabi-v7a`, and `x86_64`. The app ID is `com.follow.clash` for release and `com.follow.clash.dev` for the side-by-side test path. |
| iOS | The baseline workflows contain no iOS packaging job. The arm64 IPA row starts with the planned rewrite candidate. |
| Linux | The upstream tag workflow builds x64 on Ubuntu 22.04 and ARM64 on Ubuntu 24.04 Arm, stages `dist/`, and collects the packages in the release upload job. The packaging script declares DEB, AppImage and RPM. README covers Ayatana tray support. Helper availability depends on systemd and the package type. |
| HarmonyOS | The legacy local Windows build targets ARM64 HarmonyOS 7 / API 26. The bundle ID is `com.follow.fl_clash`. The signed package is `entry-default-signed.hap`. The README reports a historical device install and browser VPN check. That report lacks a receipt tied to this baseline. |
| Android TV | The same Android app and split APKs register `LEANBACK_LAUNCHER` and TV assets. Release names follow `FlClashX-<version>-android-<abi>.apk`. The TV-only **Send from phone** action requests local-network permission, displays a temporary QR address, accepts one valid link, and asks the viewer to confirm import on the television. The source and loopback cases document the flow. Scanner, remote focus, and installation evidence are pending on a TV. |

[README platform guidance](../../README_zh_CN.md) · [Stable artifact workflow](../../.github/workflows/flclashx-stable.yaml) · [Package targets](../../setup.dart) · [Linux Helper detection](../../lib/common/system.dart) · [HarmonyOS build](../../ohos/README.md) · [HarmonyOS bundle ID](../../ohos/AppScope/app.json5) · [TV declaration](../../android/app/src/main/AndroidManifest.xml) · [TV import UI](../../lib/views/profiles/add.dart) · [Transfer cases](../../test/common/link_receiver_test.dart)

## Signed candidate matrix

[Candidate rows](platforms.json) cover Windows EXE and ZIP, macOS DMG, iOS IPA, and Android APK per architecture. Linux, HarmonyOS and TV are historical comparison targets. Each row starts blocked because the corresponding signed rewrite package and target run are pending. OS and WebView version fields remain unset until the packaged app is observed on that target. The Windows x64 development environment record is an observation about the Node verifier.

When testing a signed package on the minimum candidate OS, record the actual OS build, architecture, WebView engine and version, package SHA-256, app and Rust fork commits, and a sanitized run receipt. Exercise the production CSS bundle, navigation and input focus, and measure the bottom navigation in CSS pixels with the device safe area recorded. For a portable ZIP, verify the signed executable and launch it from the extracted artifact. Store screenshots and input results with the receipt. If the shipped WebView falls below the selected CSS build's support floor, exercise the compatible CSS build on that same device and record its bundle version and results. The Tailwind 4 framework lists Chromium 111 and Safari 16.4 equivalents as reference floors for the applicable engines. [Tauri WebView versions](https://v2.tauri.app/reference/webview-versions/) · [Tailwind browser compatibility](https://tailwindcss.com/docs/compatibility)

## Verifying acceptance records

Run `node rewrite/tools/verify-evidence.mjs` from the repository root. It verifies source and receipt bytes and prints the number of passing rows. The command can succeed while rows remain pending or blocked. The verifier tests run with `node --test rewrite/tools/verify-evidence.test.mjs`.

- `source-inspection` records a pinned source assertion or declaration. `fake` records simulated effects. `loopback` records a local link or socket exercise. `local-environment` records the developer host and tools.
- `executed-baseline` for a passing compatibility row requires both legacy SHAs, the fixture SHA-256, the executed host platform/architecture/version, the command, and exit code zero. Record the measured output in `observed` using the same structure as `expected`.
- `real-signed-install` for a passing platform row requires the matching platform, architecture, OS version, WebView and package kind. Record the app commit, the pinned rewrite fork commit, package SHA-256, and signed installation, CSS, input, and bottom navigation measurements for that artifact.
- Passing proofs provide `record` as the repository-relative path under `rewrite/acceptance/` to the archived sanitized receipt and `recordSha256` as its Git blob's SHA-256. Stage new archives and portable fixtures before using the CLI so it can verify their repository bytes. Review the archived receipt and its supporting output for provenance.
