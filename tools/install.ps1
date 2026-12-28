# Install macime from this project folder, for whoever works on it. Everybody else gets the installer
# that tools\release.ps1 makes, which needs nothing of what is here.
#
#   powershell -ExecutionPolicy Bypass -File D:\开发\输入法\tools\install.ps1
#
# What it does:
#   1. Copies macime_tsf.dll, macime-server.exe and macime-settings.exe from target\release into installed\.
#      (A DLL still loaded by running apps is renamed aside, not overwritten.)
#   2. Lets Store apps read that folder, so the input method works in them too.
#   3. Registers the DLL with Windows: one administrator prompt (regsvr32). Skipped when it is
#      already registered at this place, so updating asks for nothing.
#   4. Adds "macime 拼音" to your input methods, starts the server, and starts it at sign-in.
#   5. Puts "macime 设置" in the Start menu.
# Nothing is downloaded and nothing is sent anywhere.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$src = Join-Path $root 'target\release'
$dst = Join-Path $root 'installed'
$dll = Join-Path $dst 'macime_tsf.dll'
$exe = Join-Path $dst 'macime-server.exe'

$settings = Join-Path $dst 'macime-settings.exe'
foreach ($f in 'macime_tsf.dll', 'macime-server.exe', 'macime-settings.exe') {
    if (-not (Test-Path (Join-Path $src $f))) { throw "missing $src\${f}: build first (cargo build --release)" }
}
New-Item -ItemType Directory -Force $dst | Out-Null

# Without the compiled dictionaries there would be no candidates at all.
if (-not (Test-Path (Join-Path $root 'data\user\build\mi_quanpin.schema.yaml'))) {
    Write-Host 'Compiling the dictionaries...'
    & (Join-Path $src 'cli.exe') deploy
    if ($LASTEXITCODE) { throw 'could not compile the dictionaries: are data\shared and third_party there?' }
}

# Replace our own programs only if they changed: typing stops working while the server is away.
# An application may start the server again before the copy, so try more than once.
foreach ($p in 'macime-server', 'macime-settings') {
    $from = Join-Path $src "$p.exe"
    $to = Join-Path $dst "$p.exe"
    if ((Test-Path $to) -and (Get-FileHash $from).Hash -eq (Get-FileHash $to).Hash) { continue }
    for ($i = 1; ; $i++) {
        Get-Process $p -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$root*" } | Stop-Process -Force -PassThru | Wait-Process -Timeout 5
        try { Copy-Item $from $to -Force; break }
        catch { if ($i -ge 5) { throw } }
    }
}

if (Test-Path $dll) {
    try { Remove-Item $dll -Force }
    catch {
        # Loaded in some application: move it aside; it is deleted on a later install.
        Rename-Item $dll ("macime_tsf.old-{0}.dll" -f (Get-Date -Format 'yyyyMMddHHmmss'))
    }
}
Get-ChildItem $dst -Filter '*.old-*' | ForEach-Object { try { Remove-Item $_.FullName -Force } catch {} }
Copy-Item (Join-Path $src 'macime_tsf.dll') $dll

# ALL APPLICATION PACKAGES: read and execute, so sandboxed (Store) apps can load the DLL.
& icacls $dst /grant '*S-1-15-2-1:(OI)(CI)RX' /T /Q | Out-Null

$clsid = '{BAEA65C5-5A50-4064-A2A6-8092DF0B7086}'
$at = (Get-ItemProperty "Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Classes\CLSID\$clsid\InprocServer32" -ErrorAction SilentlyContinue).'(default)'
if ($at -ne $dll -or -not (Test-Path "HKLM:\SOFTWARE\Microsoft\CTF\TIP\$clsid\LanguageProfile")) {
    Write-Host 'Registering with Windows (an administrator prompt will appear)...'
    $p = Start-Process regsvr32.exe -ArgumentList '/s', "`"$dll`"" -Verb RunAs -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "regsvr32 failed with exit code $($p.ExitCode)" }
}

$e = Start-Process $exe -ArgumentList '--enable' -Wait -PassThru
if ($e.ExitCode -ne 0) { throw 'could not add macime to your input methods' }

New-ItemProperty -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'macime' -Value "`"$exe`"" -PropertyType String -Force | Out-Null
Start-Process $exe

$lnk = (New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path ([Environment]::GetFolderPath('Programs')) 'macime 设置.lnk'))
$lnk.TargetPath = $settings
$lnk.WorkingDirectory = $dst
$lnk.Save()

# It loads for a moment; if it cannot, it writes down why and ends.
$pipe = 'macime.{0}' -f (Get-Process -Id $PID).SessionId
for ($i = 0; -not ([IO.Directory]::GetFiles('\\.\pipe\') -match ('\\' + [regex]::Escape($pipe) + '$')); $i++) {
    if ($i -ge 50) { throw "the server does not run: $(Get-Content (Join-Path $root 'data\user\trouble.txt') -Encoding UTF8 -ErrorAction SilentlyContinue)" }
    Start-Sleep -Milliseconds 200
}
Write-Host 'Installed. Switch to "macime 拼音" with Win+Space.'
