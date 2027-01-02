# Builds the program and runs the tests that need no graphics card, as on GitHub's machines, which have none.
#   powershell -ExecutionPolicy Bypass -File tools/checks.ps1 [-Quick] [-Minutes 15] [-Fresh [-Version v1.2.3]]
# The graphics card is kept out of reach, so this takes nothing of it here either. What needs it is counted, not run.
# -Quick leaves out the slowest of the other tests.
# A test program that finishes no test for 15 minutes (-Minutes) hangs: it is ended, the tests it was at are named, and that
# is a failure. Counted from the last test and not from the start, as all tests together take that long on a slow machine.
# -Fresh is for before a version goes out: it checks what is committed, not the files as they lie here, in a new clone with
# the line ends that git gives on GitHub's Windows. -Version names a tag or a branch; if not given, it is what is checked out.
# The clone is target/fresh. What was built in it stays for the next time, and the folder can be deleted.
param([switch] $Quick, [double] $Minutes = 15, [switch] $Fresh, [string] $Version)
$ErrorActionPreference = 'Stop'
if ($Version -and -not $Fresh) { throw '-Version goes with -Fresh.' }
if ($Fresh) {
    $folder = Split-Path $PSScriptRoot
    $clone = Join-Path $folder 'target/fresh'
    $new = "$clone.new"
    if (Test-Path $new) { Remove-Item -Recurse -Force $new }
    $which = @(if ($Version) { '--branch', $Version })
    # Through an address and not a path, or git would not take only the newest commit.
    & git -c advice.detachedHead=false clone --quiet --depth 1 --config core.autocrlf=true @which "file://$($folder.Replace('\', '/'))" $new
    if ($LASTEXITCODE -ne 0) { throw 'Cloning failed.' }
    if (Test-Path "$clone/target") { Move-Item "$clone/target" "$new/target" }
    if (Test-Path $clone) { Remove-Item -Recurse -Force $clone }
    Move-Item $new $clone
    "Checking $(& git -C $clone log -1 '--format=%h %s')"
    $env:CARGO_INCREMENTAL = '0'
    $began = Get-Date
    # The script of that version, as on GitHub.
    & powershell -NoProfile -ExecutionPolicy Bypass -File "$clone/tools/checks.ps1" @(if ($Quick) { '-Quick' }) @(if ($PSBoundParameters.ContainsKey('Minutes')) { '-Minutes', $Minutes })
    $exit = $LASTEXITCODE
    "$(if ($exit) { 'FAILED' } else { 'All well' }) after $([math]::Round(((Get-Date) - $began).TotalMinutes, 1)) minutes."
    exit $exit
}
$env:EINSTAR_CARD_MB = 'none'
$env:VK_LOADER_DRIVERS_DISABLE = '*'
# What a test says that had no card: our own words, and those of wgpu.
$noCard = 'not tested|not compared: processor|graphics card could not be opened|RequestAdapterError|NotFound \{ ?active_backends'
# Each takes about a minute or more.
$slow = if ($Quick) {
    'tells_good_from_spoiled', 'doubtful_ones', 'exposure_does_not_swing', 'paper_will_do', 'finds_the_cameras', 'parts_are_the_same'
} else { @() }

function Invoke-Cargo([string] $line) {
    cmd /c "cargo $line"
    if ($LASTEXITCODE -ne 0) { throw "cargo $line failed." }
}

# What is in the file so far, also while it is still written.
function Read-Log {
    $file = [IO.File]::Open($log, 'Open', 'Read', 'ReadWrite')
    try { [IO.StreamReader]::new($file).ReadToEnd().Replace("`r`n", "`n") } finally { $file.Dispose() }
}

# Ends the test program that cargo runs, and only that: cargo then goes on with the next.
function Stop-TestProgram($job) {
    $all = @(Get-CimInstance Win32_Process | Where-Object { $_.CreationDate -ge $job.StartTime.AddSeconds(-1) })
    $ours = @($job.Id)
    $found = @()
    for ($i = 0; $i -lt $ours.Count; $i++) {
        foreach ($p in $all) {
            if ($p.ParentProcessId -ne $ours[$i] -or $ours -contains $p.ProcessId) { continue }
            if ($p.Name -match '^(cmd|cargo|rustup|conhost)\.exe$') { $ours += $p.ProcessId } else { $found += $p.ProcessId }
        }
    }
    if (-not $found) { $found = @($job.Id) }
    foreach ($id in $found) { cmd /c "taskkill /F /T /PID $id > nul 2>&1" }
}

Push-Location (Split-Path $PSScriptRoot)
$log = [IO.Path]::GetTempFileName()
try {
    Invoke-Cargo 'build --release --locked'
    Invoke-Cargo 'test --release --locked --no-run'
    $wrong = @()
    $passed = 0
    $untested = @()
    foreach ($project in 'Cargo.toml', 'exstar-files/Cargo.toml') {
        $skip = ($slow | ForEach-Object { "--skip $_" }) -join ' '
        # Through a file: PowerShell would make errors of what cargo says on the way.
        $line = "cargo test --release --manifest-path $project $(if ($project -ne "Cargo.toml") { "--target-dir target/exstar-files" }) --no-fail-fast -- --show-output --test-threads=$env:NUMBER_OF_PROCESSORS $skip > `"$log`" 2>&1"
        $job = Start-Process cmd -ArgumentList "/c `"$line`"" -NoNewWindow -PassThru
        $null = $job.Handle # Without this there is no exit code later.
        $hung = @{}
        $size = -1
        while (-not $job.WaitForExit(2000)) {
            $now = (Read-Log).Length
            if ($now -ne $size) { $size = $now; $since = Get-Date; continue }
            if (((Get-Date) - $since).TotalMinutes -lt $Minutes) { continue }
            $begun = [regex]::Matches((Read-Log), '(?m)^ +((?:Running |Doc-tests ).*)$')
            if ($begun.Count) { $hung[$begun[$begun.Count - 1].Groups[1].Value] = $true }
            Stop-TestProgram $job
            $since = Get-Date
        }
        $exit = $job.ExitCode
        $text = Read-Log
        $programs = @([regex]::Split($text, '(?m)^ +(?=Running |Doc-tests )') | Select-Object -Skip 1)
        if (-not $programs.Count) { $text; throw "No tests ran for $project." }
        $failed = 0
        foreach ($program in $programs) {
            $name = ($program -split "`n")[0]
            if ($hung[$name]) {
                $done = @([regex]::Matches($program, '(?m)^test (\S+)(?: - should panic)? \.\.\. ') | ForEach-Object { $_.Groups[1].Value })
                $open = @([regex]::Matches($program, '(?m)^test (\S+)(?: - should panic)? has been running for over') |
                    ForEach-Object { $_.Groups[1].Value } | Where-Object { $done -notcontains $_ })
                $of = [regex]::Match($program, '(?m)^running (\d+) tests?$').Groups[1].Value
                $wrong += "$name was ended: $($done.Count) of $of tests were done, and for $Minutes minutes no other. " +
                    "Not finished: $($open -join ', ')"
                continue
            }
            if ($program -notmatch '(?m)^test result: ') {
                $wrong += "$name ended before its tests were done"
                $program
                continue
            }
            $said = @{}
            foreach ($m in [regex]::Matches($program, '(?ms)^---- (\S+) stdout ----\n(.*?)(?=^---- \S+ stdout ----$|^successes:$|^failures:$|^test result: )')) {
                $said[$m.Groups[1].Value] = $m.Groups[2].Value
            }
            foreach ($m in [regex]::Matches($program, '(?m)^test (\S+)(?: - should panic)? \.\.\. (ok|FAILED)$')) {
                $test = $m.Groups[1].Value
                if ($m.Groups[2].Value -eq 'FAILED') { $failed++ }
                if ($said[$test] -match $noCard) { $untested += $test }
                elseif ($m.Groups[2].Value -eq 'ok') { $passed++ }
                else { $wrong += $test; "---- $test"; $said[$test] }
            }
        }
        # Anything else that went wrong must not pass for a missing card.
        if ($exit -ne 0 -and -not $failed -and -not $wrong.Count) { $text; throw "cargo test failed for $project." }
    }
    ''
    "$passed passed, $($wrong.Count) failed. $($untested.Count) need a graphics card and were not tested:"
    $untested | Sort-Object | ForEach-Object { "  $_" }
    if ($slow) { "Left out as slow: $($slow -join ', ')" }
    if ($wrong.Count) { 'Failed:'; $wrong | ForEach-Object { "  $_" }; exit 1 }
    if (-not $passed) { throw 'No test passed.' }
    # cargo's own answer is an error when a test had no card, and GitHub would take that one.
    exit 0
} finally {
    Remove-Item $log
    Pop-Location
}
