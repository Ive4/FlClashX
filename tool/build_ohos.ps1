param(
    [string]$HarmonyHome = 'D:\Java\Huawei',
    [ValidateSet('arm64-v8a', 'x86_64')][string]$Abi = 'arm64-v8a'
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$override = Join-Path $root 'pubspec_overrides.yaml'
if (Test-Path $override) { throw 'Existing pubspec_overrides.yaml must be preserved; remove it from this build workspace first.' }
$originalPath = $env:PATH
$hostFlutter = Get-Command flutter -CommandType Application -ErrorAction SilentlyContinue
. (Join-Path $HarmonyHome 'Enable-Harmony.ps1')
$env:PUB_HOSTED_URL = 'https://pub.dev'
$flutter = Join-Path $env:HM_FLUTTER_HOME 'bin/flutter.bat'
$restoreFlutter = if ($hostFlutter) { $hostFlutter.Source } else { $flutter }
$lock = Join-Path $root 'pubspec.lock'
$originalLock = [IO.File]::ReadAllBytes($lock)
$entryProfile = Join-Path $root 'ohos/entry/build-profile.json5'
$originalEntryProfile = $null
$targetPlatform = if ($Abi -eq 'x86_64') { 'ohos-x64' } else { 'ohos-arm64' }
Push-Location $root
try {
    if (!(Test-Path 'ohos/build-profile.json5')) {
        Copy-Item 'ohos/build-profile.template.json5' 'ohos/build-profile.json5'
    }
    if ($Abi -eq 'x86_64') {
        $originalEntryProfile = [IO.File]::ReadAllBytes($entryProfile)
        $profile = [IO.File]::ReadAllText($entryProfile)
        $filters = '("abiFilters"\s*:\s*)\["arm64-v8a"\]'
        if ([regex]::Matches($profile, $filters).Count -ne 1) {
            throw 'Expected one ARM64 ABI filter in the HarmonyOS entry build profile.'
        }
        $profile = $profile -replace $filters, '$1["x86_64"]'
        [IO.File]::WriteAllText($entryProfile, $profile)
    }
    & "$PSScriptRoot/prepare_ohos.ps1"
    & $flutter pub get
    if ($LASTEXITCODE -ne 0) { throw 'HarmonyOS pub get failed' }
    & "$PSScriptRoot/build_go_ohos.ps1" -GoHome $env:HM_GO_HOME -Abi $Abi
    & "$PSScriptRoot/stage_rust_ohos.ps1" -Abi $Abi
    $goDirectory = Join-Path $env:HM_GO_HOME 'bin'
    $env:PATH = "$goDirectory;$env:PATH"
    & $flutter build hap --release --target-platform $targetPlatform
    if ($LASTEXITCODE -ne 0) { throw 'HarmonyOS HAP build failed; inspect the build output above' }
} finally {
    $env:PATH = $originalPath
    if ($null -ne $originalEntryProfile) { [IO.File]::WriteAllBytes($entryProfile, $originalEntryProfile) }
    if (Test-Path $override) { Remove-Item -LiteralPath $override }
    [IO.File]::WriteAllBytes($lock, $originalLock)
    & $restoreFlutter pub get
    if ($LASTEXITCODE -ne 0) { Write-Warning 'Could not restore ordinary dependency resolution' }
    Pop-Location
}
