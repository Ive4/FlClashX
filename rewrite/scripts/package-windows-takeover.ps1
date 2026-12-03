#Requires -Version 7.4
[CmdletBinding(DefaultParameterSetName = 'SignedInputs')]
param(
    [Parameter(Mandatory)][string]$HostExecutable,
    [Parameter(Mandatory)][string]$CoreExecutable,
    [Parameter(Mandatory)][string]$HelperExecutable,
    [Parameter(Mandatory)][string]$WintunDll,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [ValidateSet('x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc')]
    [string]$Target = 'x86_64-pc-windows-msvc',
    [Parameter(Mandatory, ParameterSetName = 'SignedInputs')]
    [Parameter(Mandatory, ParameterSetName = 'SignInstaller')]
    [ValidatePattern('^[0-9a-fA-F]{40}$')][string]$PublisherThumbprint,
    [Parameter(Mandatory, ParameterSetName = 'SignInstaller')]
    [ValidateScript({ $_.IsAbsoluteUri -and $_.Scheme -in 'http', 'https' -and !$_.UserInfo })][uri]$TimestampServer,
    [Parameter(Mandatory, ParameterSetName = 'SignInstaller')][string]$SignTool,
    [Parameter(Mandatory, ParameterSetName = 'UnsignedQa')][switch]$UnsignedQa
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$output = [IO.Path]::GetFullPath($OutputDirectory)
$Target = $Target.ToLowerInvariant()
$arch = if ($Target -eq 'aarch64-pc-windows-msvc') { 'arm64' } else { 'x64' }
if (Test-Path -LiteralPath $output) { throw 'Choose a new output directory' }
$sevenZip = (Get-Command 7z.exe -CommandType Application | Select-Object -First 1).Source
$signInstaller = $PSCmdlet.ParameterSetName -eq 'SignInstaller'
if ($signInstaller) {
    $signToolPath = (Get-Command $SignTool -CommandType Application).Source
    $PublisherThumbprint = $PublisherThumbprint.ToUpperInvariant()
}
$sources = [ordered]@{
    'flclash-tauri.exe' = (Resolve-Path -LiteralPath $HostExecutable).Path
    'FlClashCore.exe' = (Resolve-Path -LiteralPath $CoreExecutable).Path
    'flclash-helper.exe' = (Resolve-Path -LiteralPath $HelperExecutable).Path
    'wintun.dll' = (Resolve-Path -LiteralPath $WintunDll).Path
}

$work = [IO.Directory]::CreateTempSubdirectory('flclashx-tun-').FullName
$previousTarget = $env:CARGO_TARGET_DIR
$previousSignTool = $env:TAURI_WINDOWS_SIGNTOOL_PATH
Push-Location "$PSScriptRoot/.."
try {
    $env:CARGO_TARGET_DIR = $work
    $stage = Join-Path $work "$Target/release"
    New-Item -Path $stage -ItemType Directory -Force | Out-Null
    foreach ($name in $sources.Keys) {
        Copy-Item -LiteralPath $sources[$name] -Destination (Join-Path $stage $name)
    }
    if (!$UnsignedQa) {
        foreach ($name in 'flclash-tauri.exe', 'FlClashCore.exe', 'flclash-helper.exe') {
            $file = Join-Path $stage $name
            $signature = Get-AuthenticodeSignature -LiteralPath $file
            if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ine $PublisherThumbprint) {
                throw "Expected a valid signature from the specified publisher on $name"
            }
            if ($signInstaller) {
                if (!$signature.TimeStamperCertificate) { throw "Missing Authenticode timestamp on $name" }
                & $signToolPath verify /pa /all /tw /v $file
            }
        }
    }
    foreach ($name in 'FlClashCore.exe', 'flclash-helper.exe') {
        $dependencies = & dumpbin.exe /dependents (Join-Path $stage $name)
        if ($dependencies -match '(?:VCRUNTIME|MSVCP)\d.*\.dll') {
            throw "$name requires an external Visual C++ runtime"
        }
    }

    $hook = Join-Path $work 'takeover.nsh'
    $installerHelper = (Join-Path $stage 'flclash-helper.exe').Replace('$', '$$')
    $pinnedNames = 'flclash-helper.exe', 'flclash-tauri.exe', 'FlClashCore.exe', 'wintun.dll'
    $pins = $pinnedNames | ForEach-Object {
        (Get-FileHash -LiteralPath (Join-Path $stage $_)).Hash.ToLowerInvariant()
    }
    $trust = if ($UnsignedQa) { 'unsigned-qa' } else { 'signed' }
    @(
        '!define FLCLASHX_TUN_PACKAGE'
        ('!define FLCLASHX_TUN_HELPER_SOURCE "{0}"' -f $installerHelper)
        ('!define FLCLASHX_TUN_PINS "{0}"' -f ($pins -join ' '))
        ('!define FLCLASHX_TUN_TRUST "{0}"' -f $trust)
    ) | Set-Content -LiteralPath $hook -Encoding utf8BOM
    $resources = @{}
    foreach ($name in 'FlClashCore.exe', 'flclash-helper.exe', 'wintun.dll') {
        $resources[(Join-Path $stage $name)] = $name
    }
    $config = Join-Path $work 'tauri.takeover.conf.json'
    $windows = @{ nsis = @{ installMode = 'perMachine'; installerHooks = $hook } }
    $bundleArgs = 'bundle', '--target', $Target, '--ci', '--no-binary-patching', '--bundles', 'nsis', '--config', $config
    if ($signInstaller) {
        $env:TAURI_WINDOWS_SIGNTOOL_PATH = $signToolPath
        $windows.signCommand = @{
            cmd = Join-Path $PSHOME 'pwsh.exe'
            args = @('-NoProfile', '-NonInteractive', '-File', (Join-Path $PSScriptRoot 'sign-windows-takeover-file.ps1'),
                '-SignTool', $signToolPath, '-PublisherThumbprint', $PublisherThumbprint,
                '-TimestampServer', $TimestampServer.AbsoluteUri, '-PayloadDirectory', $stage, '-File', '%1')
        }
    } else {
        $bundleArgs += '--no-sign'
    }
    @{
        bundle = @{
            active = $true
            resources = $resources
            windows = $windows
        }
    } | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $config -Encoding utf8
    & node node_modules/@tauri-apps/cli/tauri.js @bundleArgs
    $installers = @(Get-ChildItem -LiteralPath "$stage/bundle/nsis" -Filter '*-setup.exe' -File)
    if ($installers.Count -ne 1) { throw 'Expected one Windows TUN installer' }
    $version = (Get-Content -Raw src-tauri/tauri.conf.json | ConvertFrom-Json).version
    $payloadTrust = if ($UnsignedQa) { 'unsigned-qa' } else { 'publisher-verified' }
    $packageTrust = if ($signInstaller) { 'signed' } else { $payloadTrust }
    $installer = Join-Path $work "FlClashX-$version-windows-$arch-TUN-$packageTrust-setup.exe"
    Move-Item -LiteralPath $installers[0].FullName -Destination $installer
    if ($signInstaller) {
        $bundledPins = $pinnedNames | ForEach-Object {
            (Get-FileHash -LiteralPath (Join-Path $stage $_)).Hash.ToLowerInvariant()
        }
        if (($bundledPins -join ' ') -cne ($pins -join ' ')) { throw 'Signing changed the bytes pinned by the TUN installer' }
        & $signToolPath verify /pa /all /tw /v $installer
        $signature = Get-AuthenticodeSignature -LiteralPath $installer
        if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ine $PublisherThumbprint -or !$signature.TimeStamperCertificate) {
            throw 'Expected a trusted, timestamped installer from the specified publisher'
        }
    }
    & node tools/verify-windows-candidate.mjs takeover $sevenZip $installer $stage $work $payloadTrust $Target
    $manifestPath = Join-Path $work 'takeover-package-manifest.json'
    if ($signInstaller) {
        $manifest = Get-Content -Raw -LiteralPath $manifestPath | ConvertFrom-Json -AsHashtable
        $manifest.installerSigned = $true
        $manifest.publisherThumbprint = $PublisherThumbprint
        $manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $manifestPath -Encoding utf8
    }

    New-Item -Path $output -ItemType Directory | Out-Null
    Copy-Item -LiteralPath $installer,$manifestPath -Destination $output
    Get-Content -LiteralPath "$output/takeover-package-manifest.json"
} finally {
    Pop-Location
    $env:CARGO_TARGET_DIR = $previousTarget
    $env:TAURI_WINDOWS_SIGNTOOL_PATH = $previousSignTool
    if ((Resolve-Path -LiteralPath $work).Path -eq $work -and
        [IO.Path]::GetDirectoryName($work) -eq [IO.Path]::GetTempPath().TrimEnd('\')) {
        Remove-Item -LiteralPath $work -Recurse -Force
    }
}
