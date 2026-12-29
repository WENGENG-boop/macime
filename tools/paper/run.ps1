# Runs systems over a test set, a few processes side by side, and joins what they wrote.
#   run.ps1 -Set dev -Systems rime,full,lm -Ways full,initial [-Name x] [-Rows 300] [-Env MACIME_CUT=2]
# Predictions go to data\paper\pred\<set>\<system><name>.<way>.tsv; made again only with -Force.
param(
    [string]$Set = 'test',
    [string[]]$Systems = @('rime', 'rime+gram', 'rerank', 'full', 'lm', 'lm-given'),
    [string[]]$Ways = @('full', 'word', 'half', 'initial'),
    [string]$Name = '',
    # Only the first so many rows of every kind of text, and only these kinds.
    [int]$Rows = 0,
    [string[]]$Only = @(),
    [string[]]$Env = @(),
    # One thread each, below normal priority: most of the processor stays free.
    [int]$Processes = 6,
    [switch]$Force,
    # Another build of the command, to compare engines.
    [string]$Build = 'paper'
)
$ErrorActionPreference = 'Stop'
# powershell -File hands "a,b" over as one string.
$Systems, $Ways, $Only = $Systems, $Ways, $Only | ForEach-Object { , @($_ | ForEach-Object { $_ -split ',' }) }
# A value may hold commas (MACIME_WEIGHTS0=0.04,0,...): split only before the next NAME=.
$Env = @($Env | ForEach-Object { $_ -split ',(?=[A-Z_][A-Z0-9_]*=)' })
$root = (Resolve-Path "$PSScriptRoot\..\..").Path
$cli = "$root\target\$Build\release\cli.exe"
$file = "$root\data\paper\$Set.tsv"
$out = "$root\data\paper\pred\$Set"
$part = "$out\part$Name"
New-Item -ItemType Directory -Force $part | Out-Null
if ($Rows -or $Only) {
    $seen = @{}
    $lines = [IO.File]::ReadAllLines($file)
    $some = $lines | Select-Object -Skip 1 | Where-Object {
        $kind = $_.Substring(0, $_.IndexOf('-'))
        $seen[$kind] += 1
        (-not $Only -or $Only -contains $kind) -and (-not $Rows -or $seen[$kind] -le $Rows)
    }
    $file = "$part\some.tsv"
    [IO.File]::WriteAllLines($file, [string[]](@($lines[0]) + $some))
}
$columns = @{ full = 4; word = 5; half = 6; initial = 7 }
$env:MACIME_ROOT = $root
$env:MACIME_THREADS = '1'
foreach ($e in $Env) { $k, $v = $e -split '=', 2; Set-Item "env:$k" $v }

# Small pieces, so that the processes finish together whatever the system.
$pieces = $Processes
$todo = New-Object System.Collections.Queue
$joins = @()
foreach ($s in $Systems) {
    foreach ($w in $Ways) {
        $to = "$out\$s$Name.$w.tsv"
        if ((Test-Path $to) -and -not $Force) { continue }
        $joins += , @($s, $w, $to)
        for ($i = 0; $i -lt $pieces; $i++) { $todo.Enqueue(@($s, $w, $i)) }
    }
}
$running = @()
$clock = [Diagnostics.Stopwatch]::StartNew()
while ($todo.Count -or $running.Count) {
    while ($todo.Count -and $running.Count -lt $Processes) {
        $s, $w, $i = $todo.Dequeue()
        $env:MACIME_TAG = "$Name$w"
        $p = Start-Process $cli -ArgumentList 'predict', $s, "`"$file`"", $columns[$w], "`"$part\$s$Name.$w.$i`"", $i, $pieces -NoNewWindow -PassThru -RedirectStandardError "$part\$s$Name.$w.$i.err"
        $null = $p.Handle
        # Behind whatever the user does meanwhile, typing above all.
        try { $p.PriorityClass = 'BelowNormal' } catch {}
        $running += @{ p = $p; what = "$s$Name.$w.$i" }
    }
    Start-Sleep -Milliseconds 100
    foreach ($r in @($running | Where-Object { $_.p.HasExited })) {
        if ($r.p.ExitCode) { throw "$($r.what): $(Get-Content "$part\$($r.what).err" -Raw)" }
    }
    $running = @($running | Where-Object { -not $_.p.HasExited })
}
foreach ($j in $joins) {
    $s, $w, $to = $j
    foreach ($x in '', '.decoder', '.end', '.sep') {
        $files = 0..($pieces - 1) | ForEach-Object { "$part\$s$Name.$w.$_$x" } | Where-Object { Test-Path $_ }
        if (-not $files) { continue }
        $lines = $files | ForEach-Object { [IO.File]::ReadAllLines($_) }
        $target = if (-not $x) { $to } elseif ($x -ne '.decoder') { "$out\$($x.Substring(1))$Name.$w.txt" } elseif ($env:MACIME_FEATS) { "$out\feats$Name.$w.txt" } else { "$out\decoder$Name.$w.tsv" }
        [IO.File]::WriteAllLines($target, [string[]]$lines)
    }
}
Remove-Item $part -Recurse -Force
"$Set $($Systems -join ',') $($Ways -join ',') $Name $($Env -join ' '): $([int]$clock.Elapsed.TotalSeconds) s"
