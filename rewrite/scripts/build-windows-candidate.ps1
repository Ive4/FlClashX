#Requires -Version 7.4
param([Parameter(Mandatory)][string]$Stage)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location "$PSScriptRoot/.."
$work = Split-Path $Stage
$target = 'x86_64-pc-windows-msvc'
$env:RUSTUP_TOOLCHAIN = "1.100.0-$target"
$vswhere = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft Visual Studio/Installer/vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$vs) { throw 'Visual Studio x64 C++ tools required' }
$vars = Join-Path $vs 'VC/Auxiliary/Build/vcvars64.bat'
$settings = & $env:ComSpec /d /c "call ""$vars"" >nul && set"
foreach ($line in $settings) {
    if ($line -match '^([^=]+)=(.*)$') { [Environment]::SetEnvironmentVariable($Matches[1], $Matches[2], 'Process') }
}
$vsCmake = Join-Path $vs 'Common7/IDE/CommonExtensions/Microsoft/CMake'
$directories = @($env:PATH -split ';') + @("$vsCmake/CMake/bin", "$vsCmake/Ninja")
$goDirs = @(Get-Command go,gomobile -CommandType Application,ExternalScript -All -ErrorAction SilentlyContinue |
    ForEach-Object { [IO.Path]::GetDirectoryName($_.Source) })
$env:PATH = ($directories | Where-Object { $_ -and $_.Trim('"').TrimEnd('\') -notin $goDirs }) -join ';'
if (Get-Command go,gomobile -ErrorAction SilentlyContinue) { throw 'Go or gomobile on build PATH' }
foreach ($program in 'cl.exe','link.exe','dumpbin.exe','cmake.exe','ninja.exe','nasm.exe','python.exe','git.exe') {
    Get-Command $program -CommandType Application | Out-Null
}
if (!$env:LIBCLANG_PATH) { $env:LIBCLANG_PATH = Join-Path $env:ProgramFiles 'LLVM/bin' }
if (!(Test-Path -LiteralPath "$env:LIBCLANG_PATH/libclang.dll")) { throw 'Set LIBCLANG_PATH to the LLVM DLL directory' }
$env:CMAKE_GENERATOR = 'Ninja'
if (!$env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $work 'cargo' }
$env:CARGO_TARGET_DIR = [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR)
if ($env:CARGO_BUILD_TARGET -or $env:TAURI_ENV_TARGET_TRIPLE) { throw 'Use native Windows x64 with the default Cargo build target' }
if ((node --version) -ne 'v26.8.1' -or (npm.cmd --version) -ne '12.2.0') { throw 'Expected Node 26.8.1 and npm 12.2.0' }
if ((rustc -vV) -notcontains "host: $target" -or (rustc -vV) -notcontains 'release: 1.100.0' -or
    (cargo -V) -notmatch '^cargo 1\.100\.0 ') { throw 'Expected native Windows x64 Rust and Cargo 1.100.0' }

$archive = $env:WINTUN_ARCHIVE
if (!$archive) {
    $archive = Join-Path $work 'wintun-0.14.1.zip'
    Invoke-WebRequest 'https://www.wintun.net/builds/wintun-0.14.1.zip' -OutFile $archive
}
$archiveHash = '07c256185d6ee3652e09fa55c0b673e2624b565e02c4b9091c79ca7d2f24ef51'
if ((Get-FileHash -LiteralPath $archive).Hash -ne $archiveHash) { throw 'Wintun 0.14.1 archive digest mismatch' }
$drivers = Join-Path $work 'wintun'
Expand-Archive -LiteralPath $archive -DestinationPath $drivers
$env:MEOW_WINTUN_DLL = (Get-Item -LiteralPath "$drivers/wintun/bin/amd64/wintun.dll").FullName

& npm.cmd ci --no-audit --no-fund
& node --test tools/verify-package.test.mjs
& npm.cmd run build:desktop
if ($env:GITHUB_ACTIONS -eq 'true') { & cargo test --workspace --locked }

$release = Join-Path $env:CARGO_TARGET_DIR 'release'
$hostBinary = (Get-Item -LiteralPath "$release/flclash-tauri.exe").FullName
$core = (Get-Item -LiteralPath "src-tauri/binaries/FlClashCore-$target.exe").FullName
& "$PSScriptRoot/assemble-windows-candidate.ps1" -HostExecutable $hostBinary -CoreExecutable $core -OutputDirectory $Stage
