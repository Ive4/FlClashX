#Requires -Version 7.4
param(
    [Parameter(Mandatory)][string]$OutputDirectory,
    [ValidateSet('x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc')]
    [string]$Target = 'x86_64-pc-windows-msvc'
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$output = [IO.Path]::GetFullPath($OutputDirectory)
$Target = $Target.ToLowerInvariant()
$manifest = Join-Path $PSScriptRoot '../Cargo.toml'
$rustFlags = $env:RUSTFLAGS
$encodedRustFlags = $env:CARGO_ENCODED_RUSTFLAGS
try {
    if ($null -eq $encodedRustFlags) {
        $env:RUSTFLAGS = ($rustFlags + ' -C target-feature=+crt-static').Trim()
    } else {
        $env:CARGO_ENCODED_RUSTFLAGS = @($encodedRustFlags, '-C', 'target-feature=+crt-static') |
            Where-Object { $_ } | Join-String -Separator ([char]0x1f)
    }
    & cargo build --manifest-path $manifest --locked --release --target $target `
        -p flclash-platform-windows --bin flclash-helper
    $metadata = & cargo metadata --manifest-path $manifest --locked --format-version 1 --no-deps |
        ConvertFrom-Json
} finally {
    $env:RUSTFLAGS = $rustFlags
    $env:CARGO_ENCODED_RUSTFLAGS = $encodedRustFlags
}

$helper = Join-Path $metadata.target_directory "$target/release/flclash-helper.exe"
$imports = & dumpbin.exe /dependents $helper
if ($imports -match '(?i)(?:vcruntime|msvcp)\d.*\.dll') {
    throw 'Windows takeover helper requires a Visual C++ runtime redistributable'
}
[void](New-Item -ItemType Directory -Path $output -Force)
Copy-Item -LiteralPath $helper -Destination (Join-Path $output 'flclash-helper.exe')
