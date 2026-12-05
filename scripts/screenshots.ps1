# Takes the README screenshots (assets/screenshots/*.png) from a clean,
# signed-out Geng-fi with its own data folder, in English.
# Only the Geng-fi window is captured (PrintWindow), never the rest of the
# screen, and it doesn't need to be in front.
#
#   cargo build --release
#   powershell -ExecutionPolicy Bypass -File scripts\screenshots.ps1
param(
    [string]$Song = "daft punk get lucky",
    [switch]$NoOverlay,
    [string[]]$Pages = @("home", "now-playing", "settings", "extensions"),
    [int]$Width = 1360,
    [int]$Height = 860,
    # Interface language (en, fr, es, de, pt, it, ru).
    [string]$Lang = "en",
    # Show the first-start welcome screen instead of skipping it.
    [switch]$Welcome,
    [string]$OutDir = ""
)
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
$exe = Join-Path $root "target\release\geng-fi.exe"
$cli = Join-Path $root "target\release\geng-fi-cli.exe"
$out = if ($OutDir) { $OutDir } else { Join-Path $root "assets\screenshots" }
$home_ = Join-Path $env:TEMP "gengfi-screenshots"
New-Item -ItemType Directory -Force $out, (Join-Path $home_ "config") | Out-Null

# English shelves whatever the PC's language.
# The overlay at twice its size, for a sharp picture.
$gui = Join-Path $home_ "config\gui.toml"
if ($Welcome) { Remove-Item -Force -ErrorAction SilentlyContinue $gui }
else { Set-Content -Encoding utf8 $gui "language = `"$Lang`"`nwelcome_done = true`n" }
$env:GENGFI_LANG = $Lang
Set-Content -Encoding utf8 (Join-Path $home_ "config\config.toml") "[youtube]`nlanguage = `"en`"`nregion = `"US`"`n`n[overlay]`nscale = 2.0`n"

Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public class GengfiShot {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int hh, bool rp);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint f);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  // The overlay window of one process (not the one of another Geng-fi running on the PC).
  public static IntPtr Overlay(uint pid) {
    IntPtr h = IntPtr.Zero;
    while ((h = FindWindowEx(IntPtr.Zero, h, "GengfiOverlayWindow", null)) != IntPtr.Zero) {
      uint p; GetWindowThreadProcessId(h, out p);
      if (p == pid) return h;
    }
    return IntPtr.Zero;
  }
}
"@
[GengfiShot]::SetProcessDPIAware() | Out-Null

function Save-Window([IntPtr]$h, [string]$path) {
    $r = New-Object GengfiShot+RECT
    [GengfiShot]::GetWindowRect($h, [ref]$r) | Out-Null
    $bmp = New-Object System.Drawing.Bitmap ($r.R - $r.L), ($r.B - $r.T)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    [GengfiShot]::PrintWindow($h, $hdc, 2) | Out-Null
    $g.ReleaseHdc($hdc)
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    "saved $path"
}

$env:GENGFI_HOME = $home_
foreach ($page in $Pages) {
    $env:GENGFI_START_PAGE = $page
    $p = Start-Process -FilePath $exe -PassThru
    for ($i = 0; $i -lt 40 -and $p.MainWindowHandle -eq [IntPtr]::Zero; $i++) { Start-Sleep -Milliseconds 250; $p.Refresh() }
    Start-Sleep 5
    if ($page -eq $Pages[0]) {
        Start-Sleep 3
        & $cli vol 3 | Out-Null
        & $cli search $Song -f songs --play 1 | Out-Null
        Start-Sleep 25  # let the lyrics and the artwork arrive
    }
    $p.Refresh()
    # The first resize can be ignored while the window is still settling.
    foreach ($i in 1..3) { [GengfiShot]::MoveWindow($p.MainWindowHandle, 40, 40, $Width, $Height, $true) | Out-Null; Start-Sleep -Milliseconds 700 }
    Start-Sleep 4
    Save-Window $p.MainWindowHandle (Join-Path $out "$page.png")
    Stop-Process -Id $p.Id
    Start-Sleep 1
}
if (-not $NoOverlay) {
    & $cli overlay show | Out-Null
    Start-Sleep 3
    $servicePid = (Get-Content (Join-Path $home_ "data\runtime.json") -Raw | ConvertFrom-Json).pid
    $overlay = [GengfiShot]::Overlay([uint32]$servicePid)
    if ($overlay -ne [IntPtr]::Zero) { Save-Window $overlay (Join-Path $out "overlay.png") }
    & $cli overlay hide | Out-Null
}
& $cli shutdown | Out-Null
