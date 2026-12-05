# iosway Windows installer.
#
#   irm https://github.com/adityaraja338/iosway/releases/latest/download/install.ps1 | iex
#
# Downloads iosway-windows-x64.zip and its .sha256 from the latest release,
# checks the hash, unpacks iosway.exe and iosway-agent.exe into
# %LOCALAPPDATA%\Programs\iosway (with iwa.exe, a short name for iosway) and
# puts that folder first on your user PATH. Safe to run again: it upgrades in place. Needs no admin rights and
# never touches the machine PATH.
#
# Environment:
#   IOSWAY_ZIP_URL      zip to install (default: the latest release's).
#                          https:// or file:///; the .sha256 is read from the
#                          same url plus ".sha256".
#   IOSWAY_INSTALL_DIR  where to install (default %LOCALAPPDATA%\Programs\iosway)
#
# Works in Windows PowerShell 5.1 and PowerShell 7. Run through `iex`, this
# script shares your session, so it never calls `exit` (that would close the
# window); everything runs inside one script block, and errors end it with a
# red message instead.

& {
  Set-StrictMode -Version 3.0
  $ErrorActionPreference = 'Stop'
  # Invoke-WebRequest's progress bar makes 5.1 downloads many times slower.
  $ProgressPreference = 'SilentlyContinue'

  $DefaultZipUrl = 'https://github.com/adityaraja338/iosway/releases/latest/download/iosway-windows-x64.zip'
  $ZipName = 'iosway-windows-x64.zip'
  $Exes = @('iosway.exe', 'iosway-agent.exe')

  function Step([string]$Text) { Write-Host ''; Write-Host "==> $Text" -ForegroundColor Cyan }
  function Ok([string]$Text) { Write-Host '  ok ' -ForegroundColor Green -NoNewline; Write-Host $Text }
  function Note([string]$Text) { Write-Host '  !  ' -ForegroundColor Yellow -NoNewline; Write-Host $Text }

  # An error the user can act on. The catch at the bottom prints only its message.
  function Fail([string]$Text) {
    $e = New-Object System.Exception $Text
    $e.Data['iosway'] = $true
    throw $e
  }

  # A path compared as PATH entries are: env vars expanded, no trailing slash, any case.
  function Norm([string]$Dir) {
    $d = [Environment]::ExpandEnvironmentVariables($Dir.Trim().Trim('"'))
    return $d.TrimEnd('\', '/').ToLowerInvariant()
  }

  function PathHas([string]$PathValue, [string]$Dir) {
    $want = Norm $Dir
    foreach ($entry in ($PathValue -split ';')) {
      if ($entry.Trim() -ne '' -and (Norm $entry) -eq $want) { return $true }
    }
    return $false
  }

  function Download([string]$Url, [string]$OutFile) {
    $uri = $null
    if (-not [Uri]::TryCreate($Url, [UriKind]::Absolute, [ref]$uri)) {
      Fail "Not a url: $Url"
    }
    if ($uri.IsFile) {
      $src = $uri.LocalPath
      if (-not (Test-Path -LiteralPath $src -PathType Leaf)) { Fail "File not found: $src" }
      Copy-Item -LiteralPath $src -Destination $OutFile -Force
      return
    }
    try {
      Invoke-WebRequest -Uri $uri -OutFile $OutFile -UseBasicParsing
    } catch {
      Fail "Download failed: $Url`n     $($_.Exception.Message)"
    }
  }

  # Writes the user PATH the way Windows stores it: as REG_EXPAND_SZ when it
  # was one, so entries such as %USERPROFILE%\... keep working. A plain
  # [Environment]::SetEnvironmentVariable(..., 'User') would expand and flatten
  # them. Then tells running programs (Explorer, new terminals) that it changed.
  function SetUserPath([string]$Value, [Microsoft.Win32.RegistryValueKind]$Kind) {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    try { $key.SetValue('Path', $Value, $Kind) } finally { $key.Close() }
    if (-not ('IoswayInstall.Native' -as [type])) {
      Add-Type -Namespace IoswayInstall -Name Native -MemberDefinition @'
[DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
public static extern IntPtr SendMessageTimeout(IntPtr hWnd, uint Msg, UIntPtr wParam, string lParam, uint fuFlags, uint uTimeout, out UIntPtr lpdwResult);
'@
    }
    $result = [UIntPtr]::Zero
    # HWND_BROADCAST, WM_SETTINGCHANGE, SMTO_ABORTIFHUNG, 5 s
    [void][IoswayInstall.Native]::SendMessageTimeout([IntPtr]0xffff, 0x1A, [UIntPtr]::Zero, 'Environment', 2, 5000, [ref]$result)
  }

  try {
    if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) { Fail 'This installer is for Windows.' }
    if (-not [Environment]::Is64BitOperatingSystem) { Fail 'iosway needs 64-bit Windows (x64).' }

    # Windows PowerShell 5.1 may default to TLS 1.0, which GitHub refuses.
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $zipUrl = $DefaultZipUrl
    if ($env:IOSWAY_ZIP_URL) { $zipUrl = $env:IOSWAY_ZIP_URL }
    if ($env:IOSWAY_INSTALL_DIR) {
      $installDir = $env:IOSWAY_INSTALL_DIR
    } else {
      if (-not $env:LOCALAPPDATA) { Fail 'LOCALAPPDATA is not set, so there is no default install folder. Set IOSWAY_INSTALL_DIR.' }
      $installDir = Join-Path $env:LOCALAPPDATA 'Programs\iosway'
    }
    $installDir = [IO.Path]::GetFullPath($installDir)

    # ---- download and check ------------------------------------------------
    Step "Downloading $zipUrl"
    $work = Join-Path ([IO.Path]::GetTempPath()) ('iosway-install-' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $work | Out-Null
    try {
      $zip = Join-Path $work $ZipName
      $shaFile = "$zip.sha256"
      Download $zipUrl $zip
      Download "$zipUrl.sha256" $shaFile

      $shaText = (Get-Content -LiteralPath $shaFile -Raw)
      if ($null -eq $shaText) { $shaText = '' }
      $expected = ($shaText.Trim() -split '\s+')[0].ToLowerInvariant()
      if ($expected -notmatch '^[0-9a-f]{64}$') { Fail "The .sha256 file has no sha256 in it: $zipUrl.sha256" }
      $actual = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
      if ($actual -ne $expected) {
        Fail "The download is damaged or was changed: sha256 $actual, expected $expected. Nothing was installed. Run the installer again."
      }
      Ok "sha256 $actual"

      # ---- stop what would block the upgrade -------------------------------
      # Windows locks a running exe, so an upgrade can't replace it. Only
      # programs started from the install folder count; a window built from a
      # checkout (target\release) is left alone.
      $prefix = $installDir.TrimEnd('\') + '\'
      # The background tunnel has no window to close: ask it to stop first.
      $installed = Join-Path $installDir 'iosway.exe'
      if (Test-Path -LiteralPath $installed -PathType Leaf) {
        try { & $installed tunnel stop *> $null } catch { }
      }
      $running = @(Get-Process -Name 'iosway', 'iwa', 'iosway-agent' -ErrorAction SilentlyContinue | Where-Object {
          $p = $null
          try { $p = $_.Path } catch { }
          $p -and $p.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)
        })
      if ($running.Count -gt 0) {
        Step 'Closing iosway'
        foreach ($proc in $running) {
          if ($proc.MainWindowHandle -ne [IntPtr]::Zero) {
            Note "Closing the iosway window (pid $($proc.Id)) so it can be upgraded."
            [void]$proc.CloseMainWindow()
          }
        }
        $deadline = (Get-Date).AddSeconds(10)
        foreach ($proc in $running) {
          $left = [int][Math]::Max(0, ($deadline - (Get-Date)).TotalMilliseconds)
          [void]$proc.WaitForExit($left)
        }
        $still = @($running | Where-Object { -not $_.HasExited })
        if ($still.Count -gt 0) {
          $list = ($still | ForEach-Object { "$($_.ProcessName).exe (pid $($_.Id))" }) -join ', '
          Fail "iosway is still running from $installDir`: $list. Close it (Ctrl+C in its terminal, close the simulator window, or run: iosway tunnel stop), then run the installer again."
        }
        Ok 'Closed'
      }

      # ---- unpack ----------------------------------------------------------
      Step "Installing to $installDir"
      New-Item -ItemType Directory -Path $installDir -Force | Out-Null
      try {
        Expand-Archive -LiteralPath $zip -DestinationPath $installDir -Force
      } catch {
        Fail "Could not unpack into $installDir`: $($_.Exception.Message)`n     If iosway or its window is running, close it and run the installer again."
      }
      foreach ($exe in $Exes) {
        $path = Join-Path $installDir $exe
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { Fail "The zip has no $exe in it. Is $zipUrl a iosway Windows zip?" }
      }
      # Files from the internet carry a "downloaded" mark that makes Windows
      # warn on every start. The hash above says these are the release's files.
      Get-ChildItem -LiteralPath $installDir -File | Unblock-File
      # iwa.exe: a short name for iosway, as a hard link (no extra disk); a copy
      # where the drive can't hard-link.
      $iwa = Join-Path $installDir 'iwa.exe'
      $exe = Join-Path $installDir 'iosway.exe'
      Remove-Item -LiteralPath $iwa -Force -ErrorAction SilentlyContinue
      try { New-Item -ItemType HardLink -Path $iwa -Target $exe | Out-Null }
      catch { Copy-Item -LiteralPath $exe -Destination $iwa -Force }
      Ok (($Exes + 'iwa.exe') -join ', ')
    } finally {
      Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    }

    # ---- PATH --------------------------------------------------------------
    Step 'PATH'
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment')
    $userPath = ''
    $kind = [Microsoft.Win32.RegistryValueKind]::ExpandString
    if ($key) {
      try {
        $raw = $key.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        if ($null -ne $raw) {
          $userPath = [string]$raw
          $kind = $key.GetValueKind('Path')
        }
      } finally { $key.Close() }
    }
    # It goes first, so iosway.exe wins over any other iosway on PATH. An
    # entry further down is moved to the front.
    $entries = @($userPath -split ';' | Where-Object { $_.Trim() -ne '' })
    if ($entries.Count -gt 0 -and (Norm $entries[0]) -eq (Norm $installDir)) {
      Ok "$installDir is first on your user PATH already"
    } else {
      $moved = PathHas $userPath $installDir
      $others = @($entries | Where-Object { (Norm $_) -ne (Norm $installDir) })
      $newPath = (@($installDir) + $others) -join ';'
      SetUserPath $newPath $kind
      if ($moved) { Ok "Moved $installDir to the front of your user PATH" }
      else { Ok "Added $installDir to the front of your user PATH" }
    }
    if (-not (PathHas $env:Path $installDir)) { $env:Path = "$installDir;$env:Path" }

    # ---- done --------------------------------------------------------------
    Step 'Done'
    try {
      $version = & (Join-Path $installDir 'iosway.exe') --version
    } catch {
      if ($_.Exception.Message -match 'Application Control') {
        Fail "Windows blocked iosway.exe: Smart App Control (or another application control policy) only runs signed apps, and this iosway build isn't signed yet. The files are installed in $installDir, but Windows won't start them while Smart App Control is on."
      }
      Fail "iosway.exe didn't start: $($_.Exception.Message)"
    }
    if ($LASTEXITCODE -ne 0) { Fail "iosway.exe --version failed (exit $LASTEXITCODE)." }
    Ok "iosway $version"

    Write-Host ''
    Write-Host 'Open a new terminal, then run: iosway doctor (iwa is short for iosway)' -ForegroundColor Green
  } catch {
    $err = $_.Exception
    Write-Host ''
    if ($err.Data.Contains('iosway')) {
      Write-Host "x $($err.Message)" -ForegroundColor Red
    } else {
      Write-Host "x The install failed: $($err.Message)" -ForegroundColor Red
      Write-Host "  at $($_.InvocationInfo.PositionMessage)" -ForegroundColor DarkGray
    }
    # Leave $? false for a caller that checks, without closing the window.
    $global:LASTEXITCODE = 1
  }
}
