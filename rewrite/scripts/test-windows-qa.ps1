#Requires -Version 7.4
[CmdletBinding()]
param(
    [ValidateSet('package', 'desktop-host', 'platform-windows', 'app-backend')]
    [string[]]$Suite = @('package', 'desktop-host', 'platform-windows', 'app-backend')
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if (!$IsWindows) { throw 'The Windows QA suites must run on Windows.' }

$toolchain = '1.100.0-x86_64-pc-windows-msvc'
$failed = @()
Push-Location (Join-Path $PSScriptRoot '../..')
try {
    foreach ($name in ($Suite | Select-Object -Unique)) {
        Write-Host "=== Windows QA: $name ==="
        try {
            switch ($name) {
                'package' {
                    & node --test rewrite/tools/verify-package.test.mjs rewrite/tools/verify-windows-s4.test.mjs
                }
                'desktop-host' {
                    & rustup run $toolchain cargo test --manifest-path rewrite/Cargo.toml --locked -p flclash-desktop-host
                }
                'platform-windows' {
                    & rustup run $toolchain cargo test --manifest-path rewrite/Cargo.toml --locked -p flclash-platform-windows --test power_notifications --test windows_takeover
                }
                'app-backend' {
                    & rustup run $toolchain cargo test --manifest-path rewrite/Cargo.toml --locked -p flclash-tauri --lib --test app_flow --test command_ipc --test runtime_events -- --test-threads=1
                }
            }
        } catch {
            $failed += $name
            Write-Warning $_.Exception.Message
        }
    }
} finally {
    Pop-Location
}
if ($failed.Count) {
    throw ('Windows QA suites failed: ' + ($failed -join ', '))
}
