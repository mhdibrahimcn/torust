# Build the installer: make-setup.ps1 -Exes <dir with torust.exe + torust-gui.exe> -Version 0.2.1 -Out dist
param([Parameter(Mandatory)] [string] $Exes, [Parameter(Mandatory)] [string] $Version, [string] $Out = 'dist')
$ErrorActionPreference = 'Stop'
foreach ($f in 'torust.exe', 'torust-gui.exe') { if (-not (Test-Path (Join-Path $Exes $f))) { throw "missing $Exes\$f" } }
$iscc = (Get-Command iscc -ErrorAction SilentlyContinue).Source
if (-not $iscc) { $iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" }
if (-not (Test-Path $iscc)) {
    choco install innosetup --no-progress -y | Out-Null
    $iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
}
New-Item -ItemType Directory -Force $Out | Out-Null
$exesFull = (Resolve-Path $Exes).Path
$outFull = (Resolve-Path $Out).Path
& $iscc /Qp "/DAppVersion=$Version" "/DSrc=$exesFull" "/O$outFull" (Join-Path $PSScriptRoot 'torust.iss')
if ($LASTEXITCODE -ne 0) { throw "iscc failed: $LASTEXITCODE" }
Get-ChildItem $outFull -Filter 'torust-setup-*.exe'
