# Runs in a child scope so `irm ... | iex` does not change settings in the caller's session.
& {
    Set-StrictMode -Version Latest
    $ErrorActionPreference = 'Stop'

    $repo = if ($env:ANTIDORM_REPO) { $env:ANTIDORM_REPO.Trim() } else { 'ahseyg/antidorm' }
    $from = if ($env:ANTIDORM_FROM) { $env:ANTIDORM_FROM.Trim() } else { '' }
    $customDir = if ($env:ANTIDORM_INSTALL_DIR) { $env:ANTIDORM_INSTALL_DIR.Trim() } else { '' }

    if ($customDir) {
        $installDir = $customDir
        $touchPath = $false
    } else {
        if (-not $env:LOCALAPPDATA) {
            throw 'LOCALAPPDATA is not set.'
        }
        $installDir = Join-Path (Join-Path $env:LOCALAPPDATA 'Programs') 'antidorm'
        $touchPath = $true
    }

    $dest = Join-Path $installDir 'antidorm.exe'
    $tmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("antidorm-install-" + [System.Guid]::NewGuid().ToString('N'))

    try {
        New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null

        if ($from) {
            if (-not (Test-Path -LiteralPath $from -PathType Leaf)) {
                throw "ANTIDORM_FROM file not found: $from"
            }
            $sourceBin = $from
        } else {
            $arch = $env:PROCESSOR_ARCHITECTURE
            if ($arch -ne 'AMD64') {
                throw "No prebuilt Windows binary for architecture '$arch'. Build from source with Cargo or set ANTIDORM_FROM."
            }

            $protocol = [Net.ServicePointManager]::SecurityProtocol
            $asset = 'antidorm-x86_64-pc-windows-msvc.exe'
            $baseUrl = "https://github.com/$repo/releases/latest/download"
            $tmpBin = Join-Path $tmpDir $asset
            $tmpSum = Join-Path $tmpDir "$asset.sha256"

            Write-Host "Downloading $asset from $repo..."
            try {
                [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
                Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$asset" -OutFile $tmpBin
                Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$asset.sha256" -OutFile $tmpSum
            } finally {
                [Net.ServicePointManager]::SecurityProtocol = $protocol
            }
            $sum = [regex]::Match([IO.File]::ReadAllText($tmpSum),
                '\A([A-Fa-f0-9]{64})  ' + [regex]::Escape($asset) + '(?:\r?\n)?\z')
            if (!$sum.Success) { throw 'Invalid SHA-256 checksum file' }
            $expected = $sum.Groups[1].Value
            $sourceBin = $tmpBin
        }

        New-Item -ItemType Directory -Force -Path $installDir | Out-Null
        $dest = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($dest)
        $sourceBin = (Get-Item -LiteralPath $sourceBin).FullName
        $stage = "$dest.$([guid]::NewGuid()).new"
        try {
            [IO.File]::Copy($sourceBin, $stage)
            if ((Get-Item -LiteralPath $stage).Length -eq 0) { throw 'Empty executable' }
            if (!$from -and (Get-FileHash -LiteralPath $stage -Algorithm SHA256).Hash -ne $expected) {
                throw 'SHA-256 mismatch'
            }
            # Rename only after a complete copy. Never truncate the current executable.
            if ([IO.File]::Exists($dest)) {
                [IO.File]::Replace($stage, $dest, [NullString]::Value)
            } else {
                [IO.File]::Move($stage, $dest)
            }
        } catch {
            throw "Could not write $dest. If antidorm is running, stop it with 'antidorm off' and try again. ($($_.Exception.Message))"
        } finally {
            Remove-Item -LiteralPath $stage -Force -ErrorAction SilentlyContinue
        }
        Write-Host "Installed antidorm to $dest"

        if ($touchPath) {
            # Read and write the raw value: entries such as %USERPROFILE%\bin must stay unexpanded.
            $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
            try {
                $userPath = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
                $present = $false
                foreach ($entry in $userPath.Split(';')) {
                    if ($entry.Trim().TrimEnd('\', '/') -ieq $installDir.TrimEnd('\', '/')) { $present = $true }
                }
                if (-not $present) {
                    $kind = if ($key.GetValueNames() -contains 'Path') { $key.GetValueKind('Path') } else { 'ExpandString' }
                    $newPath = if ($userPath.Trim()) { $userPath.TrimEnd(';') + ';' + $installDir } else { $installDir }
                    $key.SetValue('Path', $newPath, $kind)
                }
            } finally {
                $key.Close()
            }
            if (-not $present) {
                # Clearing an unused variable makes Windows broadcast the environment change.
                [Environment]::SetEnvironmentVariable('ANTIDORM_INSTALL_NOTIFY', $null, 'User')
                Write-Host "Added $installDir to user PATH (restart open terminals to pick up the change)."
            }
        }
    } finally {
        if (Test-Path -LiteralPath $tmpDir) {
            Remove-Item -LiteralPath $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}
