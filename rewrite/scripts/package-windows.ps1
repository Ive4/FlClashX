#Requires -Version 7.4
param([Parameter(Mandatory)][string]$OutputDirectory)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$output = [IO.Path]::GetFullPath($OutputDirectory)
$root = (Resolve-Path "$PSScriptRoot/../..").Path
if (Test-Path -LiteralPath $output) { throw "Choose a new candidate directory: $output" }
$changes = git -C $root status --porcelain --untracked-files=normal
if ($changes) { throw 'Package a clean checkout to record its exact commit' }
$commit = git -C $root rev-parse HEAD
if ($env:GITHUB_SHA -and $env:GITHUB_SHA -ne $commit) { throw 'Checkout differs from workflow commit' }

$work = [IO.Directory]::CreateTempSubdirectory('flclashx-package-').FullName
$name = "FlClashX-$([guid]::NewGuid().ToString('N'))"
$etl = Join-Path $work 'build.etl'
try {
    $stage = Join-Path $work 'candidate'
    New-Item -Path $stage -ItemType Directory | Out-Null
    & logman.exe start $name -p Microsoft-Windows-Kernel-Process 0x10 4 -o $etl -bs 128 -nb 64 512 -ets
    try {
        $child = Start-Process -FilePath (Get-Process -Id $PID).Path -WindowStyle Hidden -PassThru -ArgumentList @(
            '-NoProfile', '-File', ('"{0}/build-windows-candidate.ps1"' -f $PSScriptRoot), ('"{0}"' -f $stage)
        ) -RedirectStandardOutput "$work/build.out" -RedirectStandardError "$work/build.err" -Wait
        Get-Content -LiteralPath "$work/build.out","$work/build.err"
        if ($child.ExitCode) { throw "Windows candidate build exited $($child.ExitCode)" }
    } finally {
        & logman.exe stop $name -ets
    }

    $summary = Join-Path $work 'trace-summary.txt'
    & tracerpt.exe $etl -o NUL -of CSV -summary $summary -y | Out-Null
    if ((Get-Content -LiteralPath $summary -Raw) -notmatch '(?m)^Total\s+Events\s+Lost\s+0\s*$') {
        throw 'Kernel trace lost events, or its loss counter could not be read'
    }
    $descendants = [Collections.Generic.HashSet[uint64]]::new()
    $records = [Collections.Generic.List[object]]::new()
    foreach ($event in Get-WinEvent -Path $etl -Oldest) {
        if ($event.Id -ne 1 -or $event.ProviderName -ne 'Microsoft-Windows-Kernel-Process') { continue }
        [xml]$xml = $event.ToXml()
        $fields = @{}
        foreach ($item in $xml.Event.EventData.Data) { $fields[$item.Name] = $item.'#text' }
        if (!$fields.ProcessSequenceNumber -or !$fields.ParentProcessSequenceNumber -or !$fields.ImageName) {
            throw 'Incomplete kernel process start record'
        }
        $isRoot = $fields.ProcessID -eq $child.Id -and $fields.ParentProcessID -eq $PID
        if (!$isRoot -and !$descendants.Contains([uint64]$fields.ParentProcessSequenceNumber)) { continue }
        if ($isRoot -and $records.Count) { throw 'Ambiguous build root PID' }
        if (!$descendants.Add([uint64]$fields.ProcessSequenceNumber)) { throw 'Duplicate process sequence number' }
        $records.Add([ordered]@{
            executable = [IO.Path]::GetFileName($fields.ImageName)
            args = @()
            processSequence = $fields.ProcessSequenceNumber
            parentSequence = $fields.ParentProcessSequenceNumber
            pid = [int]$fields.ProcessID
        })
    }
    $trace = Join-Path $stage 'windows-kernel-build-processes.json'
    ConvertTo-Json -InputObject $records.ToArray() -Depth 4 | Set-Content -LiteralPath $trace
    & node "$root/rewrite/tools/verify-windows-candidate.mjs" trace $trace
    $manifestPath = Join-Path $stage 'package-manifest.json'
    $manifest = Get-Content -Raw -LiteralPath $manifestPath | ConvertFrom-Json -AsHashtable
    $manifest.appCommit = $commit
    $manifest.traceHash = (Get-FileHash -LiteralPath $trace).Hash.ToLowerInvariant()
    $manifest.processCount = $records.Count
    $manifest.completedUtc = [DateTime]::UtcNow.ToString('o')
    $manifest.runId = $env:GITHUB_RUN_ID
    $manifest.runAttempt = $env:GITHUB_RUN_ATTEMPT
    $changes = git -C $root status --porcelain --untracked-files=normal
    if ($changes -or (git -C $root rev-parse HEAD) -ne $commit) { throw 'Source changed during build' }
    ConvertTo-Json $manifest -Depth 6 | Set-Content -LiteralPath $manifestPath
    New-Item -Path $output -ItemType Directory | Out-Null
    Copy-Item -Path "$stage/*" -Destination $output
    Get-Content -LiteralPath $manifestPath
} finally {
    if ((Resolve-Path $work).Path -eq $work -and [IO.Path]::GetDirectoryName($work) -eq [IO.Path]::GetTempPath().TrimEnd('\')) {
        Remove-Item -LiteralPath $work -Recurse -Force
    }
}
