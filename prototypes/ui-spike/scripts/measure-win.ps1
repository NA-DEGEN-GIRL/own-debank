# Starts the exe, screenshots its own window (PrintWindow, no global input) and measures it.
param([string]$Exe, [string]$Renderer = '', [string]$Shot, [int]$IdleSeconds = 30, [switch]$Interact)
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System; using System.Text; using System.Runtime.InteropServices;
public static class W {
  public delegate bool P(IntPtr h, IntPtr l);
  [StructLayout(LayoutKind.Sequential)] public struct R { public int L,T,Rt,B; }
  [DllImport("user32.dll")] public static extern bool EnumWindows(P p, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [DllImport("user32.dll")] public static extern IntPtr PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern uint MapVirtualKeyW(uint c, uint t);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c);
  public static IntPtr Find(uint pid) { IntPtr f = IntPtr.Zero;
    EnumWindows((h,l)=>{ uint p; GetWindowThreadProcessId(h,out p); R r; GetClientRect(h,out r);
      if (p==pid && IsWindowVisible(h) && r.Rt>100) { f=h; return false; } return true; }, IntPtr.Zero); return f; }
}
'@
[void][W]::SetProcessDpiAwarenessContext([IntPtr]-4)
function Save-Shot($h, $path) {
  $r = New-Object W+R; [void][W]::GetClientRect($h, [ref]$r)
  $b = New-Object Drawing.Bitmap $r.Rt, $r.B; $g = [Drawing.Graphics]::FromImage($b); $dc = $g.GetHdc()
  [void][W]::PrintWindow($h, $dc, 3); $g.ReleaseHdc($dc); $b.Save($path); $g.Dispose(); $b.Dispose()
}
function Invoke-Click($h, $x, $y, $s) {
  $l = [IntPtr](([int]($y*$s) -shl 16) -bor [int]($x*$s))
  foreach ($m in 0x200, 0x201, 0x202) { [void][W]::PostMessageW($h, $m, [IntPtr]([int]($m -eq 0x201)), $l); Start-Sleep -Milliseconds 120 }
}
function Get-Stat($p, $tag) {
  $p.Refresh(); $c = $p.TotalProcessorTime.TotalMilliseconds; Start-Sleep $IdleSeconds; $p.Refresh()
  $d = $p.TotalProcessorTime.TotalMilliseconds - $c
  [pscustomobject]@{ State=$tag; Renderer=$Renderer; PrivateMB=[math]::Round($p.PrivateMemorySize64/1MB,1); WorkingSetMB=[math]::Round($p.WorkingSet64/1MB,1)
    PrivateWsMB=[math]::Round((Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter "IDProcess=$($p.Id)").WorkingSetPrivate/1MB,1)
    CpuMsIdle=$d; IdleSec=$IdleSeconds; OneCorePct=[math]::Round($d/$IdleSeconds/10,3); Threads=$p.Threads.Count }
}
if ($Renderer) { $env:SLINT_BACKEND = "winit-$Renderer" }
$sw = [Diagnostics.Stopwatch]::StartNew()
$p = Start-Process $Exe -PassThru
try {
  while (($h = [W]::Find($p.Id)) -eq [IntPtr]::Zero -and $sw.ElapsedMilliseconds -lt 15000 -and -not $p.HasExited) { Start-Sleep -Milliseconds 5 }
  "window visible after $($sw.ElapsedMilliseconds) ms"
  if ($h -eq [IntPtr]::Zero) { throw "no window (exited: $($p.HasExited), code: $($p.ExitCode))" }
  Start-Sleep 6
  $s = [W]::GetDpiForWindow($h) / 96; "scale $s"
  if ($Shot) { Save-Shot $h "$Shot-main.png" }
  Get-Stat $p 'idle' | Format-List
  if ($Interact) {
    Invoke-Click $h 100 85 $s
    # winit derives text from WM_KEYDOWN (virtual key + scan code); a bare WM_CHAR is ignored.
    # Pace the keys: posting them without a delay corrupts characters.
    foreach ($ch in '0X000000000000000000000000000000000000DEAD'.ToCharArray()) {
      $vk = [int]$ch; $sc = [W]::MapVirtualKeyW($vk, 0) -shl 16
      [void][W]::PostMessageW($h, 0x100, [IntPtr]$vk, [IntPtr](1 -bor $sc)); Start-Sleep -Milliseconds 25; [void][W]::PostMessageW($h, 0x101, [IntPtr]$vk, [IntPtr](0xC0000001 -bor $sc)); Start-Sleep -Milliseconds 25
    }
    Start-Sleep 1; Save-Shot $h "$Shot-typed.png"
    Invoke-Click $h 200 300 $s; Start-Sleep 1; Save-Shot $h "$Shot-detail.png"
    [void][W]::PostMessageW($h, 0x100, [IntPtr]0x1B, [IntPtr]0x00010001); [void][W]::PostMessageW($h, 0x101, [IntPtr]0x1B, [IntPtr]0xC0010001)
    Start-Sleep 1
    1..40 | ForEach-Object { [void][W]::PostMessageW($h, 0x20A, [IntPtr](-120 -shl 16), [IntPtr]0); Start-Sleep -Milliseconds 16 }
    Start-Sleep 1; Save-Shot $h "$Shot-scrolled.png"
    Get-Stat $p 'after-scroll' | Format-List
    [void][W]::ShowWindow($h, 6); Start-Sleep 1; Get-Stat $p 'minimized' | Format-List
  }
} finally { if (-not $p.HasExited) { Stop-Process -Id $p.Id } }
