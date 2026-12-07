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
    $arguments = @('-NoProfile', '-File', ('"{0}/build-windows-candidate.ps1"' -f $PSScriptRoot), '-Stage', ('"{0}"' -f $stage))
    & logman.exe start $name -p Microsoft-Windows-Kernel-Process 0x10 4 -o $etl -bs 128 -nb 64 512 -ets
    try {
        $child = Start-Process -FilePath (Get-Process -Id $PID).Path -WindowStyle Hidden -PassThru -ArgumentList $arguments `
            -RedirectStandardOutput "$work/build.out" -RedirectStandardError "$work/build.err" -Wait
        Get-Content -LiteralPath "$work/build.out","$work/build.err"
        if ($child.ExitCode) { throw "Windows candidate build exited $($child.ExitCode)" }
    } finally {
        & logman.exe stop $name -ets
    }

    $decoded = Join-Path $work 'kernel.xml'
    & tracerpt.exe $etl -o $decoded -of XML -y | Out-Null
    $reader = [Xml.XmlReader]::Create($decoded)
    try {
        if (!$reader.ReadToFollowing('Event', 'http://schemas.microsoft.com/win/2004/08/events/event')) {
            throw 'Missing ETW logfile header'
        }
        [xml]$header = $reader.ReadOuterXml()
    } finally { $reader.Dispose() }
    $counters = @{}
    foreach ($item in $header.Event.EventData.Data) { $counters[$item.Name] = $item.'#text'.Trim() }
    if ($counters.SessionNameString -ne $name -or $counters.EventsLost -ne '0' -or $counters.BuffersLost -ne '0') {
        throw 'ETW logfile header missing or recording lost events or buffers'
    }
    $starts = [Collections.Generic.List[object]]::new()
    foreach ($event in Get-WinEvent -Path $etl -Oldest) {
        if ($event.Id -ne 1 -or $event.ProviderName -ne 'Microsoft-Windows-Kernel-Process') { continue }
        [xml]$xml = $event.ToXml()
        $fields = @{}
        foreach ($item in $xml.Event.EventData.Data) { $fields[$item.Name] = $item.'#text' }
        if (!$fields.ProcessSequenceNumber -or !$fields.ParentProcessSequenceNumber -or !$fields.ImageName) {
            throw 'Incomplete kernel process start record'
        }
        $starts.Add([ordered]@{
            executable = [IO.Path]::GetFileName($fields.ImageName)
            processSequence = $fields.ProcessSequenceNumber
            parentSequence = $fields.ParentProcessSequenceNumber
            pid = [int]$fields.ProcessID
            parentPid = [int]$fields.ParentProcessID
        })
    }
    $trace = Join-Path $stage 'windows-kernel-build-processes.json'
    $allStarts = Join-Path $work 'kernel-starts.json'
    ConvertTo-Json -InputObject $starts.ToArray() -Compress | Set-Content -LiteralPath $allStarts
    & node "$root/rewrite/tools/verify-windows-candidate.mjs" trace $trace $allStarts $child.Id $PID
    $manifestPath = Join-Path $stage 'package-manifest.json'
    $manifest = Get-Content -Raw -LiteralPath $manifestPath | ConvertFrom-Json -AsHashtable
    $manifest.appCommit = $commit
    $manifest.npm = '12.2.0'
    $manifest.rust = '1.100.0'
    $manifest.traceHash = (Get-FileHash -LiteralPath $trace).Hash.ToLowerInvariant()
    $manifest.processCount = (Get-Content -Raw -LiteralPath $trace | ConvertFrom-Json).Count
    $manifest.eventsLost = [int]$counters.EventsLost
    $manifest.buffersLost = [int]$counters.BuffersLost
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
