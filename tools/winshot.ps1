# Drives one app window without touching the real mouse, keyboard or clipboard:
# the window is parked beyond the edge of the screens, pictures come from PrintWindow,
# and clicks and keys are posted straight to the window. Needs PowerShell 7.
#
#   winshot.ps1 launch <exe> [args...]      -> prints the process id and window handle
#   winshot.ps1 shot   <hwnd> <out.png>
#   winshot.ps1 click  <hwnd> <x> <y>       (client pixels, as in the picture)
#   winshot.ps1 drag   <hwnd> <x1> <y1> <x2> <y2>
#   winshot.ps1 wheel  <hwnd> <x> <y> <notches>   (negative scrolls down)
#   winshot.ps1 type   <hwnd> <text>        (never reaches this app's text fields: use key)
#   winshot.ps1 key    <hwnd> <virtual-key number>        (88 types an x, 8 is Backspace)
#   winshot.ps1 size   <hwnd> <width> <height>    (client pixels)
#   winshot.ps1 close  <hwnd>
#
# The app's gallery (a build with the dev-gallery feature) starts hidden with --parked, so it is
# never seen on the screen, not even for a moment:
#
#   winshot.ps1 launch target\debug\hub-manager.exe --gallery displays --size 1120x740 --parked
param([Parameter(Position = 0)][string]$Action, [Parameter(Position = 1, ValueFromRemainingArguments)][string[]]$Rest)

$ErrorActionPreference = 'Stop'
Add-Type -ReferencedAssemblies System.Drawing.Common, System.Drawing.Primitives, System.Private.Windows.Core, System.Private.Windows.GdiPlus -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;

public static class WinShot {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int hgt, uint flags);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr v);
    [DllImport("user32.dll")] static extern int GetSystemMetrics(int i);
    [DllImport("user32.dll")] static extern uint GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int how);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int max);

    public static void Aware() { SetProcessDpiAwarenessContext(new IntPtr(-4)); }

    // A hidden window that asks to be parked before it is shown says so in its title.
    static bool Waiting(IntPtr h) {
        var s = new StringBuilder(200);
        GetWindowText(h, s, s.Capacity);
        return s.ToString().EndsWith("(parked)");
    }

    public static IntPtr Find(uint pid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h, l) => {
            uint p; GetWindowThreadProcessId(h, out p);
            RECT r; GetClientRect(h, out r);
            if (p == pid && (IsWindowVisible(h) || Waiting(h)) && r.R > 200) { found = h; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    // Beyond the right edge of every screen, without activating or resizing.
    public static void Park(IntPtr h) {
        int right = GetSystemMetrics(76) + GetSystemMetrics(78);
        SetWindowPos(h, IntPtr.Zero, right + 200, 100, 0, 0, 0x0001 | 0x0004 | 0x0010);
        if (!IsWindowVisible(h)) ShowWindow(h, 4); // without activating it
    }

    public static string Info(IntPtr h) {
        RECT c; GetClientRect(h, out c);
        return c.R + "x" + c.B + " dpi " + GetDpiForWindow(h);
    }

    public static void Resize(IntPtr h, int w, int hgt) {
        RECT c, o; GetClientRect(h, out c); GetWindowRect(h, out o);
        int dw = (o.R - o.L) - c.R, dh = (o.B - o.T) - c.B;
        SetWindowPos(h, IntPtr.Zero, 0, 0, w + dw, hgt + dh, 0x0002 | 0x0004 | 0x0010);
    }

    public static void Shot(IntPtr h, string path) {
        RECT c; GetClientRect(h, out c);
        using (var bmp = new Bitmap(c.R, c.B, PixelFormat.Format32bppArgb)) {
            using (var g = Graphics.FromImage(bmp)) {
                IntPtr dc = g.GetHdc();
                PrintWindow(h, dc, 3);
                g.ReleaseHdc(dc);
            }
            bmp.Save(path, ImageFormat.Png);
        }
    }

    static IntPtr At(int x, int y) { return new IntPtr((y << 16) | (x & 0xFFFF)); }

    public static void Click(IntPtr h, int x, int y) {
        PostMessage(h, 0x0200, IntPtr.Zero, At(x, y));
        PostMessage(h, 0x0201, new IntPtr(1), At(x, y));
        PostMessage(h, 0x0202, IntPtr.Zero, At(x, y));
    }

    public static void Drag(IntPtr h, int x1, int y1, int x2, int y2) {
        PostMessage(h, 0x0200, IntPtr.Zero, At(x1, y1));
        PostMessage(h, 0x0201, new IntPtr(1), At(x1, y1));
        PostMessage(h, 0x0200, new IntPtr(1), At((x1 + x2) / 2, (y1 + y2) / 2));
        PostMessage(h, 0x0200, new IntPtr(1), At(x2, y2));
        PostMessage(h, 0x0202, IntPtr.Zero, At(x2, y2));
    }

    public static void Wheel(IntPtr h, int x, int y, int notches) {
        POINT p = new POINT { X = x, Y = y }; ClientToScreen(h, ref p);
        PostMessage(h, 0x0200, IntPtr.Zero, At(x, y));
        PostMessage(h, 0x020A, new IntPtr((notches * 120) << 16), At(p.X, p.Y));
    }

    public static void Type(IntPtr h, string text) {
        foreach (char ch in text) PostMessage(h, 0x0102, new IntPtr(ch), new IntPtr(1));
    }

    public static void Key(IntPtr h, int vk) {
        PostMessage(h, 0x0100, new IntPtr(vk), new IntPtr(1));
        PostMessage(h, 0x0101, new IntPtr(vk), new IntPtr(unchecked((int)0xC0000001)));
    }

    public static void Close(IntPtr h) { PostMessage(h, 0x0010, IntPtr.Zero, IntPtr.Zero); }
}
'@

[WinShot]::Aware()
function Handle($s) { [IntPtr][long]$s }

switch ($Action) {
    'launch' {
        $exe = $Rest[0]
        $more = @($Rest | Select-Object -Skip 1)
        $p = if ($more.Count) { Start-Process -FilePath $exe -ArgumentList $more -PassThru } else { Start-Process -FilePath $exe -PassThru }
        $h = [IntPtr]::Zero
        foreach ($i in 1..100) {
            Start-Sleep -Milliseconds 100
            $h = [WinShot]::Find([uint32]$p.Id)
            if ($h -ne [IntPtr]::Zero) { break }
        }
        if ($h -eq [IntPtr]::Zero) { Write-Error "no window appeared"; exit 1 }
        [WinShot]::Park($h)
        "pid $($p.Id) hwnd $([long]$h) client $([WinShot]::Info($h))"
    }
    'shot' { [WinShot]::Shot((Handle $Rest[0]), $Rest[1]); "saved $($Rest[1]) $([WinShot]::Info((Handle $Rest[0])))" }
    'click' { [WinShot]::Click((Handle $Rest[0]), [int]$Rest[1], [int]$Rest[2]) }
    'drag' { [WinShot]::Drag((Handle $Rest[0]), [int]$Rest[1], [int]$Rest[2], [int]$Rest[3], [int]$Rest[4]) }
    'wheel' { [WinShot]::Wheel((Handle $Rest[0]), [int]$Rest[1], [int]$Rest[2], [int]$Rest[3]) }
    'type' { [WinShot]::Type((Handle $Rest[0]), $Rest[1]) }
    'key' { [WinShot]::Key((Handle $Rest[0]), [int]$Rest[1]) }
    'size' { [WinShot]::Resize((Handle $Rest[0]), [int]$Rest[1], [int]$Rest[2]) }
    'close' { [WinShot]::Close((Handle $Rest[0])) }
    default { Write-Error "unknown action"; exit 2 }
}
