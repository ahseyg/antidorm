# Exercise the packaging entry point without downloading or publishing anything.
param([string]$Binary = 'target/release/antidorm.exe')
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$generator = Join-Path $PSScriptRoot '../package-windows.ps1'
$root = Join-Path ([IO.Path]::GetTempPath()) ('antidorm test ' + [guid]::NewGuid())
$asset = 'antidorm-x86_64-pc-windows-msvc.exe'
$exe = Join-Path $root $asset
$tag = 'v' + ((& $Binary --version) -replace '^antidorm ', '')
if ($LASTEXITCODE -ne 0 -or $tag -notmatch '^v\d+\.\d+\.\d+$') { throw 'Unexpected binary version' }
$hash = (Get-FileHash -LiteralPath $Binary -Algorithm SHA256).Hash
$checksum = "$hash  $asset"
function Reject($label, $version, $sum, $expected) {
    Set-Content -LiteralPath "$exe.sha256" -Value $sum -Encoding Ascii
    $out = Join-Path $root $label
    try {
        & $generator -Tag $version -Assets $root -Output $out
    } catch {
        if ($_.Exception.Message -notlike "*$expected*") { throw }
        if (Test-Path -LiteralPath $out) { throw "Partial output: $label" }
        return
    }
    throw "Accepted invalid input: $label"
}
New-Item -ItemType Directory -Path $root | Out-Null
try {
    Copy-Item -LiteralPath $Binary -Destination $exe
    Reject 'bad-tag' 'latest' $checksum 'tag'
    Reject 'mismatch' 'v9999.0.0' $checksum 'tag'
    Reject 'bad-name' $tag "$hash  other.exe" 'checksum'
    Reject 'bad-sum' $tag 'not-a-hash' 'checksum'
    Reject 'extra-line' $tag "$checksum`n$checksum" 'checksum'
    Add-Content -LiteralPath $exe -Value 'changed' -Encoding Ascii
    Reject 'tampered' $tag $checksum 'mismatch'
    Set-Content -LiteralPath $exe -Value 'not an executable' -Encoding Ascii
    $badHash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
    Reject 'not-pe' $tag "$badHash  $asset" 'x64'
    Copy-Item -LiteralPath $Binary -Destination $exe -Force
    Set-Content -LiteralPath "$exe.sha256" -Value $checksum.ToLowerInvariant() -Encoding Ascii
    $one = Join-Path $root 'one'
    $two = Join-Path $root 'two'
    & $generator -Tag $tag -Assets $root -Output $one
    & $generator -Tag $tag -Assets $root -Output $two
    $files = @(Get-ChildItem -LiteralPath $one -Recurse -File)
    if ($files.Count -ne 4) { throw 'Expected three WinGet files and one Scoop manifest' }
    foreach ($file in $files) {
        $other = $two + $file.FullName.Substring($one.Length)
        if ((Get-FileHash -LiteralPath $file.FullName).Hash -ne (Get-FileHash -LiteralPath $other).Hash) {
            throw "Non-deterministic file: $($file.Name)"
        }
    }
    $url = "https://github.com/ahseyg/antidorm/releases/download/$tag/$asset"
    $scoop = Get-Content -Raw -LiteralPath (Join-Path $one 'scoop/antidorm.json') | ConvertFrom-Json
    $x64 = $scoop.architecture.'64bit'
    if ($scoop.version -cne $tag.Substring(1) -or $x64.url -cne "$url#/antidorm.exe" -or
        $x64.hash -cne $hash.ToLowerInvariant() -or $scoop.bin -cne 'antidorm.exe') { throw 'Scoop data mismatch' }
    $installer = Get-Content -Raw -LiteralPath (Join-Path $one 'winget/ahseyg.antidorm.installer.yaml')
    foreach ($field in @("InstallerUrl: $url", "InstallerSha256: $hash", 'InstallerType: portable', 'Architecture: x64', "Commands:`n- antidorm`n")) {
        if (-not $installer.Contains($field)) { throw "Missing installer field: $field" }
    }
    try {
        & $generator -Tag $tag -Assets $root -Output $one
        throw 'Overwrite was allowed'
    } catch {
        if ($_.Exception.Message -notlike '*already exists*') { throw }
    }
    if (Get-Command winget -ErrorAction SilentlyContinue) {
        & winget validate --manifest (Join-Path $one 'winget') --disable-interactivity
        if ($LASTEXITCODE -ne 0) { throw 'WinGet validation failed' }
    }
    Write-Output 'Windows manifest checks passed'
} finally {
    Remove-Item -LiteralPath $root -Force -Recurse
}
