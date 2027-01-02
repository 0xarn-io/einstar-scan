# Makes the GitHub release of a version that is installed, committed, tagged and pushed.
#
#   powershell -ExecutionPolicy Bypass -File tools/release.ps1 0.5.6            packs and shows, changes nothing on GitHub
#   powershell -ExecutionPolicy Bypass -File tools/release.ps1 0.5.6 -Create    the same, then makes the release
#
#   -NotesOnly      a release without a program
#   -Jobs N         how many parts to build at the same time, 6 if not given
#
# The notes are the version's section of CHANGELOG.md. Everything else is taken from the tag, and the program is built from
# it anew, which takes some minutes: for other computers, so without needing Microsoft's runtime library, and without the
# names of this computer's folders in it. The installed program and the usual target folder are not touched.
# A release is as public as its repository; what it shows before says which that is. It stops when the tag is not on
# GitHub, when the release is already there, and when the built program is of another version, needs the runtime library,
# or names the user's folder.
param(
    [Parameter(Mandatory, Position = 0)] [string] $Version,
    [switch] $Create,
    [switch] $NotesOnly,
    [int] $Jobs = 6,
    [string] $Folder,
    [string] $Out
)
$ErrorActionPreference = 'Stop'
$Version = $Version -replace '^v', ''
if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "Not a version: $Version" }
$tag = "v$Version"
# Not as the parameter's default: Windows PowerShell does not know the script's folder there yet.
if (-not $Folder) { $Folder = Split-Path $PSScriptRoot }
$Folder = (Resolve-Path $Folder).Path
if (-not $Out) { $Out = Join-Path $Folder 'target/releases' }
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath((Join-Path $Out $tag))
$utf8 = New-Object Text.UTF8Encoding $false
$name = "einstar-scan-$Version-windows-x64"

function Invoke-Checked([string] $what, [scriptblock] $run) {
    $answer = & $run
    if ($LASTEXITCODE -ne 0) { throw "$what failed." }
    $answer
}

# Runs cargo on the files in $tree, for other computers.
function Invoke-Cargo([string] $tree, [string] $target, [string] $line) {
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    # Where two fit, the later one counts.
    $flags = @('-Ctarget-feature=+crt-static') + (@(
        @($env:USERPROFILE, 'home'), @($cargoHome, 'cargo'), @($target, 'target'), @($tree, 'einstar-scan')
    ) | ForEach-Object { "--remap-path-prefix=$($_[0])=$($_[1])" })
    $before = $env:CARGO_ENCODED_RUSTFLAGS
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char] 0x1f
    Push-Location $tree
    try {
        # With the target named, the flags are for the program and not for what only helps to build it.
        $line = $line -replace '^\S+', "`$0 --release --locked -j $Jobs -p einstar-probe --target x86_64-pc-windows-msvc --target-dir `"$target`""
        cmd /c "cargo $line 2>&1" | Out-Host
        if ($LASTEXITCODE -ne 0) { throw "cargo $line failed." }
    } finally {
        Pop-Location
        $env:CARGO_ENCODED_RUSTFLAGS = $before
    }
}

# One character for each byte, and back.
$bytewise = [Text.Encoding]::GetEncoding(28591)
# The name of the user's folder where a path has it, as the bytes of a program have it. Windows' own kind of text has a
# zero after each letter.
$name8 = $bytewise.GetString($utf8.GetBytes((Split-Path -Leaf $env:USERPROFILE)))
$userFolder = '(?<=U\0?s\0?e\0?r\0?s\0?(?:[\\/]\0?){1,2})' + (($name8.ToCharArray() | ForEach-Object { [regex]::Escape($_) }) -join '\0?')

# The C code among the packages keeps its full paths for its error texts, whatever the Rust compiler is told. Dashes of
# the same length take the place of the name, so nothing else in the file moves.
function Hide-User([string] $file) {
    $text = $bytewise.GetString([IO.File]::ReadAllBytes($file))
    $text = [regex]::Replace($text, $userFolder, { param($m) $m.Value -replace '[^\0]', '-' }, 'IgnoreCase')
    [IO.File]::WriteAllBytes($file, $bytewise.GetBytes($text))
}

# Nothing that goes out may name the folder of whoever built it.
function Confirm-Nameless([string] $dir) {
    foreach ($file in Get-ChildItem -Recurse -File -LiteralPath $dir) {
        $text = $bytewise.GetString([IO.File]::ReadAllBytes($file.FullName))
        if ([regex]::IsMatch($text, $userFolder, 'IgnoreCase')) { throw "$($file.Name) names the user's folder." }
    }
}

Push-Location $Folder
try {
    $about = (Invoke-Checked 'Asking GitHub about the repository' { gh repo view --json nameWithOwner,visibility }) | ConvertFrom-Json
    $repo = $about.nameWithOwner

    $here = Invoke-Checked "Looking for the tag $tag" { git rev-parse --verify --quiet "refs/tags/$tag^{commit}" }
    # An annotated tag has a second line, which names the commit.
    $there = @(Invoke-Checked 'Asking GitHub for the tag' { git ls-remote --tags origin "refs/tags/$tag" "refs/tags/$tag^{}" })
    if (-not $there.Count) { throw "$tag is not on GitHub. Push it first." }
    if (($there[-1] -split '\s+')[0] -ne $here) { throw "$tag is another commit on GitHub than here." }

    # Drafts are in this list, too: one is left behind when an upload breaks off.
    $releases = Invoke-Checked 'Asking GitHub for the releases' { gh release list -R $repo --limit 1000 --json tagName,isDraft }
    $old = @(($releases | ConvertFrom-Json) | Where-Object tagName -eq $tag)
    if ($old.Count) {
        throw "$tag already has a release$(if ($old[0].isDraft) { ' (a draft)' }). Nothing was made."
    }

    $changes = [IO.File]::ReadAllText((Join-Path $Folder 'CHANGELOG.md'), $utf8).Replace("`r`n", "`n")
    $found = [regex]::Match($changes, "(?ms)^## $([regex]::Escape($Version)) \((?<date>[^)\n]+)\)\n(?<text>.*?)(?=^## |\z)")
    if (-not $found.Success) { throw "CHANGELOG.md has no section '## $Version (date)'." }

    if (Test-Path $Out) { Remove-Item -Recurse -Force $Out }
    [void] (New-Item -ItemType Directory $Out)

    $notes = "Version of $($found.Groups['date'].Value).`n`n$($found.Groups['text'].Value.Trim())`n"
    $assets = @()
    if ($NotesOnly) {
        $notes += "`nThis release has no built program. The source code of the version is attached by GitHub.`n"
    } else {
        $pack = Join-Path $Out $name
        $tree = Join-Path $Out 'tree'
        [void] (New-Item -ItemType Directory $pack, $tree)
        $tar = Join-Path $env:SystemRoot 'System32/tar.exe'
        [void] (Invoke-Checked 'Reading the version' { git archive --format=tar -o "$Out/tree.tar" $tag })
        [void] (Invoke-Checked 'Unpacking the version' { & $tar -xf "$Out/tree.tar" -C $tree })

        $target = Join-Path $Out 'target'
        $program = Join-Path $pack 'einstar-probe.exe'
        Invoke-Cargo $tree $target 'build'
        Copy-Item -LiteralPath (Join-Path $target 'x86_64-pc-windows-msvc/release/einstar-probe.exe') $program
        Hide-User $program
        $says = & $program --version
        if ($says -ne "einstar-probe $Version") { throw "The built program says '$says', not version $Version." }
        if ([Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($program)) -match 'VCRUNTIME140') { throw 'The built program needs VCRUNTIME140.dll.' }
        foreach ($file in 'README.md', 'CHANGELOG.md', 'NOTICE', 'DISCLAIMER.md', 'SECURITY.md', 'LICENSE', 'LICENSE-MIT', 'LICENSE-APACHE') {
            if (Test-Path "$tree/$file") { Copy-Item "$tree/$file" $pack }
        }
        # What the README links to; the survey of other programs is for us.
        if (Test-Path "$tree/docs") { Copy-Item -Recurse -Exclude 'feature-survey.md' "$tree/docs" $pack }
        & (Join-Path $PSScriptRoot 'licences.ps1') -Folder $tree -Out (Join-Path $pack 'THIRD-PARTY-LICENSES.txt')
        # Without it a double click would only list the scanner. The scans are kept beside the program.
        [IO.File]::WriteAllText((Join-Path $pack 'Start Einstar Scan.cmd'), "@cd /d `"%~dp0`"`r`n@start `"`" einstar-probe.exe --app`r`n")
        Confirm-Nameless $pack
        $zip = Join-Path $Out "$name.zip"
        [void] (Invoke-Checked 'Packing' { & $tar -a -cf $zip -C $Out $name })
        $zips = @($zip)

        # The same once more, with a recording of a made-up part for who has no scanner. Versions before 0.6.13 have none.
        $trial = "einstar-scan-$Version-try-without-a-scanner"
        $making = 'a_recording_to_try_without_a_scanner'
        if (Select-String -Quiet -SimpleMatch $making "$tree/crates/einstar-probe/src/demo.rs") {
            $pack = Join-Path $Out $trial
            Copy-Item -Recurse (Join-Path $Out $name) $pack
            $before = $env:EINSTAR_DEMO
            $env:EINSTAR_DEMO = Join-Path $pack 'example'
            try { Invoke-Cargo $tree $target "test -- --ignored $making" } finally { $env:EINSTAR_DEMO = $before }
            # cargo is content, too, when it finds no such test.
            if (-not (Test-Path "$pack/example/recording/stream.json")) { throw 'The recording was not made.' }
            # Scans, settings and port of its own, so that nothing of it gets among real scans. 8327 is the phone's (docs/addon.md).
            [IO.File]::WriteAllText((Join-Path $pack 'Try Without a Scanner.cmd'), "@cd /d `"%~dp0`"`r`n@start `"`" einstar-probe.exe --app --replay example\recording --scans example\scans --port 8337`r`n")
            Confirm-Nameless $pack
            $zips += Join-Path $Out "$trial.zip"
            [void] (Invoke-Checked 'Packing' { & $tar -a -cf $zips[1] -C $Out $trial })
        }
        Remove-Item -Recurse -Force $tree, $target, "$Out/tree.tar"

        $sums = Join-Path $Out 'SHA256SUMS.txt'
        $lines = $zips | ForEach-Object { "$((Get-FileHash -Algorithm SHA256 -LiteralPath $_).Hash.ToLower())  $(Split-Path -Leaf $_)`n" }
        [IO.File]::WriteAllText($sums, -join $lines)
        $assets = $zips + $sums
        $notes += @"

## To start it

Unzip ``$name.zip`` into a folder of its own and open ``Start Einstar Scan.cmd``. Your scans are kept in ``scans`` beside it.
For Windows 11 and a graphics card with Vulkan; the scanner needs the WinUSB driver, see the README in it.

- The program is not signed. Windows may say "Windows protected your PC": **More info**, then **Run anyway**. Do that only
  with a file from this page whose checksum is right: ``Get-FileHash $name.zip`` must give the one in ``SHA256SUMS.txt``.
"@.Replace("`r`n", "`n") + "`n"
        if ($zips.Count -gt 1) {
            $notes += @"

## No scanner?

``$trial.zip`` is the same program with a recording of a made-up part. Unzip it and open ``Try Without a Scanner.cmd``: you
scan the part as if a scanner were connected. It needs the same graphics card. The README in it says what to press.
"@.Replace("`r`n", "`n") + "`n"
        }
    }
    # GitHub keeps the line breaks of a release's text, so wrapped lines are joined.
    $notes = [regex]::Replace($notes, '(?<=\S)\n *(?=[^\s\-#])', ' ')
    $notesFile = Join-Path $Out 'notes.md'
    [IO.File]::WriteAllText($notesFile, $notes, $utf8)

    $newest = Invoke-Checked 'Listing the tags' { git tag --list 'v*' } | ForEach-Object { [version] $_.Substring(1) } | Sort-Object | Select-Object -Last 1
    $latest = ([version] $Version -eq $newest).ToString().ToLower()

    ''
    "Release:  Einstar Scan $Version, for the tag $tag ($($here.Substring(0, 7)))"
    "In:       $repo, which is $(if ($about.visibility -eq 'PUBLIC') { 'PUBLIC: anybody can download this' } else { $about.visibility.ToLower() })"
    "Latest:   $latest"
    if ($assets.Count) { foreach ($a in $assets) { "File:     $a  ($([math]::Round((Get-Item $a).Length / 1MB, 1)) MB)" } } else { 'File:     none, notes only' }
    "Notes:    $notesFile"
    ''
    $notes
    if (-not $Create) {
        'Nothing was made on GitHub. With -Create it will be.'
        return
    }
    Invoke-Checked 'Making the release' {
        gh release create $tag @assets -R $repo --verify-tag --title "Einstar Scan $Version" --notes-file $notesFile "--latest=$latest"
    }
} finally { Pop-Location }
