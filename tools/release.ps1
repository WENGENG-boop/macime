# Make the installers of macime, and with -Publish put them on GitHub as a release, where the copies
# people have installed look for updates.
#
#   1. Raise the version in Cargo.toml, commit and push.
#   2. tools\release.ps1                                     builds and checks; publishes nothing
#   3. tools\release.ps1 -Publish -Notes '...', '...'        the same, and then publishes it
#      With -Draft too it is only put there, for you alone to see; publish it on its page.
#
# The notes are what people see in the settings window before they update: at most four short lines.
#
# Two installers come out, in target\dist\out:
#   macime-setup-<version>.exe             everything
#   macime-update-<version>-<data>.exe     the programs only. <data> stands for the dictionaries and
#                                          models; copies that have others get the first one.
param(
    [switch]$Publish,
    [switch]$Draft,
    [string[]]$Notes = @(),
    # The folder that has data and third_party.
    [string]$From = (Split-Path -Parent $PSScriptRoot),
    # For tests: installers that go into a folder of the user and register nothing.
    [switch]$Test
)
$ErrorActionPreference = 'Stop'
$repo = 'WENGENG-boop/macime'
$root = Split-Path -Parent $PSScriptRoot
$dist = Join-Path $root 'target\dist'
$stage = Join-Path $dist 'stage'
$out = Join-Path $dist 'out'
$iscc = Join-Path $From 'third_party\innosetup\ISCC.exe'
$version = [regex]::Match([IO.File]::ReadAllText("$root\Cargo.toml"), '(?m)^version = "(\d+\.\d+\.\d+)"').Groups[1].Value
if (-not $version) { throw 'no version in Cargo.toml' }
if (-not (Test-Path $iscc)) { throw "missing ${iscc}: Inno Setup 7, installed with /PORTABLE=1 /CURRENTUSER" }
if ($Publish -and $Test) { throw 'a test is not published' }

if ($Publish) {
    if (-not $Notes) { throw 'say with -Notes what is new' }
    $git = (Get-Command git -ErrorAction SilentlyContinue).Source
    if (-not $git) { $git = (Get-ChildItem "$env:LOCALAPPDATA\GitHubDesktop\app-*\resources\app\git\cmd\git.exe" | Sort-Object LastWriteTime | Select-Object -Last 1).FullName }
    # What people get is what is in the repository.
    if (& $git -C $root status --porcelain --untracked-files=no) { throw 'there are changes that are not committed' }
    $commit = & $git -C $root rev-parse HEAD
    & $git -C $root fetch -q origin
    if (-not (& $git -C $root branch -r --contains $commit)) { throw 'the last commit is not pushed' }
    if (gh release list -R $repo --json tagName --jq '.[].tagName' | Where-Object { $_ -eq "v$version" }) { throw "v$version is out already: raise the version in Cargo.toml" }
}

function Invoke-Step([string]$what, [scriptblock]$do) {
    $t = [Diagnostics.Stopwatch]::StartNew()
    & $do
    '{0,-34} {1,5:N1} s' -f $what, $t.Elapsed.TotalSeconds
}

# Programs that need nothing else on the computer, and do not tell where they were built.
Invoke-Step 'programs and tests' {
    $flags = '-Ctarget-feature=+crt-static', '-Clink-arg=/PDBALTPATH:%_PDB%', "--remap-path-prefix=$root=macime", "--remap-path-prefix=$env:USERPROFILE\.cargo=cargo", "--remap-path-prefix=$env:USERPROFILE\.rustup=rustup"
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]0x1f
    $env:CARGO_TARGET_DIR = "$dist\build"
    Push-Location $root
    try {
        cmd /c 'cargo build --release -q -p tsf -p cli -p ui --lib --bins 2>&1'
        if ($LASTEXITCODE) { throw 'the build failed' }
        cmd /c 'cargo test --release -q -p engine -p ipc -p ui -p tsf 2>&1' | Select-String 'FAILED|panicked|error'
        if ($LASTEXITCODE) { throw 'a test failed' }
    } finally {
        Pop-Location
        Remove-Item Env:CARGO_ENCODED_RUSTFLAGS, Env:CARGO_TARGET_DIR
    }
}
$built = "$dist\build\release"

Invoke-Step 'files' {
    New-Item -ItemType Directory -Force $out, "$stage\licenses" | Out-Null
    # /MIR: nothing of an earlier release stays. The sources of the dictionaries stay at home, the
    # compiled ones go.
    robocopy "$From\data\shared" "$stage\data\shared" /MIR /XD cn_dicts /XF rime_ice.dict.yaml 'mi_bench_*' /NJH /NJS /NDL /NFL /NP | Out-Null
    if ($LASTEXITCODE -ge 8) { throw 'could not copy data\shared' }
    # But the single characters by reading, which the model's own search reads (engine beam.rs):
    # beside the programs, so that the update with programs only brings it.
    Copy-Item "$From\data\shared\cn_dicts\8105.dict.yaml" $stage -Force
    robocopy "$From\data\user\build" "$stage\data\build" /MIR /XF 'mi_bench_*' /NJH /NJS /NDL /NFL /NP | Out-Null
    if ($LASTEXITCODE -ge 8) { throw 'could not copy data\user\build' }
    # The models. Copy-Item stops if one is not there; robocopy would not say so.
    foreach ($f in 'lm\evil-1.q8_0.gguf', 'en\predict.bin') {
        $to = Split-Path -Parent "$stage\data\$f"
        if (Test-Path $to) { Remove-Item $to -Recurse -Force }
        New-Item -ItemType Directory $to | Out-Null
        Copy-Item "$From\data\$f" $to
    }
    foreach ($f in 'macime_tsf.dll', 'macime-server.exe', 'macime-settings.exe') { Copy-Item "$built\$f" $stage -Force }
    Copy-Item "$From\third_party\librime\dist\lib\rime.dll" $stage -Force
    Copy-Item "$PSScriptRoot\licenses\*" "$stage\licenses" -Force
    Copy-Item "$PSScriptRoot\..\LICENSE" "$stage\licenses\macime-MITNC-1.1.txt" -Force
    Copy-Item "$From\data\shared\LICENSE-rime-ice.txt" "$stage\licenses\GPL-3.0.txt" -Force
    Copy-Item "$From\third_party\evil-1\LICENSE" "$stage\licenses\CC-BY-SA-4.0.txt" -Force
}

Invoke-Step 'does it type, for a new user?' {
    $env:MACIME_ROOT = $stage
    try {
        $said = & "$built\cli.exe" keys jintian | Out-String
        # The first candidate; compared by number because the console may not show Chinese.
        if ($LASTEXITCODE -or $said -notmatch '\[1 \S+\]') { throw "the files to be installed do not work: $said" }
        # Without its model the engine still types, only worse: ask for the model itself.
        $said = & "$built\cli.exe" lmscore 1 2 3 | Out-String
        if ($LASTEXITCODE -or $said -notmatch '2=-?\d') { throw "the model does not load: $said" }
    } finally { Remove-Item Env:MACIME_ROOT }
    # What cli learned from that. It must not go to anybody, nor into the name below.
    Remove-Item "$stage\data\bench" -Recurse -Force -ErrorAction SilentlyContinue
}
$odd = Get-ChildItem "$stage\data" | Where-Object { $_.Name -notin 'shared', 'build', 'lm', 'en', 'version.txt' }
if ($odd) { throw "not to be installed: $($odd.FullName)" }

# The name of these dictionaries and models: made from what is in them.
$list = Get-ChildItem "$stage\data" -Recurse -File | Where-Object Name -ne 'version.txt' | Sort-Object FullName
$sums = ($list | ForEach-Object { $_.FullName.Substring($stage.Length) + ' ' + (Get-FileHash $_.FullName).Hash }) -join "`n"
$sha = [Security.Cryptography.SHA256]::Create()
$data = -join ($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($sums))[0..3] | ForEach-Object { $_.ToString('x2') })
[IO.File]::WriteAllText("$stage\data\version.txt", $data)

foreach ($f in 'macime_tsf.dll', 'macime-server.exe', 'macime-settings.exe') {
    $raw = [IO.File]::ReadAllBytes("$stage\$f")
    $text = [Text.Encoding]::UTF8.GetString($raw)
    foreach ($bad in 'vcruntime140.dll', $env:USERPROFILE, $root) { if ($text.IndexOf($bad, [StringComparison]::OrdinalIgnoreCase) -ge 0) { throw "$f contains $bad" } }
}

Invoke-Step 'installers' {
    $common = "/Qp", "/DVersion=$version", "/DData=$data", "/DStage=$stage", "/DOut=$out"
    if ($Test) { $common += '/DTest' }
    $runs = foreach ($more in @(), @('/DSmall')) {
        $line = ($common + $more + "$PSScriptRoot\setup.iss" | ForEach-Object { "`"$_`"" }) -join ' '
        Start-Process $iscc -ArgumentList $line -NoNewWindow -PassThru -RedirectStandardOutput "$dist\iscc$($more.Count).txt" -RedirectStandardError "$dist\iscc$($more.Count).err"
    }
    foreach ($r in $runs) { $null = $r.Handle; $r.WaitForExit() }
    foreach ($i in 0, 1) { if ($runs[$i].ExitCode) { throw ((Get-Content "$dist\iscc$i.err", "$dist\iscc$i.txt") -join "`n") } }
}
$files = "$out\macime-setup-$version.exe", "$out\macime-update-$version-$data.exe"
$files | ForEach-Object { '{0}  {1:N1} MB' -f $_, ((Get-Item $_).Length / 1MB) }

if ($Publish) {
    $text = ($Notes | ForEach-Object { "- $_" }) -join "`n"
    $notesFile = "$dist\notes.md"
    [IO.File]::WriteAllText($notesFile, $text)
    # A draft until all is there: nobody is offered half a release.
    gh release create "v$version" @files -R $repo --draft --target $commit --title "macime $version" --notes-file $notesFile
    if ($LASTEXITCODE) { throw 'could not make the release' }
    $there = gh release view "v$version" -R $repo --json assets | ConvertFrom-Json
    foreach ($f in $files) {
        $a = $there.assets | Where-Object name -eq (Split-Path -Leaf $f)
        if ($a.digest -ne ('sha256:' + (Get-FileHash $f).Hash.ToLower())) { throw "$f did not arrive whole; the release is still a draft" }
    }
    if ($Draft) { "a draft: https://github.com/$repo/releases"; return }
    gh release edit "v$version" -R $repo --draft=false --latest
    "published: https://github.com/$repo/releases/tag/v$version"
}
