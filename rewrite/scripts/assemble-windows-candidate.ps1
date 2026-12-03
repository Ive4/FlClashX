#Requires -Version 7.4
[CmdletBinding(DefaultParameterSetName = 'Unsigned')]
param(
    [Parameter(Mandatory)][string]$HostExecutable,
    [Parameter(Mandatory)][string]$CoreExecutable,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [ValidateSet('x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc')]
    [string]$Target = 'x86_64-pc-windows-msvc',
    [Parameter(Mandatory, ParameterSetName = 'Signed')]
    [ValidatePattern('^[a-fA-F0-9]{40}$')][string]$PublisherThumbprint,
    [Parameter(Mandatory, ParameterSetName = 'Signed')]
    [ValidateScript({ $_.IsAbsoluteUri -and $_.Scheme -in 'http', 'https' -and !$_.UserInfo })][uri]$TimestampServer,
    [Parameter(Mandatory, ParameterSetName = 'Signed')][string]$SignTool
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$output = [IO.Path]::GetFullPath($OutputDirectory)
if (Test-Path -LiteralPath $output) { throw 'Choose a new output directory' }
$hostBinary = (Get-Item -LiteralPath $HostExecutable).FullName
$core = (Get-Item -LiteralPath $CoreExecutable).FullName
$Target = $Target.ToLowerInvariant()
$arch = if ($Target -eq 'aarch64-pc-windows-msvc') { 'arm64' } else { 'x64' }
$sevenZip = (Get-Command 7z.exe -CommandType Application | Select-Object -First 1).Source
foreach ($file in $hostBinary,$core) {
    if ((Get-AuthenticodeSignature -LiteralPath $file).Status -ne 'NotSigned') {
        throw "Expected unsigned input: $(Split-Path $file -Leaf)"
    }
}
$dependencies = & dumpbin.exe /dependents $core
if ($dependencies -match '(?:VCRUNTIME|MSVCP)\d.*\.dll') { throw 'Core requires an external Visual C++ runtime' }

$signed = $PSCmdlet.ParameterSetName -eq 'Signed'
if ($signed) {
    $signToolPath = (Get-Command $SignTool -CommandType Application).Source
    $PublisherThumbprint = $PublisherThumbprint.ToUpperInvariant()
    $signArgs = 'sign', '/fd', 'SHA256', '/sha1', $PublisherThumbprint, '/tr', $TimestampServer.AbsoluteUri, '/td', 'SHA256'
}
$work = [IO.Directory]::CreateTempSubdirectory('flclashx-candidate-').FullName
$previousTarget = $env:CARGO_TARGET_DIR
$previousSignTool = $env:TAURI_WINDOWS_SIGNTOOL_PATH
Push-Location "$PSScriptRoot/.."
try {
    $env:CARGO_TARGET_DIR = $work
    $bundle = Join-Path $work "$Target/release"
    New-Item -Path $bundle -ItemType Directory -Force | Out-Null
    $stagedHost = Join-Path $bundle 'flclash-tauri.exe'
    $stagedCore = Join-Path $bundle 'FlClashCore.exe'
    Copy-Item -LiteralPath $hostBinary -Destination $stagedHost
    Copy-Item -LiteralPath $core -Destination $stagedCore
    $config = Join-Path $work 'tauri.candidate.conf.json'
    $bundleConfig = @{ active = $true; resources = @{ $stagedCore = 'FlClashCore.exe' } }
    $bundleArgs = 'bundle', '--target', $Target, '--ci', '--no-binary-patching', '--bundles', 'nsis', '--config', $config
    if ($signed) {
        $env:TAURI_WINDOWS_SIGNTOOL_PATH = $signToolPath
        $unsignedBinaryHashes = [ordered]@{}
        foreach ($file in $stagedHost, $stagedCore) {
            $unsignedBinaryHashes[(Split-Path $file -Leaf)] = (Get-FileHash -LiteralPath $file).Hash.ToLowerInvariant()
        }
        & $signToolPath @signArgs $stagedCore
        $bundleConfig.windows = @{
            certificateThumbprint = $PublisherThumbprint
            digestAlgorithm = 'sha256'
            timestampUrl = $TimestampServer.AbsoluteUri
            tsp = $true
        }
    } else {
        $bundleArgs += '--no-sign'
    }
    @{ bundle = $bundleConfig } | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $config -Encoding utf8
    & node node_modules/@tauri-apps/cli/tauri.js @bundleArgs
    $installer = @(Get-ChildItem -LiteralPath "$bundle/bundle/nsis" -Filter '*-setup.exe' -File)
    if ($installer.Count -ne 1) { throw 'Expected one NSIS installer' }

    $version = (Get-Content -Raw src-tauri/tauri.conf.json | ConvertFrom-Json).version
    $status = if ($signed) { 'signed' } else { 'unsigned' }
    $base = 'FlClashX_{0}_windows_{1}_{2}' -f $version,$arch,$status
    $setup = Join-Path $work "$base-setup.exe"
    $zip = Join-Path $work "$base-portable.zip"
    Move-Item -LiteralPath $installer[0].FullName -Destination $setup
    if ($signed) {
        # Tauri restores its staged host after bundling. Use the signed image from the NSIS package.
        $signedPayload = Join-Path $work 'signed-payload'
        & $sevenZip x "-o$signedPayload" $setup 'flclash-tauri.exe' | Out-Null
        $stagedHost = Join-Path $signedPayload 'flclash-tauri.exe'
        foreach ($file in $stagedHost, $stagedCore, $setup) {
            & $signToolPath verify /pa /all /tw /v $file
            $signature = Get-AuthenticodeSignature -LiteralPath $file
            if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ine $PublisherThumbprint) {
                throw "Unexpected Authenticode publisher or trust status ($($signature.Status)) on $(Split-Path $file -Leaf)"
            }
            if (!$signature.TimeStamperCertificate) { throw "Missing Authenticode timestamp on $(Split-Path $file -Leaf)" }
        }
    } elseif ((Get-AuthenticodeSignature -LiteralPath $setup).Status -ne 'NotSigned') {
        throw 'Expected an unsigned installer'
    }
    Compress-Archive -LiteralPath $stagedHost,$stagedCore -DestinationPath $zip
    & node tools/verify-windows-candidate.mjs packages $sevenZip $setup $zip $stagedHost $stagedCore $work $Target
    $manifestPath = Join-Path $work 'package-manifest.json'
    if ($signed) {
        $manifest = Get-Content -Raw -LiteralPath $manifestPath | ConvertFrom-Json -AsHashtable
        $manifest.signed = $true
        $manifest.publisherThumbprint = $PublisherThumbprint
        $manifest.unsignedBinaryHashes = $unsignedBinaryHashes
        $manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $manifestPath -Encoding utf8
    }

    New-Item -Path $output -ItemType Directory | Out-Null
    Copy-Item -LiteralPath $setup,$zip,$manifestPath -Destination $output
} finally {
    Pop-Location
    $env:CARGO_TARGET_DIR = $previousTarget
    $env:TAURI_WINDOWS_SIGNTOOL_PATH = $previousSignTool
    if ((Resolve-Path -LiteralPath $work).Path -eq $work -and
        [IO.Path]::GetDirectoryName($work) -eq [IO.Path]::GetTempPath().TrimEnd('\')) {
        Remove-Item -LiteralPath $work -Recurse -Force
    }
}
