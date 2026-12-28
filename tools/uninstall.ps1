# Remove macime from Windows. Your typing data (data\user) is kept; delete it yourself if wanted.
#
#   powershell -ExecutionPolicy Bypass -File D:\开发\输入法\tools\uninstall.ps1
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$dst = Join-Path $root 'installed'
$dll = Join-Path $dst 'macime_tsf.dll'
$exe = Join-Path $dst 'macime-server.exe'

if (Test-Path $exe) { Start-Process $exe -ArgumentList '--disable' -Wait | Out-Null }
Remove-ItemProperty -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'macime' -ErrorAction SilentlyContinue
if (Test-Path $dll) {
    Write-Host 'Unregistering (an administrator prompt will appear)...'
    $p = Start-Process regsvr32.exe -ArgumentList '/s', '/u', "`"$dll`"" -Verb RunAs -Wait -PassThru
    if ($p.ExitCode -ne 0) { Write-Warning "regsvr32 /u exit code $($p.ExitCode)" }
}
Remove-Item (Join-Path ([Environment]::GetFolderPath('Programs')) 'macime 设置.lnk') -ErrorAction SilentlyContinue
Get-Process macime-server, macime-settings -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$root*" } | Stop-Process -Force
Write-Host 'Removed. Apps that still have the DLL loaded let go of it when they restart; the installed folder can then be deleted.'
