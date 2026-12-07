# Desktop candidate packages

The manual `rewrite-desktop.yml` workflow builds a Windows x64 portable ZIP and macOS DMGs for Apple silicon and Intel. The Windows artifact includes the package manifest and filtered kernel process trace. The workflow uses read-only repository access.

## Reproduce Windows x64

Use a clean checkout of the candidate commit on Windows x64, PowerShell 7.4 or later, and an account permitted to start a kernel ETW session. Install Node 26.8.1, npm 12.2.0, Rust MSVC 1.100.0, Visual Studio C++ x64 tools with the Windows SDK, 7-Zip, LLVM with libclang, Ninja, CMake, NASM, Python and Git. Put their commands on PATH. The entry point loads the Visual Studio developer environment and detects bundled CMake and Ninja. Set `LIBCLANG_PATH` if LLVM is outside its default Program Files location. The Windows runner's installed software is listed in the [official image inventory](https://github.com/actions/runner-images/blob/main/images/windows/Windows2025-Readme.md).

From the repository root, choose a fresh output directory outside the checkout.

```powershell
pwsh -NoProfile -File rewrite/scripts/package-windows.ps1 -OutputDirectory ../candidate-windows-x64
```

The build installs the locked npm dependencies, tests the package verifier and stages the pinned meow-rs Core. CI also runs the locked Rust workspace tests. Set `CARGO_TARGET_DIR` to reuse a dedicated Cargo cache.

Extract the ZIP and launch `flclash-tauri.exe` with `FlClashCore.exe` in the same directory. The verifier checks the archive entry list, the x64 PE architecture, both executable digests and the Core's Visual C++ runtime imports. The manifest records the app and Core revisions, the ZIP hash and executable hashes, signature status, trace digest, process count and ETW logfile counters for lost events and buffers. Actions also records the run ID and attempt. The ETW trace covers the build process and descendants by process sequence number regardless of event delivery order. A missing compiler driver or archive verifier in the trace, unavailable loss counters, lost buffers or events, or observed Go or gomobile invocation fails the build. The retained trace contains executable basenames and process IDs. The raw machine-wide ETL is temporary.

## Assemble the Windows ARM64 portable ZIP

Use the unsigned ARM64 host built from the candidate checkout and the matching pinned Core, with Node, 7-Zip and `dumpbin.exe` on PATH. The assembler also supports x64 and is called by the traced x64 build.

```powershell
pwsh -NoProfile -File rewrite/scripts/assemble-windows-candidate.ps1 `
  -Target aarch64-pc-windows-msvc -HostExecutable $hostExe -CoreExecutable $coreExe `
  -OutputDirectory ../candidate-windows-arm64
```

The assembly manifest records the target and the executable and ZIP hashes.

## Sign the Windows portable executables

Run the assembler with the original unsigned host and Core from the candidate build. The signing identity must be available in the build account's `CurrentUser\\My` certificate store and the timestamp URL must be an RFC 3161 endpoint.

```powershell
pwsh -NoProfile -File rewrite/scripts/assemble-windows-candidate.ps1 `
  -Target x86_64-pc-windows-msvc -HostExecutable $hostExe -CoreExecutable $coreExe `
  -PublisherThumbprint $publisherThumbprint -TimestampServer $timestampServer `
  -SignTool $signToolExe -OutputDirectory ../candidate-windows-x64-signed
```

The assembler signs staged copies of the host and Core with the same publisher identity. SignTool verifies both executables before they enter the ZIP. The manifest records the publisher and the hashes of the unsigned inputs, signed executables and ZIP.

## Package macOS

On an Apple silicon or Intel Mac with Xcode and the Rust and npm versions pinned in `rewrite/`, run from the repository root.

```sh
npm --prefix rewrite ci
bash rewrite/scripts/package-macos.sh ../candidate-macos
```

The DMG carries `FlClashX.app` with the matching Core under `Contents/MacOS`. The packager mounts the image read-only and checks the app identity, executable architectures and code signatures. The QA build uses ad hoc signing. Set `APPLE_SIGNING_IDENTITY` and the Tauri notarization environment for a Developer ID build, then complete the signed acceptance below. The rewrite's macOS TUN service and privileged Core launch still need host integration.

## Target evidence

| Target | Candidate coverage | Evidence required for stable cutover |
| --- | --- | --- |
| Windows x64 | Portable ZIP, static archive inspection and traced build | Portable acceptance on supported Windows versions |
| Windows ARM64 | Cross-built portable ZIP with verified ARM64 payloads | Native build and portable acceptance on ARM64 |
| macOS Intel | Blocked pending a native DMG build and trace on `macos-15-intel` | Intel slices, notarized DMG and installation on Intel |
| macOS Apple silicon | Blocked pending a native DMG build and trace on `macos-15` | arm64 slices, notarized DMG and installation on Apple silicon |

Signing requires release-owner credentials. The unsigned workflow consumes none.

- **Windows.** Provide the publisher's trusted code-signing certificate with the Code Signing EKU, access to its corresponding private key through the authorized provider or signing service, the intended certificate identity, Windows SDK SignTool and an RFC 3161 timestamp URL. Verify the expected publisher, trusted chain and timestamp for the signed executables with `signtool verify /pa /all /v`. Compare the extracted files to the signed manifest. [Microsoft SignTool](https://learn.microsoft.com/en-us/windows/win32/seccrypto/signtool)
- **macOS.** Provide a Developer ID Application certificate and its private key in the signing keychain, the issuing chain, and notarization credentials for the same Apple Developer team (App Store Connect API key or an Apple ID, team ID and app-specific password through a keychain profile). Sign the sidecar and app inside out with hardened runtime, approved entitlements and secure timestamps. Sign the DMG, submit it with `xcrun notarytool submit --wait`, record the accepted submission ID, staple and validate the ticket. Verify the app using `codesign --verify --deep --strict` and Gatekeeper, then install the signed DMG on each architecture. [Apple notarization guidance](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution)

Stable Flutter packaging continues while these gates are open. A signed platform run must attach clean install, upgrade, cancellation and rollback with prior profile and network-state checks, uninstall, permission denial, system proxy and DNS restoration, routed TUN, suspend/resume, tray reconnection and backup restore evidence. Each receipt must name the exact package hash, OS, architecture and WebView version. Archive verification alone covers neither runtime transports nor privileged Helper behavior.

## Windows privileged TUN acceptance

The portable ZIP supports local proxy connections. The separate privileged TUN acceptance procedure uses a signed installation under Program Files.

Build the Windows TUN helper in the MSVC x64 developer environment with `pwsh -NoProfile -File rewrite/scripts/build-windows-takeover-helper.ps1 -OutputDirectory ../candidate-windows-tun-helper`. It links the C runtime statically and checks the binary's imports before staging it for signing. The service validates `flclash-helper.exe`, `flclash-tauri.exe`, and `FlClashCore.exe` under the protected Program Files `FlClashX` directory. Its install command requires the three signed file digests and verifies the requesting host process before it registers the service. Signed TUN acceptance also requires the desktop host to request authorization and launch the TUN Core for its own session.

Place the same `wintun.dll` used to build `FlClashCore.exe` beside it in the protected installation directory. The bound Core compares every byte against its embedded driver and holds a read-only handle that denies writes and deletion until exit. It uses the verified absolute path and restricts the default search for DLL dependencies to System32. Record the installed driver's SHA-256 with the signed candidate evidence. [Windows DLL search rules](https://learn.microsoft.com/en-us/windows/win32/api/LibLoaderAPI/nf-libloaderapi-setdefaultdlldirectories)

Run the TUN packager from the Windows x64 MSVC developer environment. Supply the host, Core and Helper signed by the specified publisher with RFC 3161 timestamps, and the Wintun driver from the Core build.

```powershell
pwsh -NoProfile -File rewrite/scripts/package-windows-takeover.ps1 `
  -HostExecutable $hostExe -CoreExecutable $coreExe -HelperExecutable $helperExe -WintunDll $wintunDll `
  -PublisherThumbprint $publisherThumbprint -TimestampServer $timestampServer `
  -SignTool $signToolExe -OutputDirectory ../candidate-windows-x64-tun-signed
```

The packager signs the setup executable and uninstaller while preserving the four pinned payloads. It verifies the setup signature and timestamp, validates the Core and Helper runtime imports, and compares the four file hashes against the NSIS archive. The final installer hash and publisher are recorded in `takeover-package-manifest.json`. During installed acceptance, verify the signature and timestamp of the uninstaller under `%ProgramFiles%\FlClashX`. The packager also supports staging a setup with verified payloads for external signing by passing `-PublisherThumbprint` alone. Use `-UnsignedQa` for isolated unsigned tests.

For the ARM64 per-machine package, prepare the MSVC ARM64 tools, Windows SDK, and LLVM required by the ARM64 build. Use the ARM64 host and pinned Core, then pass `-Target aarch64-pc-windows-msvc` to both the Helper builder and the takeover packager. The archive verifier requires ARM64 machine headers for all four payloads and the same Wintun bytes embedded in the Core. The ARM64 installer checks the native processor architecture before making installation changes.

On first enabling TUN in settings, the host verifies the protected package and requests elevation to register the Helper if needed. It saves the setting after the Helper answers its authenticated probe. Include approval, cancellation and retry from a normal desktop session in acceptance.

For unattended removal of the TUN package, invoke the installed `QuietUninstallString` from the machine uninstall registration. Verify that it reports a nonzero exit code and leaves the installation intact while the application is open. After a normal application exit, run the same entry and verify that it returns zero, removes the Helper and installation, and preserves the profile. Launching `uninstall.exe` with `/S` can return the status of starting the NSIS worker before removal finishes.

When connecting with TUN, the host verifies the running Helper before requesting elevation for the packaged Core. The Helper confirms the resulting process image, user and elevated token before the host initializes the Core. The host retains the process handle and disconnects that Core's private pipe on stop. [Windows ShellExecuteEx](https://learn.microsoft.com/windows/win32/api/shellapi/nf-shellapi-shellexecuteexw) · [DisconnectNamedPipe](https://learn.microsoft.com/windows/win32/api/namedpipeapi/nf-namedpipeapi-disconnectnamedpipe)
