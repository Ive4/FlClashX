param(
    [ValidateSet('arm64-v8a', 'x86_64')][string]$Abi = 'arm64-v8a',
    [string]$OutputDirectory
)

$ErrorActionPreference = 'Stop'
$repository = Split-Path $PSScriptRoot
if (!$OutputDirectory) { $OutputDirectory = Join-Path $repository "ohos/entry/libs/$Abi" }
$architecture = if ($Abi -eq 'x86_64') { 'x86_64' } else { 'aarch64' }
$target = "$architecture-unknown-linux-ohos"
$release = Get-Content -Raw -LiteralPath (Join-Path $repository 'core/meow-release.json') | ConvertFrom-Json
$tag = $release.tag
if ($tag -cnotmatch '^v\d+\.\d+\.\d+-f\.\d+$') { throw 'Invalid Rust Core release tag' }

New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
$downloads = @{}
try {
    foreach ($name in 'libflclash_rust', 'libc++_shared') {
        $asset = "$name-$target.so"
        $hash = $release.sha256.PSObject.Properties[$asset].Value
        if ($hash -cnotmatch '^[a-f0-9]{64}$') { throw "Missing SHA-256 pin for $asset in $tag" }
        $destination = Join-Path $OutputDirectory "$name.so"
        if ((Test-Path -LiteralPath $destination) -and (Get-FileHash -LiteralPath $destination).Hash -ieq $hash) {
            continue
        }
        $partial = "$destination.$PID.download"
        $downloads[$destination] = $partial
        Invoke-WebRequest -UseBasicParsing -Uri "https://github.com/Ive4/meow-rs/releases/download/$tag/$asset" -OutFile $partial
        if ((Get-FileHash -LiteralPath $partial).Hash -ine $hash) { throw "SHA-256 mismatch for $asset from $tag" }
    }
    foreach ($destination in $downloads.Keys) {
        Move-Item -LiteralPath $downloads[$destination] -Destination $destination -Force
    }
} finally {
    foreach ($partial in $downloads.Values) {
        if (Test-Path -LiteralPath $partial) { Remove-Item -LiteralPath $partial }
    }
}
