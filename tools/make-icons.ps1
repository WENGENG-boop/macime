# Redraw the icons and compile them into assets\macime.res, which the programs link.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$assets = Join-Path $root 'assets'
& (Join-Path $root 'target\release\make-icons.exe') $assets
$rc = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\rc.exe' | Sort-Object FullName | Select-Object -Last 1
Push-Location $assets
try { & $rc.FullName /nologo /fo macime.res macime.rc } finally { Pop-Location }
