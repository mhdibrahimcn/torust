# Per-user silent install, check, uninstall, check. Run on a throwaway
# machine (CI): it installs into %LOCALAPPDATA%\Programs\torust.
param([Parameter(Mandatory)] [string] $Setup)
$ErrorActionPreference = 'Stop'
$dir = "$env:LOCALAPPDATA\Programs\torust"
Start-Process $Setup -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/CURRENTUSER', '/TASKS=path,links' -Wait
foreach ($f in 'torust.exe', 'torust-gui.exe', 'torust.ico', 'unins000.exe') { if (-not (Test-Path "$dir\$f")) { throw "missing $f" } }
& "$dir\torust.exe" --version
if ($LASTEXITCODE -ne 0) { throw 'torust --version failed' }
$path = (Get-ItemProperty HKCU:\Environment).Path
if (-not ($path -split ';' -contains $dir)) { throw "not on PATH: $path" }
$cmd = (Get-ItemProperty 'HKCU:\Software\Classes\magnet\shell\open\command').'(default)'
if ($cmd -notlike "*$dir\torust-gui.exe*") { throw "magnet: $cmd" }
if (-not (Test-Path 'HKCU:\Software\Classes\torust\shell\open\command')) { throw 'torust:// missing' }
if (-not (Test-Path "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\torust.lnk")) { throw 'Start menu shortcut missing' }
'installed OK'
# The uninstaller re-runs itself from %TEMP%, so -Wait returns early.
Start-Process "$dir\unins000.exe" -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait
for ($i = 0; ($i -lt 60) -and (Test-Path "$dir\unins000.exe"); $i++) { Start-Sleep -Milliseconds 500 }
if (Test-Path "$dir\torust.exe") { throw 'still installed' }
$path = (Get-ItemProperty HKCU:\Environment).Path
if ($path -split ';' -contains $dir) { throw "still on PATH: $path" }
foreach ($k in 'magnet', 'torust', 'torust.torrent') { if (Test-Path "HKCU:\Software\Classes\$k") { throw "$k left behind" } }
if (Test-Path "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\torust.lnk") { throw 'shortcut left behind' }
'uninstalled OK'
