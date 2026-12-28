# Generate review files only. Never run the input or publish anything.
param(
    [Parameter(Mandatory)][string]$Tag,
    [Parameter(Mandatory)][string]$Assets,
    [Parameter(Mandatory)][string]$Output
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$toml = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'Cargo.toml')
$version = [regex]::Match($toml, '(?m)^version = "([0-9]+\.[0-9]+\.[0-9]+)"\r?$').Groups[1].Value
if (!$version -or $Tag -cne "v$version") { throw 'Tag must match the stable Cargo version' }
$asset = 'antidorm-x86_64-pc-windows-msvc.exe'
$exe = (Get-Item -LiteralPath (Join-Path $Assets $asset)).FullName
$sum = [regex]::Match([IO.File]::ReadAllText("$exe.sha256"),
    '\A([A-Fa-f0-9]{64})  ' + [regex]::Escape($asset) + '(?:\r?\n)?\z')
if (!$sum.Success) { throw 'Invalid checksum file' }
$hash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
if ($hash -ne $sum.Groups[1].Value) { throw 'SHA-256 mismatch' }
$bytes = [IO.File]::ReadAllBytes($exe)
if ($bytes.Length -lt 64 -or [BitConverter]::ToUInt16($bytes, 0) -ne 0x5a4d) { throw 'Expected x64 PE' }
$pe = [BitConverter]::ToUInt32($bytes, 60)
if ($pe -lt 64 -or $pe -gt $bytes.Length - 26 -or
    [BitConverter]::ToUInt32($bytes, $pe) -ne 0x4550 -or
    [BitConverter]::ToUInt16($bytes, $pe + 4) -ne 0x8664 -or
    [BitConverter]::ToUInt16($bytes, $pe + 24) -ne 0x20b) { throw 'Expected x64 PE' }

$homeUrl = 'https://github.com/ahseyg/antidorm'
$url = "$homeUrl/releases/download/$Tag/$asset"
$description = 'Keep your computer awake for a duration or while a command runs.'
$id = 'ahseyg.antidorm'
$header = "PackageIdentifier: $id`nPackageVersion: $version"
$schema = 'ManifestVersion: 1.6.0'
$Output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)
if (Test-Path -LiteralPath $Output) { throw 'Output already exists' }
New-Item -ItemType Directory -Path $Output | Out-Null
$winget = [IO.Directory]::CreateDirectory((Join-Path $Output 'winget')).FullName
$scoop = [IO.Directory]::CreateDirectory((Join-Path $Output 'scoop')).FullName
function Write-Manifest($path, $text) {
    [IO.File]::WriteAllText($path, $text.Replace("`r`n", "`n") + "`n")
}
Write-Manifest (Join-Path $winget "$id.yaml") @"
$header
DefaultLocale: en-US
ManifestType: version
$schema
"@
Write-Manifest (Join-Path $winget "$id.locale.en-US.yaml") @"
$header
PackageLocale: en-US
Publisher: ahseyg
PackageName: antidorm
PackageUrl: $homeUrl
License: GPL-3.0-or-later
LicenseUrl: $homeUrl/blob/$Tag/LICENSE
ShortDescription: $description
ManifestType: defaultLocale
$schema
"@
Write-Manifest (Join-Path $winget "$id.installer.yaml") @"
$header
InstallerType: portable
Commands:
- antidorm
Installers:
- Architecture: x64
  InstallerUrl: $url
  InstallerSha256: $hash
ManifestType: installer
$schema
"@
$manifest = [ordered]@{
    version = $version
    description = $description
    homepage = $homeUrl
    license = 'GPL-3.0-or-later'
    architecture = [ordered]@{
        '64bit' = [ordered]@{ url = "$url#/antidorm.exe"; hash = $hash.ToLowerInvariant() }
    }
    bin = 'antidorm.exe'
}
Write-Manifest (Join-Path $scoop 'antidorm.json') ($manifest | ConvertTo-Json -Depth 5)
