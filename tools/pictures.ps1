# Takes the pictures in docs/pictures with a made-up scan: docs/pictures/README.md says how.
#   tools/pictures.ps1 -Demo C:\some\folder [-Program target\release\einstar-probe.exe] [-Out docs\pictures] [-Port 8350]
# Opens the program for some minutes, behind the other windows. It needs a graphics card and Node, no scanner.
param([Parameter(Mandatory)][string]$Demo, [string]$Program, [string]$Out, [int]$Port = 8350, [int]$Wide = 1440, [int]$High = 900)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
if (-not $Program) { $Program = Join-Path $root 'target\release\einstar-probe.exe' }
if (-not $Out) { $Out = Join-Path $root 'docs\pictures' }
$Demo, $Program, $Out = $Demo, $Program, $Out | ForEach-Object { (Resolve-Path $_).Path }

Add-Type -ReferencedAssemblies System.Drawing @'
using System; using System.Drawing; using System.Runtime.InteropServices; using System.Text;
public static class Win {
  [StructLayout(LayoutKind.Sequential)] public struct Box { public int L, T, R, B; }
  [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr how);
  [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr w, out Box b);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr w, out Box b);
  [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr w, ref Point p);
  [DllImport("user32.dll")] static extern int GetDpiForWindow(IntPtr w);
  [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr w, IntPtr after, int x, int y, int wide, int high, uint how);
  [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr w, IntPtr to, uint how);
  [DllImport("user32.dll")] static extern bool PostMessage(IntPtr w, uint what, IntPtr a, IntPtr b);
  [DllImport("user32.dll")] static extern uint MapVirtualKey(uint key, uint how);
  delegate bool Each(IntPtr w, IntPtr x);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr x);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr w);
  [DllImport("user32.dll")] static extern int GetWindowThreadProcessId(IntPtr w, out int id);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr w, StringBuilder to, int most);
  // The program's own window, not the one with its messages.
  public static IntPtr Of(int program) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((w, x) => {
      int id; GetWindowThreadProcessId(w, out id);
      var kind = new StringBuilder(100); GetClassName(w, kind, 100);
      if (id == program && IsWindowVisible(w) && kind.ToString() == "Window Class") found = w;
      return found == IntPtr.Zero;
    }, IntPtr.Zero);
    return found;
  }
  static void Aware() { SetThreadDpiAwarenessContext(new IntPtr(-4)); }
  // Behind all other windows, and without taking the keyboard. How much larger the screen shows things.
  public static double Place(IntPtr w, int wide, int high) {
    Aware(); double s = GetDpiForWindow(w) / 96.0;
    SetWindowPos(w, new IntPtr(1), 40, 40, (int)(wide * s), (int)(high * s), 0x10);
    return s;
  }
  public static void Shot(IntPtr w, string file) {
    Aware(); Box all; GetWindowRect(w, out all);
    using (var b = new Bitmap(all.R - all.L, all.B - all.T)) {
      using (var g = Graphics.FromImage(b)) { var to = g.GetHdc(); PrintWindow(w, to, 2); g.ReleaseHdc(to); }
      // Without the border that Windows keeps around it and does not show.
      Box inside; GetClientRect(w, out inside); var corner = new Point(0, 0); ClientToScreen(w, ref corner);
      using (var cut = b.Clone(new Rectangle(corner.X - all.L, corner.Y - all.T, inside.R, inside.B), b.PixelFormat)) cut.Save(file, System.Drawing.Imaging.ImageFormat.Png);
    }
  }
  static void Mouse(IntPtr w, uint what, int keys, double x, double y) { PostMessage(w, what, new IntPtr(keys), new IntPtr(((int)y << 16) | ((int)x & 0xffff))); }
  static void Find(IntPtr w, ref double x, ref double y) {
    Aware(); double s = GetDpiForWindow(w) / 96.0; Box b; GetClientRect(w, out b);
    x = x < 0 ? b.R + x * s : x * s; y = y < 0 ? b.B + y * s : y * s;
  }
  // Places count from the right and the lower edge of the window's inside when negative.
  public static void Rest(IntPtr w, double x, double y) { Find(w, ref x, ref y); Mouse(w, 0x200, 0, x, y); }
  // All at once, because Windows soon says that the pointer, which is elsewhere, has left the window.
  public static void Wheel(IntPtr w, double x, double y, int notches) {
    Find(w, ref x, ref y); Point p = new Point(); p.X = (int)x; p.Y = (int)y; ClientToScreen(w, ref p);
    Mouse(w, 0x200, 0, x + 1, y); Mouse(w, 0x200, 0, x, y);
    PostMessage(w, 0x20A, new IntPtr(notches * 120 << 16), new IntPtr((p.Y << 16) | (p.X & 0xffff)));
  }
  public static void Press(IntPtr w, double x, double y) {
    Find(w, ref x, ref y);
    Mouse(w, 0x200, 0, x + 1, y); Mouse(w, 0x200, 0, x, y); Mouse(w, 0x201, 1, x, y);
    Mouse(w, 0x200, 1, x + 1, y); Mouse(w, 0x202, 0, x + 1, y); Mouse(w, 0x200, 0, x, y);
  }
  public static void Key(IntPtr w, int key) {
    int scan = (int)MapVirtualKey((uint)key, 0) << 16;
    PostMessage(w, 0x100, new IntPtr(key), new IntPtr(scan | 1)); System.Threading.Thread.Sleep(40);
    PostMessage(w, 0x101, new IntPtr(key), new IntPtr(scan | 1 | 3 << 30)); System.Threading.Thread.Sleep(40);
  }
  public static void Close(IntPtr w) { PostMessage(w, 0x10, IntPtr.Zero, IntPtr.Zero); }
  public static void Awake(IntPtr w) { PostMessage(w, 0x86, new IntPtr(1), IntPtr.Zero); PostMessage(w, 0x7, IntPtr.Zero, IntPtr.Zero); }
}
'@

# A folder of its own for the scans, so that nothing of yours shows or changes.
$scans = Join-Path $Demo 'scans'
if (Test-Path $scans) { Remove-Item $scans -Recurse -Force }
$null = New-Item -ItemType Directory $scans
$none = New-Object Text.UTF8Encoding $false
function Write-Kept($name, $what) { [IO.File]::WriteAllText((Join-Path $scans $name), ($what | ConvertTo-Json -Depth 9), $none) }
# The only agent that can be chosen is the made-up one.
$node = (Get-Command node -ErrorAction Stop).Source
$agent = (Join-Path $root 'docs\pictures\agent.js')
function Write-Settings([bool]$Assistant) {
    Write-Kept 'settings.json' @{ sounds = $false; assistant = @{ connect = $Assistant } }
    Write-Kept 'assistant.json' @{ added = @(@{ id = 'own-1'; name = 'Example agent'; command = "`"$node`" `"$agent`"" }); default = 'own-1'; panel = @{ open = $Assistant; width = 340 } }
}

function Invoke-Viewer($id, $params = @{}, [switch]$Confirm) {
    $body = @{ id = $id; params = $params }
    if ($Confirm) { $body.confirm = $true }
    Invoke-RestMethod "http://127.0.0.1:$Port/command" -Method Post -ContentType 'application/json' -Body ($body | ConvertTo-Json -Depth 9) -TimeoutSec 130
}
function Wait-Ready { do { $r = Invoke-Viewer 'state.wait' @{ for = 'ready'; timeout_s = 100 } } until ($r.done) }
# On a busy computer this takes longer than one question may wait.
function Wait-Frames($many) {
    for ($k = 0; $k -lt 5; $k++) { if ((Invoke-Viewer 'state.wait' @{ for = 'frames'; frames = $many; timeout_s = 110 }).done) { return } }
    throw "There are not $many frames after nine minutes."
}
function Save-Picture($name) {
    # Nothing under the pointer, and time for a covered window to draw all of it.
    [Win]::Rest($script:window, 700, -40)
    Start-Sleep 4
    [Win]::Shot($script:window, (Join-Path $Out "$name.png"))
    "$name.png"
}
# Opens the program, does the work, and closes it again whatever happens. It never looks for a scanner.
function Use-Viewer([scriptblock]$work) {
    $given = '--app', '--replay', "`"$Demo\recording`"", '--calibration', "`"$Demo\calibration`"", '--scans', "`"$scans`"", '--port', $Port
    $running = Start-Process $Program $given -PassThru -WindowStyle Minimized -WorkingDirectory $Demo
    $script:window = [IntPtr]::Zero
    try {
        for ($k = 0; $k -lt 120; $k++) {
            if ($running.HasExited) { throw 'The program ended.' }
            $script:window = [Win]::Of($running.Id)
            if ($window -ne 0) { try { $null = Invoke-Viewer 'state.read'; break } catch {} }
            Start-Sleep -Milliseconds 500
        }
        $null = [Win]::Place($window, $Wide, $High)
        Start-Sleep 3
        [Win]::Awake($window)
        & $work
    }
    finally {
        if (-not $running.HasExited) {
            [Win]::Close($window)
            # It asks first, because this script is using it too. Enter would stand for Keep Running, so this presses End.
            Start-Sleep 2
            [Win]::Press($window, $Wide / 2 + 153, $High / 2 + 64)
            if (-not $running.WaitForExit(20000)) { $running.Kill(); $running.WaitForExit() }
        }
    }
}

Write-Settings $false
Use-Viewer {
    # Scanning: in the middle of a scan, a little nearer.
    $null = Invoke-Viewer 'scan.new'
    $null = Invoke-Viewer 'scan.start' -Confirm
    Wait-Frames 95
    [Win]::Wheel($window, 690, 480, 4)
    Save-Picture 'scanning'
    Wait-Frames 200
    $null = Invoke-Viewer 'scan.pause'
    $null = Invoke-Viewer 'scanner.stop'
    $script:scan = (Invoke-Viewer 'state.read').scan.saved.name

    # The mesh, without the table and what floats about.
    $null = Invoke-Viewer 'scan.refine' -Confirm
    Wait-Ready
    $null = Invoke-Viewer 'model.table' @{ hide = $true }
    Wait-Ready
    if ((Invoke-Viewer 'model.stray' @{ mm = 20 }).pieces) { $null = Invoke-Viewer 'model.delete_stray' }
    Wait-Ready
    $null = Invoke-Viewer 'model.mesh' @{ type = 'watertight' }
    Wait-Ready

    # Inspection: against the bracket as it was drawn.
    $null = Invoke-Viewer 'window.workspace' @{ show = 'inspection' }
    $null = Invoke-Viewer 'compare.open' @{ file = (Join-Path $Demo 'bracket.stl').Replace('\', '/'); unit = 'mm'; within_mm = 0.3 }
    Wait-Ready
    $found = (Invoke-RestMethod "http://127.0.0.1:$Port/state" -TimeoutSec 30).scan.compare
    if (-not $found.sure) { throw "The bracket was not found in the scan: $($found.why)" }
    # A scan begins wherever the recording is just then. This turns the view to the same side each time.
    $script:side = @{ yaw = (30 + [Math]::Atan2($found.ways[0].place[1], $found.ways[0].place[0]) * 180 / [Math]::PI) % 360; pitch = 32 }
    $null = Invoke-Viewer 'window.view' $side
    Save-Picture 'inspection'
    $null = Invoke-Viewer 'compare.close'

    $null = Invoke-Viewer 'window.workspace' @{ show = 'processing' }
    $null = Invoke-Viewer 'window.view' $side
    Save-Picture 'processing'

    # Ready to print: the tab DFM, and its first button. Taken back afterwards.
    [Win]::Press($window, 303, 57)
    Start-Sleep 2
    [Win]::Press($window, 148, 105)
    for ($k = 0; -not (Invoke-RestMethod "http://127.0.0.1:$Port/state" -TimeoutSec 30).scan.edit.print.done; $k++) {
        if ($k -eq 60) { throw 'Make Printable did nothing.' }
        Start-Sleep 2
        Wait-Ready
    }
    Save-Picture 'dfm'
    $null = Invoke-Viewer 'mesh.undo'
    Wait-Ready
}

# The assistant. The program connects the agent used last by itself when it starts, and that is the made-up one.
# Here the program also gets an empty home and search path, so that it finds no real agent on this computer.
Write-Settings $true
$away = Join-Path $Demo 'nobody'
$null = New-Item -ItemType Directory $away -Force
$before = @{}
$names = 'PATH', 'USERPROFILE', 'APPDATA', 'ProgramFiles', 'ProgramFiles(x86)', 'NVM_SYMLINK'
foreach ($name in $names) { $before[$name] = [Environment]::GetEnvironmentVariable($name); [Environment]::SetEnvironmentVariable($name, $away) }
[Environment]::SetEnvironmentVariable('PATH', "$env:SystemRoot\System32;$env:SystemRoot")
try {
    Use-Viewer {
        function Read-Chat {
            # Whoever is chosen is kept there at once.
            $chosen = (Get-Content (Join-Path $scans 'assistant.json') -Raw | ConvertFrom-Json).default
            if ($chosen -ne 'own-1') { throw "Another agent is chosen: $chosen" }
            (Invoke-Viewer 'state.read').chat.state
        }
        $null = Invoke-Viewer 'scan.open' @{ name = $scan }
        Wait-Ready
        for ($k = 0; (Read-Chat) -ne 'ready'; $k++) {
            if ($k -eq 30) { throw 'The assistant did not connect.' }
            Start-Sleep 1
        }
        # The line to write in, at the lower end of the panel.
        [Win]::Press($window, -194, -115)
        Start-Sleep 1
        foreach ($letter in 'MAKE IT WATERTIGHT FOR PRINTING'.ToCharArray()) { [Win]::Key($window, [int]$letter); Start-Sleep -Milliseconds 350 }
        $null = Read-Chat
        [Win]::Key($window, 13)
        Start-Sleep 3
        for ($k = 0; (Read-Chat) -ne 'ready'; $k++) {
            if ($k -eq 90) { throw 'The assistant did not finish.' }
            Start-Sleep 1
        }
        Wait-Ready
        $null = Invoke-Viewer 'window.view' $side
        Save-Picture 'assistant'
    }
}
finally { foreach ($name in $names) { [Environment]::SetEnvironmentVariable($name, $before[$name]) } }
