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
Push-Location "$PSScriptRoot/.."
try {
    $stagedHost = Join-Path $work 'flclash-tauri.exe'
    $stagedCore = Join-Path $work 'FlClashCore.exe'
    Copy-Item -LiteralPath $hostBinary -Destination $stagedHost
    Copy-Item -LiteralPath $core -Destination $stagedCore
    $version = (Get-Content -Raw src-tauri/tauri.conf.json | ConvertFrom-Json).version
    $zip = Join-Path $work "FlClashX-$version-windows-$arch-portable.zip"
    $arguments = 'portable', $sevenZip, $zip, $stagedHost, $stagedCore, $work, $Target
    if ($signed) {
        $unsignedBinaryHashes = [ordered]@{}
        foreach ($file in $stagedHost, $stagedCore) {
            $unsignedBinaryHashes[(Split-Path $file -Leaf)] = (Get-FileHash -LiteralPath $file).Hash.ToLowerInvariant()
        }
        $coreRelease = Get-Content -LiteralPath '../core/meow-release.json' -Raw | ConvertFrom-Json
        $unsignedCoreHash = $unsignedBinaryHashes['FlClashCore.exe']
        if ($unsignedCoreHash -cne $coreRelease.sha256."FlClashCore-$Target.exe") {
            throw 'Core does not match the pinned meow-rs release'
        }
        foreach ($file in $stagedHost, $stagedCore) {
            & $signToolPath @signArgs $file
            & $signToolPath verify /pa /all /tw /v $file
            $signature = Get-AuthenticodeSignature -LiteralPath $file
            if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ine $PublisherThumbprint) {
                throw "Unexpected Authenticode publisher or trust status ($($signature.Status)) on $(Split-Path $file -Leaf)"
            }
            if (!$signature.TimeStamperCertificate) { throw "Missing Authenticode timestamp on $(Split-Path $file -Leaf)" }
        }
        $arguments += $unsignedCoreHash
    }
    Compress-Archive -LiteralPath $stagedHost,$stagedCore -DestinationPath $zip
    & node tools/verify-windows-candidate.mjs @arguments
    $manifestPath = Join-Path $work 'package-manifest.json'
    if ($signed) {
        $manifest = Get-Content -Raw -LiteralPath $manifestPath | ConvertFrom-Json -AsHashtable
        $manifest.signed = $true
        $manifest.publisherThumbprint = $PublisherThumbprint
        $manifest.unsignedBinaryHashes = $unsignedBinaryHashes
        $manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $manifestPath -Encoding utf8
    }

    New-Item -Path $output -ItemType Directory | Out-Null
    Copy-Item -LiteralPath $zip,$manifestPath -Destination $output
} finally {
    Pop-Location
    if ((Resolve-Path -LiteralPath $work).Path -eq $work -and
        [IO.Path]::GetDirectoryName($work) -eq [IO.Path]::GetTempPath().TrimEnd('\')) {
        Remove-Item -LiteralPath $work -Recurse -Force
    }
}
