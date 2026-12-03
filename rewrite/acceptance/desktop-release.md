# Desktop candidate packages

The manual `rewrite-desktop.yml` workflow builds an unsigned Windows x64 candidate. The NSIS installer uses the current-user coexistence template. The portable ZIP contains `flclash-tauri.exe` and one `FlClashCore.exe`. Both packages must contain the same executable bytes. This workflow has read-only repository access and uploads the two packages, `package-manifest.json` and the filtered kernel process trace as one Actions artifact.

## Reproduce Windows x64

Use a clean checkout of the candidate commit on Windows x64, PowerShell 7.4 or later, and an account permitted to start a kernel ETW session. Install Node 26.8.1, npm 12.2.0, Rust MSVC 1.100.0, Visual Studio C++ x64 tools with the Windows SDK, 7-Zip with NSIS support, LLVM with libclang, Ninja, CMake, NASM, Python and Git. Put their commands on PATH. The entry point loads the Visual Studio developer environment and detects bundled CMake and Ninja. Set `LIBCLANG_PATH` if LLVM is outside its default Program Files location. Tauri supplies its NSIS bundler tools. The Windows runner's installed software is listed in the [official image inventory](https://github.com/actions/runner-images/blob/main/images/windows/Windows2025-Readme.md).

From the repository root, choose a fresh output directory outside the checkout.

```powershell
pwsh -NoProfile -File rewrite/scripts/package-windows.ps1 -OutputDirectory ../candidate-windows-x64
```

The build installs the locked npm dependencies, tests the package verifier and builds the host and sidecar using their Cargo locks. CI also runs the locked Rust workspace tests. Set `CARGO_TARGET_DIR` to reuse a dedicated Cargo cache. The build downloads the [official Wintun 0.14.1 archive](https://www.wintun.net/builds/wintun-0.14.1.zip), checks its SHA-256 and embeds its amd64 DLL. For a staged build, set `WINTUN_ARCHIVE` to a local copy of the same ZIP. The debug and release graphs, npm dependencies and NSIS tools must be available in their caches or downloadable.

The verifier checks each archive's complete entry list, the x64 PE architecture, both executable digests and the Core's Visual C++ runtime imports. The manifest records the checked-out app commit, the resolved fork commit from both lockfiles, package and portable hashes, executable hashes, unsigned status, trace digest, process count and ETW logfile counters for lost events and buffers. Actions also records the run ID and attempt. The ETW trace covers the build process and descendants by process sequence number regardless of event delivery order. A missing compiler driver or packager in the trace, unavailable loss counters, lost buffers or events, or observed Go or gomobile invocation fails the build. The retained trace contains executable basenames and process IDs. The raw machine-wide ETL is temporary.

## Assemble the Windows ARM64 installer and portable ZIP

Use the unsigned ARM64 host and Core built from the same checkout, with 7-Zip and `dumpbin.exe` on PATH and the locked npm dependencies installed in `rewrite/`. The assembler also supports x64 and is called by the traced x64 build.

```powershell
pwsh -NoProfile -File rewrite/scripts/assemble-windows-candidate.ps1 `
  -Target aarch64-pc-windows-msvc -HostExecutable $hostExe -CoreExecutable $coreExe `
  -OutputDirectory ../candidate-windows-arm64
```

The current-user installer and the portable ZIP carry the same host and Core bytes. The assembly manifest records the target and the binary and package hashes. It carries no build trace or checkout attestation. Use the per-machine package below for privileged TUN testing.

## Sign the Windows current-user installer and portable payloads

Run the assembler with the original unsigned host and Core from the candidate build. The signing identity must be available in the build account's `CurrentUser\\My` certificate store and the timestamp URL must be an RFC 3161 endpoint.

```powershell
pwsh -NoProfile -File rewrite/scripts/assemble-windows-candidate.ps1 `
  -Target x86_64-pc-windows-msvc -HostExecutable $hostExe -CoreExecutable $coreExe `
  -PublisherThumbprint $publisherThumbprint -TimestampServer $timestampServer `
  -SignTool $signToolExe -OutputDirectory ../candidate-windows-x64-signed
```

The assembler signs the staged Core. Tauri signs the host, NSIS installer and uninstaller with the same identity. The assembler extracts the signed host for the portable ZIP. SignTool verifies the installer and both payloads with a trusted chain and timestamp before the assembler compares the final archives. The manifest records the publisher and the hashes of the unsigned inputs, signed payloads and final packages. In installed acceptance, verify the uninstaller's signature and timestamp from its actual install location. Keep the original build trace alongside the signed assembly manifest to link the inputs to their build.

## Target evidence

| Target | Candidate coverage | Evidence required for stable cutover |
| --- | --- | --- |
| Windows x64 | Unsigned NSIS and portable ZIP, static archive inspection and traced build | Signed artifacts and installed native acceptance on supported Windows versions |
| Windows ARM64 | Cross-built current-user installer, per-machine TUN installer and portable ZIP with verified ARM64 payloads. Test-signed packages, including the embedded uninstallers, passed signature checks and both setup files rejected x64. | Native build and installation, signed installer and portable acceptance on ARM64 |
| macOS Intel | Blocked pending a native DMG build and trace on `macos-15-intel` | Intel slices, notarized DMG and installation on Intel |
| macOS Apple silicon | Blocked pending a native DMG build and trace on `macos-15` | arm64 slices, notarized DMG and installation on Apple silicon |

Signing requires release-owner credentials. The unsigned workflow consumes none.

- **Windows.** Provide the publisher's trusted code-signing certificate with the Code Signing EKU, access to its corresponding private key through the authorized provider or signing service, the intended certificate identity, Windows SDK SignTool and an RFC 3161 timestamp URL. Sign the Core and host before packaging, then sign the installer and rehash the final artifacts. Verify the expected publisher, trusted chain and timestamp for every signed executable with `signtool verify /pa /all /v`. Compare portable and installed bytes to the signed manifest. [Microsoft SignTool](https://learn.microsoft.com/en-us/windows/win32/seccrypto/signtool)
- **macOS.** Provide a Developer ID Application certificate and its private key in the signing keychain, the issuing chain, and notarization credentials for the same Apple Developer team (App Store Connect API key or an Apple ID, team ID and app-specific password through a keychain profile). Sign the sidecar and app inside out with hardened runtime, approved entitlements and secure timestamps. Sign the DMG, submit it with `xcrun notarytool submit --wait`, record the accepted submission ID, staple and validate the ticket. Verify the app using `codesign --verify --deep --strict` and Gatekeeper, then install the signed DMG on each architecture. [Apple notarization guidance](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution)

Stable Flutter packaging continues while these gates are open. A signed platform run must attach clean install, upgrade, cancellation and rollback with prior profile and network-state checks, uninstall, permission denial, system proxy and DNS restoration, routed TUN, suspend/resume, tray reconnection and backup restore evidence. Each receipt must name the exact package hash, OS, architecture and WebView version. Archive verification alone covers neither runtime transports nor privileged Helper behavior.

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

For the ARM64 per-machine package, prepare the MSVC ARM64 tools, Windows SDK, and LLVM required by the ARM64 build. Set `MEOW_WINTUN_DLL` to `wintun/bin/arm64/wintun.dll` from the verified Wintun archive when building the ARM64 Core. Build the host and Core for `aarch64-pc-windows-msvc`, then pass `-Target aarch64-pc-windows-msvc` to both the Helper builder and the takeover packager. The archive verifier requires ARM64 machine headers for all four payloads and the same Wintun bytes embedded in the Core. Both ARM64 installers check the native processor architecture before making installation changes. The traced `package-windows.ps1` workflow still targets x64.

On first enabling TUN in settings, the host verifies the protected package and requests elevation to register the Helper if needed. It saves the setting after the Helper answers its authenticated probe. Include approval, cancellation and retry from a normal desktop session in acceptance.

For unattended removal of the TUN package, invoke the installed `QuietUninstallString` from the machine uninstall registration. Verify that it reports a nonzero exit code and leaves the installation intact while the application is open. After a normal application exit, run the same entry and verify that it returns zero, removes the Helper and installation, and preserves the profile. Launching `uninstall.exe` with `/S` can return the status of starting the NSIS worker before removal finishes.

When connecting with TUN, the host verifies the running Helper before requesting elevation for the packaged Core. The Helper confirms the resulting process image, user and elevated token before the host initializes the Core. The host retains the process handle and disconnects that Core's private pipe on stop. [Windows ShellExecuteEx](https://learn.microsoft.com/windows/win32/api/shellapi/nf-shellapi-shellexecuteexw) · [DisconnectNamedPipe](https://learn.microsoft.com/windows/win32/api/namedpipeapi/nf-namedpipeapi-disconnectnamedpipe)
