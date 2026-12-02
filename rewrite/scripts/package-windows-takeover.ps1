#Requires -Version 7.4
[CmdletBinding(DefaultParameterSetName = 'SignedInputs')]
param(
    [Parameter(Mandatory)][string]$HostExecutable,
    [Parameter(Mandatory)][string]$CoreExecutable,
    [Parameter(Mandatory)][string]$HelperExecutable,
    [Parameter(Mandatory)][string]$WintunDll,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [Parameter(Mandatory, ParameterSetName = 'SignedInputs')]
    [ValidatePattern('^[0-9a-fA-F]{40}$')][string]$PublisherThumbprint,
    [Parameter(Mandatory, ParameterSetName = 'UnsignedQa')][switch]$UnsignedQa
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$output = [IO.Path]::GetFullPath($OutputDirectory)
if (Test-Path -LiteralPath $output) { throw 'Choose a new output directory' }
$sevenZip = (Get-Command 7z.exe -CommandType Application).Source
$sources = [ordered]@{
    'flclash-tauri.exe' = (Resolve-Path -LiteralPath $HostExecutable).Path
    'FlClashCore.exe' = (Resolve-Path -LiteralPath $CoreExecutable).Path
    'flclash-helper.exe' = (Resolve-Path -LiteralPath $HelperExecutable).Path
    'wintun.dll' = (Resolve-Path -LiteralPath $WintunDll).Path
}

$work = [IO.Directory]::CreateTempSubdirectory('flclashx-tun-').FullName
$previousTarget = $env:CARGO_TARGET_DIR
Push-Location "$PSScriptRoot/.."
try {
    $env:CARGO_TARGET_DIR = $work
    $stage = Join-Path $work 'release'
    New-Item -Path $stage -ItemType Directory | Out-Null
    foreach ($name in $sources.Keys) {
        Copy-Item -LiteralPath $sources[$name] -Destination (Join-Path $stage $name)
    }
    if (!$UnsignedQa) {
        foreach ($name in 'flclash-tauri.exe', 'FlClashCore.exe', 'flclash-helper.exe') {
            $signature = Get-AuthenticodeSignature -LiteralPath (Join-Path $stage $name)
            if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ine $PublisherThumbprint) {
                throw "Expected a valid signature from the specified publisher on $name"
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
    $pins = 'flclash-helper.exe', 'flclash-tauri.exe', 'FlClashCore.exe' | ForEach-Object {
        (Get-FileHash -LiteralPath (Join-Path $stage $_)).Hash.ToLowerInvariant()
    }
    @(
        '!define FLCLASHX_TUN_PACKAGE'
        ('!define FLCLASHX_TUN_HELPER_SOURCE "{0}"' -f $installerHelper)
        ('!define FLCLASHX_TUN_PINS "{0}"' -f ($pins -join ' '))
    ) | Set-Content -LiteralPath $hook -Encoding utf8BOM
    $resources = @{}
    foreach ($name in 'FlClashCore.exe', 'flclash-helper.exe', 'wintun.dll') {
        $resources[(Join-Path $stage $name)] = $name
    }
    $config = Join-Path $work 'tauri.takeover.conf.json'
    @{
        bundle = @{
            active = $true
            resources = $resources
            windows = @{ nsis = @{ installMode = 'perMachine'; installerHooks = $hook } }
        }
    } | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $config -Encoding utf8
    & node node_modules/@tauri-apps/cli/tauri.js bundle --ci --no-sign --no-binary-patching --bundles nsis --config $config
    $installers = @(Get-ChildItem -LiteralPath "$stage/bundle/nsis" -Filter '*-setup.exe' -File)
    if ($installers.Count -ne 1) { throw 'Expected one Windows TUN installer' }
    $version = (Get-Content -Raw src-tauri/tauri.conf.json | ConvertFrom-Json).version
    $payloadTrust = if ($UnsignedQa) { 'unsigned-qa' } else { 'publisher-verified' }
    $installer = Join-Path $work "FlClashX-$version-windows-x64-TUN-$payloadTrust-setup.exe"
    Move-Item -LiteralPath $installers[0].FullName -Destination $installer
    & node tools/verify-windows-candidate.mjs takeover $sevenZip $installer $stage $work $payloadTrust

    New-Item -Path $output -ItemType Directory | Out-Null
    Copy-Item -LiteralPath $installer,"$work/takeover-package-manifest.json" -Destination $output
    Get-Content -LiteralPath "$output/takeover-package-manifest.json"
} finally {
    Pop-Location
    $env:CARGO_TARGET_DIR = $previousTarget
    if ((Resolve-Path -LiteralPath $work).Path -eq $work -and
        [IO.Path]::GetDirectoryName($work) -eq [IO.Path]::GetTempPath().TrimEnd('\')) {
        Remove-Item -LiteralPath $work -Recurse -Force
    }
}
