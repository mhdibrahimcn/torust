# torust installer for Windows: installs or updates the torust desktop app
# and the terminal app (torust.exe, on your PATH). Run it again to update.
#
#   PowerShell:  irm https://mhdibrahimcn.github.io/torust/install.ps1 | iex
#   cmd:         powershell -NoProfile -ExecutionPolicy Bypass -Command "irm https://mhdibrahimcn.github.io/torust/install.ps1 | iex"
#
# Environment:
#   TORUST_VERSION        release tag to install, e.g. v0.4.0 (default: latest)
#   TORUST_CLI=1          terminal app only: torust.exe into TORUST_INSTALL_DIR,
#                         no desktop app, no installer
#   TORUST_INSTALL_DIR    where TORUST_CLI=1 puts torust.exe
#                         (default: %LOCALAPPDATA%\Programs\torust\bin)
#   TORUST_FORCE=1        reinstall even when that version is already installed
#   TORUST_DRY_RUN=1      print what would happen, download nothing, write nothing
#   TORUST_DOWNLOAD_BASE  override the asset base URL (mirrors / testing; needs
#                         TORUST_VERSION)
#
# The desktop app uses the same installer as the release page
# (torust-setup-*-x64.exe), run silently: per user, no admin prompt, Start
# menu entry, torust on PATH, magnet links and .torrent files. Uninstall from
# Settings > Apps. No telemetry. Talks only to github.com / api.github.com
# (or your override).
#
# Runs as a script block so `irm | iex` never closes your shell on an error.
& {
    Set-StrictMode -Version 2
    $ErrorActionPreference = 'Stop'
    # Invoke-WebRequest's progress bar slows downloads to a crawl on PowerShell 5.1.
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $Repo = 'mhdibrahimcn/torust'
    # The installer's AppId (packaging/windows/torust.iss) + Inno's suffix.
    $UninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{6F1D2C3A-8B7E-4F5A-9C21-7D3E0B9A4C55}_is1'
    $Headers = @{ 'User-Agent' = 'torust-installer' }

    function Say([string]$m) { Write-Host "torust: $m" }
    function Fail([string]$m) { throw "torust: error: $m" }
    function EnvOr([string]$name, [string]$default) {
        $v = Get-Item -Path "Env:$name" -ErrorAction SilentlyContinue
        if ($v -and $v.Value) { $v.Value } else { $default }
    }
    function On([string]$name) { (EnvOr $name '') -eq '1' }

    $DryRun = On 'TORUST_DRY_RUN'
    $CliOnly = On 'TORUST_CLI'
    $Force = On 'TORUST_FORCE'

    # ---- platform ------------------------------------------------------------
    $arch = $env:PROCESSOR_ARCHITECTURE
    if ($env:PROCESSOR_ARCHITEW6432) { $arch = $env:PROCESSOR_ARCHITEW6432 }  # 32-bit PowerShell on 64-bit Windows
    switch ($arch) {
        'AMD64' { }
        'ARM64' { Say 'Windows on Arm: installing the x64 build (runs under Windows 11 emulation).' }
        default { Fail "unsupported CPU: $arch (torust needs 64-bit Windows)" }
    }

    # ---- release -------------------------------------------------------------
    $want = EnvOr 'TORUST_VERSION' ''
    if ($want -and -not $want.StartsWith('v')) { $want = "v$want" }
    $base = EnvOr 'TORUST_DOWNLOAD_BASE' ''
    if ($base) {
        if (-not $want) { Fail 'TORUST_DOWNLOAD_BASE needs TORUST_VERSION' }
        $tag = $want
        $base = $base.TrimEnd('/')
    } else {
        $api = if ($want) { "https://api.github.com/repos/$Repo/releases/tags/$want" } else { "https://api.github.com/repos/$Repo/releases/latest" }
        $apiHeaders = $Headers.Clone()
        # CI runners share GitHub's anonymous API limit; a token (only ever
        # sent to api.github.com) avoids it.
        if ($env:GITHUB_TOKEN) { $apiHeaders['Authorization'] = "Bearer $env:GITHUB_TOKEN" }
        try {
            $rel = Invoke-RestMethod -Uri $api -Headers $apiHeaders -UseBasicParsing
        } catch {
            Fail "could not read the release from GitHub ($api): $($_.Exception.Message). Set TORUST_VERSION (e.g. v0.4.0) to skip this lookup."
        }
        $tag = $rel.tag_name
        $base = "https://github.com/$Repo/releases/download/$tag"
    }
    $version = $tag.TrimStart('v')

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("torust-install-" + [Guid]::NewGuid().ToString('N').Substring(0, 8))

    function Get-Asset([string]$name) {
        $out = Join-Path $tmp $name
        Invoke-WebRequest -Uri "$base/$name" -OutFile $out -Headers $Headers -UseBasicParsing
        $out
    }

    # Checks a download against the release's SHA256SUMS ("<hash>  <name>").
    function Test-Sum([string]$file, [string]$name) {
        $sums = Get-Asset 'SHA256SUMS'
        $line = Get-Content -LiteralPath $sums | Where-Object { ($_ -split '\s+', 2)[1] -replace '^\*', '' -eq $name } | Select-Object -First 1
        if (-not $line) { Fail "SHA256SUMS has no entry for $name" }
        $expect = ($line -split '\s+', 2)[0].ToLowerInvariant()
        $got = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLowerInvariant()
        if ($got -ne $expect) { Fail "checksum mismatch for $name (expected $expect, got $got). Nothing was installed." }
    }

    function Add-UserPath([string]$dir) {
        $cur = [Environment]::GetEnvironmentVariable('Path', 'User')
        $parts = @(); if ($cur) { $parts = $cur -split ';' | Where-Object { $_ } }
        if ($parts | Where-Object { $_.TrimEnd('\') -ieq $dir.TrimEnd('\') }) { return $false }
        [Environment]::SetEnvironmentVariable('Path', (($parts + $dir) -join ';'), 'User')
        $true
    }

    function Installed-Version {
        foreach ($root in 'HKCU:', 'HKLM:') {
            $k = Get-ItemProperty -Path "$root\$UninstallKey" -ErrorAction SilentlyContinue
            if ($k -and ($k.PSObject.Properties.Name -contains 'DisplayVersion')) { return $k }
        }
        $null
    }

    try {
        if ($CliOnly) {
            # ---- terminal app only ------------------------------------------
            $dir = EnvOr 'TORUST_INSTALL_DIR' (Join-Path $env:LOCALAPPDATA 'Programs\torust\bin')
            $zip = 'torust-x86_64-pc-windows-msvc.zip'
            if ($DryRun) {
                Say "would download $base/$zip, check it against SHA256SUMS,"
                Say "put torust.exe in $dir and add that folder to your PATH."
                return
            }
            New-Item -ItemType Directory -Force -Path $tmp | Out-Null
            Say "downloading torust $version (terminal app)"
            $file = Get-Asset $zip
            Test-Sum $file $zip
            $unz = Join-Path $tmp 'unz'
            Expand-Archive -LiteralPath $file -DestinationPath $unz -Force
            $exe = Get-ChildItem -LiteralPath $unz -Recurse -Filter 'torust.exe' | Select-Object -First 1
            if (-not $exe) { Fail "$zip has no torust.exe" }
            New-Item -ItemType Directory -Force -Path $dir | Out-Null
            try {
                Copy-Item -LiteralPath $exe.FullName -Destination (Join-Path $dir 'torust.exe') -Force
            } catch {
                Fail "could not replace $dir\torust.exe; is torust running? Quit it and run this again."
            }
            if (Add-UserPath $dir) { Say "added $dir to your PATH" }
            if (-not (($env:Path -split ';') -contains $dir)) { $env:Path = "$env:Path;$dir" }
            Say "installed torust $version to $dir\torust.exe"
            Say 'run: torust   (new terminals pick up PATH; this one already has it)'
            return
        }

        # ---- desktop app + terminal app (the installer) ----------------------
        $setup = "torust-setup-$version-x64.exe"
        $have = Installed-Version
        if ($have -and $have.DisplayVersion -eq $version -and -not $Force) {
            Say "torust $version is already installed and up to date. (TORUST_FORCE=1 reinstalls.)"
            return
        }
        if ($DryRun) {
            $what = if ($have) { "update torust $($have.DisplayVersion) to $version" } else { "install torust $version" }
            Say "would download $base/$setup, check it against SHA256SUMS,"
            Say "and $what silently (per user, no admin prompt)."
            return
        }
        New-Item -ItemType Directory -Force -Path $tmp | Out-Null
        $doing = if (-not $have) { "downloading torust $version" } elseif ($have.DisplayVersion -eq $version) { "reinstalling torust $version" } else { "updating torust $($have.DisplayVersion) to $version" }
        Say $doing
        $file = Get-Asset $setup
        Test-Sum $file $setup
        # The installer closes a running torust itself; reopen it afterwards.
        $wasRunning = [bool](Get-Process -Name 'torust-gui' -ErrorAction SilentlyContinue)
        Say 'installing (this takes a few seconds)'
        $p = Start-Process -FilePath $file -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-', '/CLOSEAPPLICATIONS' -Wait -PassThru
        if ($p.ExitCode -ne 0) { Fail "the installer failed (exit code $($p.ExitCode))" }
        $now = Installed-Version
        $app = if ($now -and ($now.PSObject.Properties.Name -contains 'InstallLocation') -and $now.InstallLocation) { $now.InstallLocation.TrimEnd('\') } else { Join-Path $env:LOCALAPPDATA 'Programs\torust' }
        if (-not (($env:Path -split ';') -contains $app)) { $env:Path = "$env:Path;$app" }
        Say "installed torust $version to $app"
        Say 'open it from the Start menu (torust), or run: torust'
        if ($wasRunning) { Start-Process -FilePath (Join-Path $app 'torust-gui.exe') }
    } finally {
        if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
    }
}
