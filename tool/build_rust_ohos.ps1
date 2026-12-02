param(
    [string]$NativeSdk = $env:OHOS_NDK_HOME,
    [string]$Toolchain = $(if ($env:FLCLASH_OHOS_RUST_TOOLCHAIN) { $env:FLCLASH_OHOS_RUST_TOOLCHAIN } else { 'stable' }),
    [string]$TargetDirectory,
    [string]$OutputDirectory,
    [switch]$CheckToolchain,
    [ValidateSet('arm64-v8a', 'x86_64')][string]$Abi = 'arm64-v8a'
)

$ErrorActionPreference = 'Stop'
$repository = Split-Path $PSScriptRoot
if (!$NativeSdk) { throw 'Set OHOS_NDK_HOME or pass -NativeSdk with the HarmonyOS native SDK directory.' }
$NativeSdk = (Resolve-Path -LiteralPath $NativeSdk).Path
$llvm = Join-Path $NativeSdk 'llvm'
$bin = Join-Path $llvm 'bin'
$sysroot = Join-Path $NativeSdk 'sysroot'
$sdkToolchain = Join-Path $NativeSdk 'build/cmake/ohos.toolchain.cmake'
foreach ($required in @("$bin/clang.exe", "$bin/clang++.exe", "$bin/libclang.dll", "$bin/llvm-ar.exe", $sdkToolchain)) {
    if (!(Test-Path -LiteralPath $required)) { throw "Incomplete HarmonyOS native SDK: $required" }
}
if (!$TargetDirectory) { $TargetDirectory = Join-Path $repository '.dart_tool/ohos_core' }
if (!$OutputDirectory) { $OutputDirectory = Join-Path $repository "ohos/entry/libs/$Abi" }
$TargetDirectory = [IO.Path]::GetFullPath($TargetDirectory)
$OutputDirectory = [IO.Path]::GetFullPath($OutputDirectory)
$architecture = if ($Abi -eq 'x86_64') { 'x86_64' } else { 'aarch64' }
$target = "$architecture-unknown-linux-ohos"
$clangTarget = "$architecture-linux-ohos"
$toolchainDirectory = Join-Path $TargetDirectory "toolchain/$target"
New-Item -ItemType Directory -Force -Path $toolchainDirectory | Out-Null
$suffix = $target.Replace('-', '_')
$sdkCmakeBin = Join-Path $NativeSdk 'build-tools/cmake/bin'
$cmakeToolchain = Join-Path $toolchainDirectory 'flclash-ohos.cmake'
$sdkToolchainCmake = $sdkToolchain.Replace('\', '/')
@"
set(OHOS_ARCH $Abi)
set(OHOS_STL c++_shared)
include("$sdkToolchainCmake")
"@ | Set-Content -LiteralPath $cmakeToolchain -Encoding ascii
$linker = Join-Path $toolchainDirectory 'flclash-ohos-link.cmd'
"@echo off`r`n`"$bin\clang.exe`" --target=$clangTarget --sysroot=`"$sysroot`" -L`"$llvm/lib/$clangTarget`" %*`r`n" | Set-Content -LiteralPath $linker -Encoding ascii
$cCompiler = Join-Path $toolchainDirectory 'flclash-ohos-clang.cmd'
$cxxCompiler = Join-Path $toolchainDirectory 'flclash-ohos-clang++.cmd'
"@echo off`r`n`"$bin\clang.exe`" --target=$clangTarget --sysroot=`"$sysroot`" %*`r`n" | Set-Content -LiteralPath $cCompiler -Encoding ascii
"@echo off`r`n`"$bin\clang++.exe`" --target=$clangTarget --sysroot=`"$sysroot`" %*`r`n" | Set-Content -LiteralPath $cxxCompiler -Encoding ascii
$flags = "--target=$clangTarget --sysroot=`"$sysroot`""
$nativeEnvironment = @{
    'PATH' = "$sdkCmakeBin;$bin;$env:PATH"
    'CC_SHELL_ESCAPED_FLAGS' = '1'
    'CMAKE_GENERATOR' = 'Ninja'
    'LIBCLANG_PATH' = $bin
    "CARGO_TARGET_$($suffix.ToUpperInvariant())_LINKER" = $linker
    "CC_$suffix" = $cCompiler
    "CXX_$suffix" = $cxxCompiler
    "AR_$suffix" = "$bin/llvm-ar.exe"
    "CFLAGS_$suffix" = "--target=$clangTarget"
    "CXXFLAGS_$suffix" = "--target=$clangTarget"
    "CMAKE_TOOLCHAIN_FILE_$suffix" = $cmakeToolchain
    "BORING_BSSL_SYSROOT_$suffix" = $sysroot
    "BORING_BSSL_RUST_CPPLIB_$suffix" = 'c++_shared'
    "BINDGEN_EXTRA_CLANG_ARGS_$suffix" = $flags
}
$previous = @{}
try {
    foreach ($entry in $nativeEnvironment.GetEnumerator()) {
        $previous[$entry.Key] = [Environment]::GetEnvironmentVariable($entry.Key, 'Process')
        [Environment]::SetEnvironmentVariable($entry.Key, $entry.Value, 'Process')
    }
    if (!(Get-Command cmake -ErrorAction SilentlyContinue)) { throw 'Install CMake 3.22 or newer and add it to PATH.' }
    if (!(Get-Command ninja -ErrorAction SilentlyContinue)) { throw 'Install Ninja and add it to PATH.' }
    $rustLibraryDirectory = & rustup run $Toolchain rustc --print target-libdir --target $target
    if ($LASTEXITCODE -ne 0 -or !$rustLibraryDirectory -or !(Test-Path -LiteralPath $rustLibraryDirectory)) {
        throw "Install the Rust target: rustup target add --toolchain $Toolchain $target"
    }
    if ($CheckToolchain) { return }
    $cxxRuntime = Join-Path $llvm "lib/$clangTarget/libc++_shared.so"
    if (!(Test-Path -LiteralPath $cxxRuntime)) { throw "Missing HarmonyOS C++ runtime $cxxRuntime" }
    $cargoArgs = @(
        'rustc', '--locked', '--release', '--lib', '--manifest-path', "$repository/core/rust/Cargo.toml",
        '--target', $target, '--target-dir', $TargetDirectory, '--', '-C', 'link-arg=-Wl,-soname,libflclash_rust.so'
    )
    & rustup run $Toolchain cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw 'HarmonyOS Rust Core build failed' }
    $library = Join-Path $TargetDirectory "$target/release/libflclash.so"
    if (!(Test-Path -LiteralPath $library) -or (Get-Item -LiteralPath $library).Length -eq 0) { throw "Cargo produced no $library" }
    New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
    $artifacts = @{ 'libc++_shared.so' = $cxxRuntime; 'libflclash_rust.so' = $library }
    foreach ($name in @('libc++_shared.so', 'libflclash_rust.so')) {
        $destination = Join-Path $OutputDirectory $name
        $staged = "$destination.$PID.tmp"
        Copy-Item -LiteralPath $artifacts[$name] -Destination $staged -Force
        Move-Item -LiteralPath $staged -Destination $destination -Force
    }
} finally {
    foreach ($entry in $previous.GetEnumerator()) {
        [Environment]::SetEnvironmentVariable($entry.Key, $entry.Value, 'Process')
    }
}
