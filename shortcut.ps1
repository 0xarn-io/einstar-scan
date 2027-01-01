# Makes the shortcut "Einstar Scan" in this folder, which starts the program with its window.
# Run it again after moving the folder: powershell -ExecutionPolicy Bypass -File shortcut.ps1
$shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut("$PSScriptRoot\Einstar Scan.lnk")
$shortcut.TargetPath = "$PSScriptRoot\target\release\einstar-probe.exe"
$shortcut.Arguments = '--app'
# The scans are kept in the folder it is started from.
$shortcut.WorkingDirectory = $PSScriptRoot
$shortcut.Description = 'Scan with the Einstar'
$shortcut.Save()
