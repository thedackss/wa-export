# Installs or updates wa-export on Windows, only for your user:
#   irm https://wa.zar.software/install.ps1 | iex
# It downloads the latest release, checks it, and adds it to the Start menu and to PATH.
# To uninstall: delete %LOCALAPPDATA%\Programs\wa-export and "wa-export" from the Start menu.

# In a block, so it leaves nothing behind in the window and an error does not close it
& {
    $ErrorActionPreference = 'Stop'
    # The progress bar of Windows PowerShell makes downloads many times slower
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $releases = 'https://github.com/thedackss/wa-export/releases'
    $base = $env:WA_EXPORT_DOWNLOADS
    if (-not $base) {
        # Asks which version is the latest once, so all the files come from the same one: right
        # after a release, GitHub can send each "latest" link to a different version for some minutes
        try {
            $tag = (Invoke-RestMethod -UseBasicParsing 'https://api.github.com/repos/thedackss/wa-export/releases/latest').tag_name
        } catch { $tag = $null }
        $base = if ($tag) { "$releases/download/$tag" } else { "$releases/latest/download" }
    }
    $file = 'wa-export-windows.exe'
    if (-not [Environment]::Is64BitOperatingSystem) { throw 'wa-export needs a 64-bit Windows.' }

    $folder = Join-Path $env:LOCALAPPDATA 'Programs\wa-export'
    $program = Join-Path $folder 'wa-export.exe'
    $download = Join-Path $folder 'wa-export.download'
    $sums = Join-Path $folder 'SHA256SUMS'
    New-Item -ItemType Directory -Force -Path $folder | Out-Null
    try {
        Write-Host 'Downloading wa-export'
        Invoke-WebRequest -UseBasicParsing -Uri "$base/$file" -OutFile $download
        Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile $sums
        $expected = Get-Content $sums | ForEach-Object { $hash, $name = $_ -split '\s+\*?', 2; if ($name -eq $file) { $hash } }
        if (-not $expected -or (Get-FileHash $download -Algorithm SHA256).Hash -ne $expected) {
            throw 'The download is not the published file. Try again.'
        }
        try { Move-Item -Force $download $program } catch { throw 'Close wa-export and run this again.' }
    } finally {
        Remove-Item -Force -ErrorAction SilentlyContinue $download, $sums
    }

    # Read and written as it is, to keep the variables that other programs have in it
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    $path = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
    if (($path -split ';') -notcontains $folder) {
        $key.SetValue('Path', (@($path.TrimEnd(';'), $folder) -ne '' -join ';'), 'ExpandString')
        # Any change made this way tells the other programs to read PATH again
        [Environment]::SetEnvironmentVariable('WA_EXPORT_INSTALLED', $null, 'User')
    }
    $key.Close()
    if (($env:Path -split ';') -notcontains $folder) { $env:Path += ";$folder" }

    $shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path ([Environment]::GetFolderPath('Programs')) 'wa-export.lnk'))
    $shortcut.TargetPath = $program
    $shortcut.WorkingDirectory = $folder
    $shortcut.Save()

    Write-Host "Installed $(& $program --version)"
    Write-Host 'Open it from the Start menu, or type: wa-export'
}
