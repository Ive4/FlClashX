#Requires -Version 7.4
param(
    [Parameter(Mandatory)][string]$SignTool,
    [Parameter(Mandatory)][string]$PublisherThumbprint,
    [Parameter(Mandatory)][uri]$TimestampServer,
    [Parameter(Mandatory)][string]$PayloadDirectory,
    [Parameter(Mandatory)][string]$File
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$path = (Get-Item -LiteralPath $File).FullName
$payload = (Get-Item -LiteralPath $PayloadDirectory).FullName

# NSIS pins the bytes of these files before Tauri invokes the signing command.
if ((Split-Path $path) -ieq $payload -and (Split-Path $path -Leaf) -in 'flclash-tauri.exe', 'FlClashCore.exe', 'flclash-helper.exe', 'wintun.dll') {
    return
}

& $SignTool sign /fd SHA256 /sha1 $PublisherThumbprint /tr $TimestampServer.AbsoluteUri /td SHA256 $path
