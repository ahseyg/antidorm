# Run in a fresh PowerShell process. All destinations are private to this test.
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ('antidorm install ' + [guid]::NewGuid())
$installer = Join-Path $PSScriptRoot '../install.ps1'
$binary = (Get-Item -LiteralPath 'target/release/antidorm.exe').FullName
$hash = (Get-FileHash -LiteralPath $binary).Hash
$env:ANTIDORM_INSTALL_DIR = Join-Path $root 'bin'
$dest = Join-Path $env:ANTIDORM_INSTALL_DIR 'antidorm.exe'
$env:PROCESSOR_ARCHITECTURE = 'AMD64'
$protocol = [Net.ServicePointManager]::SecurityProtocol
function Invoke-WebRequest([switch]$UseBasicParsing, $Uri, $OutFile) {
    if ($Uri.EndsWith('.sha256')) {
        if ($scenario -eq 'offline') { throw 'download interrupted' }
        $digest = if ($scenario -eq 'wrong') { '0' * 64 } else { $hash.ToLowerInvariant() }
        $name = if ($scenario -eq 'name') { 'other.exe' } else { 'antidorm-x86_64-pc-windows-msvc.exe' }
        Set-Content -LiteralPath $OutFile -Encoding Ascii -Value "$digest  $name"
    } else {
        Copy-Item -LiteralPath $binary -Destination $OutFile
    }
}
function MustFail($scenario) {
    try { & $installer } catch { return }
    throw "Unexpected success: $scenario"
}
New-Item -ItemType Directory -Path $root | Out-Null
try {
    $env:ANTIDORM_FROM = $binary
    & $installer
    $env:ANTIDORM_FROM = Join-Path $root 'empty'
    [IO.File]::WriteAllBytes($env:ANTIDORM_FROM, [byte[]]@())
    MustFail 'empty file'
    if ((Get-FileHash -LiteralPath $dest).Hash -ne $hash) { throw 'Lost old version' }
    $env:ANTIDORM_FROM = $null
    Set-Content -LiteralPath $dest -Value 'previous version'
    $old = (Get-FileHash -LiteralPath $dest).Hash
    foreach ($case in 'offline', 'wrong', 'name') {
        MustFail $case
        if ((Get-FileHash -LiteralPath $dest).Hash -ne $old) { throw "Changed after $case" }
        if ([Net.ServicePointManager]::SecurityProtocol -ne $protocol) { throw 'Changed TLS settings' }
    }
    $scenario = 'valid'
    $lock = [IO.File]::Open($dest, 'Open', 'Read', 'None')
    try { MustFail 'locked' } finally { $lock.Dispose() }
    if ((Get-FileHash -LiteralPath $dest).Hash -ne $old) { throw 'Lost locked version' }
    & $installer
    if ((Get-FileHash -LiteralPath $dest).Hash -ne $hash) { throw 'Update failed' }
    if (@(Get-ChildItem -Force $env:ANTIDORM_INSTALL_DIR).Count -ne 1) { throw 'Staging residue' }
    $env:ANTIDORM_INSTALL_DIR = Join-Path $root 'collision'
    $collision = Join-Path $env:ANTIDORM_INSTALL_DIR 'antidorm.exe'
    New-Item -ItemType Directory -Path $collision | Out-Null
    MustFail 'directory'
    if (Get-ChildItem -Force $collision) { throw 'Wrote into directory' }
    Write-Output 'PowerShell installer checks passed'
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force
}
