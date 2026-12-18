# Measure how fast rwm.exe opens and how much memory it uses, without showing anything.
#
#   powershell -ExecutionPolicy Bypass -File tools\measure\startup.ps1 [-Exe target\release\rwm.exe] [-Runs 6]
#
# Each run starts the program on a desktop of its own that is never shown, so no window
# appears on the screen or the taskbar. Its data folder (LOCALAPPDATA) points to a temporary
# folder, so your settings and change history are not read or written.
# Slint draws the first frame before it makes the window visible, so the time until the
# window turns visible is the time until the program is on screen and ready.
# Memory is read 3 and 20 seconds later; then the program is closed.
# The first run is cold; the summary quotes the median of the others.
param(
    [string]$Exe = "target\release\rwm.exe",
    [int]$Runs = 6
)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$exePath = (Resolve-Path (Join-Path $root $Exe)).Path
$data = Join-Path $root "target\measure-data"

Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HiddenDesktop {
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr mode, uint flags, uint access, IntPtr sa);
    [DllImport("user32.dll")] static extern bool CloseDesktop(IntPtr desktop);
    [DllImport("user32.dll")] static extern bool EnumDesktopWindows(IntPtr desktop, EnumProc proc, IntPtr lparam);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct StartupInfo {
        public int cb; public string reserved; public string desktop; public string title;
        public int x, y, width, height, xChars, yChars, fill, flags;
        public short show, reserved2; public IntPtr reserved3, stdin, stdout, stderr;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct ProcessInfo { public IntPtr process, thread; public int pid, tid; }
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateProcessW(string app, string cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags,
        IntPtr env, string dir, ref StartupInfo si, out ProcessInfo pi);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);

    public static IntPtr Desktop;
    public static void Open(string name) {
        // GENERIC_ALL on a desktop that is never switched to, so it is never shown
        Desktop = CreateDesktopW(name, IntPtr.Zero, IntPtr.Zero, 0, 0x10000000, IntPtr.Zero);
        if (Desktop == IntPtr.Zero) throw new System.ComponentModel.Win32Exception();
    }
    public static void Close() { if (Desktop != IntPtr.Zero) CloseDesktop(Desktop); Desktop = IntPtr.Zero; }
    public static int Start(string exe, string desktop) {
        var si = new StartupInfo();
        si.cb = Marshal.SizeOf(si);
        si.desktop = desktop;
        ProcessInfo pi;
        // the child inherits this process's environment, LOCALAPPDATA included
        if (!CreateProcessW(exe, "\"" + exe + "\"", IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, null, ref si, out pi))
            throw new System.ComponentModel.Win32Exception();
        CloseHandle(pi.thread);
        CloseHandle(pi.process);
        return pi.pid;
    }
    public static bool Shown(int pid) {
        bool found = false;
        EnumDesktopWindows(Desktop, (h, l) => {
            uint owner;
            GetWindowThreadProcessId(h, out owner);
            if (owner == (uint)pid && IsWindowVisible(h)) { found = true; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
}
"@

$name = "rwm-measure-$PID"
$rows = @()
$savedData = $env:LOCALAPPDATA
[HiddenDesktop]::Open($name)
try {
    for ($n = 1; $n -le $Runs; $n++) {
        if (Test-Path $data) { Remove-Item -Recurse -Force $data }
        New-Item -ItemType Directory -Force $data | Out-Null
        $env:LOCALAPPDATA = $data
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $id = [HiddenDesktop]::Start($exePath, "WinSta0\$name")
        $env:LOCALAPPDATA = $savedData
        $p = Get-Process -Id $id
        while (-not [HiddenDesktop]::Shown($id)) {
            if ($clock.ElapsedMilliseconds -gt 30000) { Stop-Process -Id $id -Force; throw "run ${n}: no window after 30 s" }
            Start-Sleep -Milliseconds 2
        }
        $ready = $clock.ElapsedMilliseconds
        Start-Sleep -Seconds 3
        $p.Refresh()
        $ws3 = $p.WorkingSet64; $priv3 = $p.PrivateMemorySize64
        Start-Sleep -Seconds 17
        $p.Refresh()
        $rows += [pscustomobject]@{
            run = $n
            ready_ms = $ready
            ws3_mb = [math]::Round($ws3 / 1MB, 1)
            private3_mb = [math]::Round($priv3 / 1MB, 1)
            ws20_mb = [math]::Round($p.WorkingSet64 / 1MB, 1)
            private20_mb = [math]::Round($p.PrivateMemorySize64 / 1MB, 1)
            peak_ws_mb = [math]::Round($p.PeakWorkingSet64 / 1MB, 1)
            threads = $p.Threads.Count
        }
        Stop-Process -Id $id -Force
        $p.WaitForExit()
        Start-Sleep -Seconds 2
    }
} finally {
    $env:LOCALAPPDATA = $savedData
    [HiddenDesktop]::Close()
    if (Test-Path $data) { Remove-Item -Recurse -Force $data -ErrorAction SilentlyContinue }
}

$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$os = Get-CimInstance Win32_OperatingSystem
Write-Host "$($os.Caption) $($os.BuildNumber), $($cpu.Name.Trim()), $([math]::Round($os.TotalVisibleMemorySize / 1MB)) GB"
Write-Host ("rwm.exe {0:N1} MB" -f ((Get-Item $exePath).Length / 1MB))
$rows | Format-Table -AutoSize | Out-String | Write-Host
function Get-Median($values) {
    $s = @($values | Sort-Object)
    if ($s.Count % 2) { $s[[int][math]::Floor($s.Count / 2)] } else { ($s[$s.Count / 2 - 1] + $s[$s.Count / 2]) / 2 }
}
$warm = @($rows | Select-Object -Skip 1)
Write-Host ("first run: {0} ms" -f $rows[0].ready_ms)
Write-Host ("on screen (median of {0}): {1} ms" -f $warm.Count, (Get-Median ($warm | ForEach-Object ready_ms)))
Write-Host ("after 3 s (median): working set {0} MB, private {1} MB" -f (Get-Median ($warm | ForEach-Object ws3_mb)), (Get-Median ($warm | ForEach-Object private3_mb)))
Write-Host ("after 20 s (median): working set {0} MB, private {1} MB" -f (Get-Median ($warm | ForEach-Object ws20_mb)), (Get-Median ($warm | ForEach-Object private20_mb)))
