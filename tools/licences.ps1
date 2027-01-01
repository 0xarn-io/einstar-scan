# Writes the licences of everything from others that is built into the program into one file, for a release.
#   powershell -ExecutionPolicy Bypass -File tools/licences.ps1 -Out FILE
# It reads Cargo.lock, the packages' own licence files and those in this repository. Changes nothing else.
param(
    [Parameter(Mandatory)] [string] $Out,
    # The repository, or a copy of it at some version.
    [string] $Folder
)
$ErrorActionPreference = 'Stop'
# Not as the parameter's default: Windows PowerShell does not know the script's folder there yet.
if (-not $Folder) { $Folder = Split-Path $PSScriptRoot }
$Folder = (Resolve-Path $Folder).Path
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)
$utf8 = New-Object Text.UTF8Encoding $false
$names = '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE|COPYRIGHT|OFL|UFL)'

$list = [IO.Path]::GetTempFileName()
try {
    Push-Location $Folder
    try {
        # Through cmd, as PowerShell would read the output in another encoding.
        cmd /c "cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc > `"$list`""
        if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed: see above.' }
    } finally { Pop-Location }
    $meta = [IO.File]::ReadAllText($list, $utf8) | ConvertFrom-Json
} finally { Remove-Item $list }

$packages = @{}
foreach ($p in $meta.packages) { $packages[$p.id] = $p }
$nodes = @{}
foreach ($n in $meta.resolve.nodes) { $nodes[$n.id] = $n }

# Everything the program is built from; what only tests or build scripts use is not in it.
$seen = @{}
$queue = New-Object Collections.Queue
$start = @($meta.packages | Where-Object name -eq 'einstar-probe')
if ($start.Count -ne 1) { throw 'The package einstar-probe was not found.' }
$queue.Enqueue($start[0].id)
while ($queue.Count) {
    $id = $queue.Dequeue()
    if ($seen[$id]) { continue }
    $seen[$id] = $true
    foreach ($d in $nodes[$id].deps) {
        if (@($d.dep_kinds | Where-Object { $null -eq $_.kind }).Count) { $queue.Enqueue($d.pkg) }
    }
}

# One copy of each text, with the packages it is for.
$texts = New-Object Collections.Specialized.OrderedDictionary
function Add-Text([string] $path, [string] $for) {
    $text = [IO.File]::ReadAllText($path, $utf8).Replace("`r`n", "`n").Trim()
    if (-not $text) { return }
    if (-not $texts.Contains($text)) { $texts[$text] = New-Object Collections.ArrayList }
    if (-not $texts[$text].Contains($for)) { [void] $texts[$text].Add($for) }
}
function Get-Texts([string] $dir) {
    Get-ChildItem -LiteralPath $dir -File | Where-Object { $_.Name -match $names -and $_.Extension -ne '.rs' }
}

$vendor = Join-Path $Folder 'vendor'
$lines = @()
$without = @()
foreach ($p in $seen.Keys | ForEach-Object { $packages[$_] } | Sort-Object name, version) {
    $dir = Split-Path $p.manifest_path
    $vendored = $dir.StartsWith($vendor, [StringComparison]::OrdinalIgnoreCase)
    # Our own.
    if (-not $p.source -and -not $vendored) { continue }
    $name = "$($p.name) $($p.version)"
    $lines += "$name  ($(if ($p.license) { $p.license } else { 'see its licence file' }))"
    $files = @(Get-Texts $dir)
    if ($p.license_file) { $files += Get-Item -LiteralPath (Join-Path $dir $p.license_file) }
    # Packages kept here have their licence in a folder above.
    while ($vendored -and -not $files.Count -and $dir -ne $vendor) {
        $dir = Split-Path $dir
        $files = @(Get-Texts $dir)
    }
    if (-not $files.Count) { $without += "$name  ($($p.license))  $($p.repository)" }
    foreach ($f in $files) { Add-Text $f.FullName $name }
}
# What is built in and is no package: fonts, tag patterns, the notes on the scanner.
foreach ($part in 'crates', 'vendor') {
    $top = Join-Path $Folder $part
    if (-not (Test-Path $top)) { continue }
    Get-ChildItem -LiteralPath $top -Recurse -File | Where-Object { $_.Name -match $names -and $_.Extension -ne '.rs' } | ForEach-Object {
        Add-Text $_.FullName $_.FullName.Substring($Folder.Length + 1).Replace('\', '/')
    }
}

$rule = '=' * 80
$all = New-Object Text.StringBuilder
# Versions up to 0.5.9 had no licence of their own yet.
$own = if (Test-Path (Join-Path $Folder 'LICENSE-MIT')) { "Einstar Scan itself is under MIT OR Apache-2.0, see LICENSE-MIT and LICENSE-APACHE beside this file.`n" }
[void] $all.Append("Software by others in Einstar Scan`n`n${own}Einstar Scan is built from the $($lines.Count) packages below. Their licence texts follow.`n`n")
[void] $all.Append(($lines -join "`n") + "`n")
if ($without.Count) {
    [void] $all.Append("`nThese came without a licence file; the texts of MIT and Apache-2.0 are below:`n`n" + ($without -join "`n") + "`n")
}
foreach ($text in $texts.Keys) {
    [void] $all.Append("`n$rule`n$($texts[$text] -join ', ')`n$rule`n`n$text`n")
}
[IO.File]::WriteAllText($Out, $all.ToString(), $utf8)
"Licences of $($lines.Count) packages, $($texts.Count) texts: $Out"
