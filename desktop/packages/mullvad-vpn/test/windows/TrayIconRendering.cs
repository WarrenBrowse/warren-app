// Loads the tray icons through the same Win32 call Electron makes, and checks
// what Windows hands back. Kept to C# 5 so that Windows PowerShell's Add-Type
// compiles it on every runner, x64 and ARM64 alike.
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Windows.Forms;
using Microsoft.Win32;

public static class TrayIconRendering
{
    const uint IMAGE_ICON = 1;
    const uint LR_LOADFROMFILE = 0x10;
    const int DI_NORMAL = 3;
    const int SM_CXSMICON = 49;

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr LoadImage(IntPtr hinst, string name, uint type, int cx, int cy, uint load);

    [DllImport("user32.dll")]
    static extern bool DestroyIcon(IntPtr icon);

    [DllImport("user32.dll")]
    static extern bool GetIconInfo(IntPtr icon, out ICONINFO info);

    [DllImport("user32.dll")]
    static extern bool DrawIconEx(IntPtr hdc, int x, int y, IntPtr icon, int cx, int cy, int step, IntPtr brush, int flags);

    [DllImport("user32.dll")]
    static extern int GetSystemMetrics(int index);

    [DllImport("user32.dll")]
    static extern uint GetDpiForSystem();

    [DllImport("user32.dll")]
    static extern bool SetProcessDpiAwarenessContext(IntPtr value);

    [DllImport("gdi32.dll")]
    static extern int GetDIBits(IntPtr hdc, IntPtr bitmap, uint start, uint lines, byte[] bits, ref BITMAPINFOHEADER info, uint usage);

    [DllImport("gdi32.dll")]
    static extern bool DeleteObject(IntPtr obj);

    [DllImport("gdi32.dll")]
    static extern int GetObject(IntPtr obj, int size, out BITMAP bitmap);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern bool EnumDisplaySettings(string device, int mode, ref DEVMODE devMode);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern int ChangeDisplaySettings(ref DEVMODE devMode, int flags);

    [DllImport("user32.dll")]
    static extern int GetDisplayConfigBufferSizes(uint flags, out uint paths, out uint modes);

    [DllImport("user32.dll")]
    static extern int QueryDisplayConfig(uint flags, ref uint pathCount, [Out] DISPLAYCONFIG_PATH_INFO[] paths,
        ref uint modeCount, [Out] DISPLAYCONFIG_MODE_INFO[] modes, IntPtr topology);

    [DllImport("user32.dll")]
    static extern int DisplayConfigGetDeviceInfo(ref DPI_SCALE_GET packet);

    [DllImport("user32.dll")]
    static extern int DisplayConfigSetDeviceInfo(ref DPI_SCALE_SET packet);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern IntPtr FindWindow(string className, string title);

    [DllImport("user32.dll")]
    static extern uint GetDpiForWindow(IntPtr hwnd);

    [DllImport("user32.dll")]
    static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);

    [DllImport("user32.dll")]
    static extern IntPtr WindowFromPoint(POINT point);

    [DllImport("user32.dll")]
    static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct NOTIFYICONDATA
    {
        public int cbSize;
        public IntPtr hWnd;
        public uint uID;
        public uint uFlags;
        public uint uCallbackMessage;
        public IntPtr hIcon;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string szTip;
        public uint dwState;
        public uint dwStateMask;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string szInfo;
        public uint uVersion;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string szInfoTitle;
        public uint dwInfoFlags;
        public Guid guidItem;
        public IntPtr hBalloonIcon;
    }

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    static extern bool Shell_NotifyIcon(uint message, ref NOTIFYICONDATA data);

    [DllImport("user32.dll")]
    static extern IntPtr GetDC(IntPtr hwnd);

    [DllImport("user32.dll")]
    static extern int ReleaseDC(IntPtr hwnd, IntPtr hdc);

    [StructLayout(LayoutKind.Sequential)]
    struct ICONINFO
    {
        public bool fIcon;
        public int xHotspot;
        public int yHotspot;
        public IntPtr hbmMask;
        public IntPtr hbmColor;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct BITMAP
    {
        public int bmType;
        public int bmWidth;
        public int bmHeight;
        public int bmWidthBytes;
        public ushort bmPlanes;
        public ushort bmBitsPixel;
        public IntPtr bmBits;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct BITMAPINFOHEADER
    {
        public uint biSize;
        public int biWidth;
        public int biHeight;
        public ushort biPlanes;
        public ushort biBitCount;
        public uint biCompression;
        public uint biSizeImage;
        public int biXPelsPerMeter;
        public int biYPelsPerMeter;
        public uint biClrUsed;
        public uint biClrImportant;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct DEVMODE
    {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmDeviceName;
        public short dmSpecVersion;
        public short dmDriverVersion;
        public short dmSize;
        public short dmDriverExtra;
        public int dmFields;
        public int dmPositionX;
        public int dmPositionY;
        public int dmDisplayOrientation;
        public int dmDisplayFixedOutput;
        public short dmColor;
        public short dmDuplex;
        public short dmYResolution;
        public short dmTTOption;
        public short dmCollate;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmFormName;
        public short dmLogPixels;
        public int dmBitsPerPel;
        public int dmPelsWidth;
        public int dmPelsHeight;
        public int dmDisplayFlags;
        public int dmDisplayFrequency;
        public int dmICMMethod;
        public int dmICMIntent;
        public int dmMediaType;
        public int dmDitherType;
        public int dmReserved1;
        public int dmReserved2;
        public int dmPanningWidth;
        public int dmPanningHeight;
    }

    // Only the source of a path is read: the adapter and the source id the
    // scale is set on.
    [StructLayout(LayoutKind.Sequential, Size = 72)]
    struct DISPLAYCONFIG_PATH_INFO
    {
        public uint sourceAdapterLow;
        public int sourceAdapterHigh;
        public uint sourceId;
    }

    [StructLayout(LayoutKind.Sequential, Size = 64)]
    struct DISPLAYCONFIG_MODE_INFO
    {
        public int infoType;
    }

    // The packets Settings itself sends to read and set a display's scale
    // (DISPLAYCONFIG_DEVICE_INFO_GET_DPI_SCALE = -3, SET = -4). The scale is an
    // index into 100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500 %,
    // relative to the one Windows recommends for the display.
    [StructLayout(LayoutKind.Sequential)]
    struct DPI_SCALE_GET
    {
        public int type;
        public uint size;
        public uint adapterLow;
        public int adapterHigh;
        public uint id;
        public int minRelative;
        public int currentRelative;
        public int maxRelative;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct DPI_SCALE_SET
    {
        public int type;
        public uint size;
        public uint adapterLow;
        public int adapterHigh;
        public uint id;
        public int relative;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct POINT
    {
        public int x;
        public int y;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct RECT
    {
        public int left;
        public int top;
        public int right;
        public int bottom;
    }

    static readonly int[] DisplayScales = { 100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500 };

    public class Pixels
    {
        public int Size;
        public byte[] Bgra;
    }

    // Every display scale Windows offers, preset or custom, asks the tray for
    // a small icon of MulDiv(16, dpi, 96) pixels: 16 at 100 % up to 80 at 500 %.
    public static readonly int MinSize = 16;
    public static readonly int MaxSize = 80;

    // SM_CXSMICON at a display scale: MulDiv(16, dpi, 96), dpi = 96 * scale / 100.
    public static int SmallIconSize(int scale)
    {
        return (int)Math.Round(16.0 * scale / 100.0, MidpointRounding.AwayFromZero);
    }

    public static void MakeDpiAware()
    {
        // Electron's process is per-monitor aware (v2), so it reads the real
        // small icon size; a harness left unaware would read a virtualised 16.
        SetProcessDpiAwarenessContext(new IntPtr(-4));
    }

    public static string Environment()
    {
        return string.Format("system DPI {0}, SM_CXSMICON {1}, screen {2}x{3}",
            GetDpiForSystem(), GetSystemMetrics(SM_CXSMICON),
            Screen.PrimaryScreen.Bounds.Width, Screen.PrimaryScreen.Bounds.Height);
    }

    // What Windows hands the tray: LoadImage at the requested size, read back.
    public static Pixels LoadAsWindowsDoes(string path, int size)
    {
        IntPtr icon = LoadImage(IntPtr.Zero, path, IMAGE_ICON, size, size, LR_LOADFROMFILE);
        if (icon == IntPtr.Zero)
        {
            throw new Exception("LoadImage failed for " + path + " at " + size + ": " + Marshal.GetLastWin32Error());
        }
        try
        {
            return ReadIcon(icon);
        }
        finally
        {
            DestroyIcon(icon);
        }
    }

    static Pixels ReadIcon(IntPtr icon)
    {
        ICONINFO info;
        if (!GetIconInfo(icon, out info))
        {
            throw new Exception("GetIconInfo failed");
        }
        try
        {
            BITMAP bm;
            GetObject(info.hbmColor, Marshal.SizeOf(typeof(BITMAP)), out bm);
            BITMAPINFOHEADER header = new BITMAPINFOHEADER();
            header.biSize = (uint)Marshal.SizeOf(typeof(BITMAPINFOHEADER));
            header.biWidth = bm.bmWidth;
            header.biHeight = -bm.bmHeight;
            header.biPlanes = 1;
            header.biBitCount = 32;
            byte[] bits = new byte[bm.bmWidth * bm.bmHeight * 4];
            IntPtr hdc = GetDC(IntPtr.Zero);
            try
            {
                if (GetDIBits(hdc, info.hbmColor, 0, (uint)bm.bmHeight, bits, ref header, 0) == 0)
                {
                    throw new Exception("GetDIBits failed");
                }
            }
            finally
            {
                ReleaseDC(IntPtr.Zero, hdc);
            }
            Pixels result = new Pixels();
            result.Size = bm.bmWidth;
            result.Bgra = bits;
            return result;
        }
        finally
        {
            DeleteObject(info.hbmColor);
            DeleteObject(info.hbmMask);
        }
    }

    // The full-colour image the .ico itself holds at `size`, or null.
    public static Pixels Entry(string path, int size)
    {
        byte[] file = File.ReadAllBytes(path);
        int count = BitConverter.ToUInt16(file, 4);
        for (int i = 0; i < count; i++)
        {
            int at = 6 + 16 * i;
            int width = file[at] == 0 ? 256 : file[at];
            int bpp = BitConverter.ToUInt16(file, at + 6);
            int length = BitConverter.ToInt32(file, at + 8);
            int offset = BitConverter.ToInt32(file, at + 12);
            if (width != size || bpp != 32)
            {
                continue;
            }
            byte[] data = new byte[length];
            Array.Copy(file, offset, data, 0, length);
            if (data[0] == 0x89 && data[1] == 0x50)
            {
                return DecodePng(data, size);
            }
            return DecodeBmp(data, size);
        }
        return null;
    }

    static Pixels DecodePng(byte[] data, int size)
    {
        using (MemoryStream stream = new MemoryStream(data))
        using (Bitmap bitmap = new Bitmap(stream))
        {
            BitmapData locked = bitmap.LockBits(new Rectangle(0, 0, size, size), ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
            byte[] bits = new byte[size * size * 4];
            for (int y = 0; y < size; y++)
            {
                Marshal.Copy(new IntPtr(locked.Scan0.ToInt64() + (long)y * locked.Stride), bits, y * size * 4, size * 4);
            }
            bitmap.UnlockBits(locked);
            Pixels result = new Pixels();
            result.Size = size;
            result.Bgra = bits;
            return result;
        }
    }

    static Pixels DecodeBmp(byte[] data, int size)
    {
        int headerSize = BitConverter.ToInt32(data, 0);
        byte[] bits = new byte[size * size * 4];
        for (int y = 0; y < size; y++)
        {
            Array.Copy(data, headerSize + (size - 1 - y) * size * 4, bits, y * size * 4, size * 4);
        }
        Pixels result = new Pixels();
        result.Size = size;
        result.Bgra = bits;
        return result;
    }

    // Empty when Windows hands back exactly the pixels drawn for that size: the
    // same opacity everywhere, the soft edges included, and the same colour
    // wherever the icon paints.
    public static string Check(string path, int size)
    {
        Pixels drawn = Entry(path, size);
        if (drawn == null)
        {
            return "no full-colour image at " + size + " px, Windows stretches another one";
        }
        Pixels loaded = LoadAsWindowsDoes(path, size);
        if (loaded.Size != size)
        {
            return "Windows handed back " + loaded.Size + " px for " + size;
        }
        int differ = 0;
        for (int i = 0; i < size * size; i++)
        {
            byte a = loaded.Bgra[i * 4 + 3];
            if (a != drawn.Bgra[i * 4 + 3])
            {
                differ++;
            }
            else if (a != 0 && (loaded.Bgra[i * 4] != drawn.Bgra[i * 4] || loaded.Bgra[i * 4 + 1] != drawn.Bgra[i * 4 + 1] || loaded.Bgra[i * 4 + 2] != drawn.Bgra[i * 4 + 2]))
            {
                differ++;
            }
        }
        return differ > 0 ? differ + " pixels differ from the drawing at " + size + " px" : "";
    }

    // The icons as the taskbar draws them, at the size each display scale asks
    // for, on the light and the dark taskbar.
    public static void RenderSheet(string[] paths, string[] labels, int[] scales, Color background, Color ink, string output, int zoom)
    {
        int cell = 96;
        int labelWidth = 110;
        int width = labelWidth + cell * paths.Length;
        int height = 30 + cell * scales.Length;
        using (Bitmap sheet = new Bitmap(width, height, PixelFormat.Format24bppRgb))
        {
            using (Graphics g = Graphics.FromImage(sheet))
            {
                g.Clear(background);
                using (Font font = new Font("Segoe UI", 9))
                using (Brush brush = new SolidBrush(ink))
                {
                    for (int c = 0; c < labels.Length; c++)
                    {
                        g.DrawString(labels[c], font, brush, labelWidth + c * cell + 4, 6);
                    }
                    for (int r = 0; r < scales.Length; r++)
                    {
                        int size = SmallIconSize(scales[r]);
                        g.DrawString(scales[r] + " %  (" + size + " px)", font, brush, 6, 30 + r * cell + cell / 2 - 8);
                    }
                }
                IntPtr hdc = g.GetHdc();
                try
                {
                    for (int r = 0; r < scales.Length; r++)
                    {
                        int size = SmallIconSize(scales[r]);
                        for (int c = 0; c < paths.Length; c++)
                        {
                            IntPtr icon = LoadImage(IntPtr.Zero, paths[c], IMAGE_ICON, size, size, LR_LOADFROMFILE);
                            int x = labelWidth + c * cell + (cell - size) / 2;
                            int y = 30 + r * cell + (cell - size) / 2;
                            DrawIconEx(hdc, x, y, icon, size, size, 0, IntPtr.Zero, DI_NORMAL);
                            DestroyIcon(icon);
                        }
                    }
                }
                finally
                {
                    g.ReleaseHdc(hdc);
                }
            }
            sheet.Save(output, ImageFormat.Png);
            if (zoom > 1)
            {
                using (Bitmap big = new Bitmap(width * zoom, height * zoom, PixelFormat.Format24bppRgb))
                using (Graphics g = Graphics.FromImage(big))
                {
                    g.InterpolationMode = System.Drawing.Drawing2D.InterpolationMode.NearestNeighbor;
                    g.PixelOffsetMode = System.Drawing.Drawing2D.PixelOffsetMode.Half;
                    g.DrawImage(sheet, 0, 0, width * zoom, height * zoom);
                    big.Save(output.Replace(".png", "-x" + zoom + ".png"), ImageFormat.Png);
                }
            }
        }
    }

    // Shows the icons in the real notification area, loaded the way Electron
    // loads them, and photographs the taskbar.
    public static string ShowInTray(string[] paths, string screenshot, int seconds)
    {
        int size = GetSystemMetrics(SM_CXSMICON);
        using (TrayIcons shown = new TrayIcons(paths, size))
        {
            Pump(seconds);
            using (Bitmap shot = Grab(Screen.PrimaryScreen.Bounds))
            {
                Save(shot, screenshot, 1);
            }
            return "small icon " + size + " px, " + shown.Promoted + " tray entries promoted";
        }
    }

    public class TaskbarResult
    {
        public string Log = "";
        public List<string> Failures = new List<string>();
    }

    // What one way of putting the icons in the tray did at a scale: the size of
    // the images it handed the taskbar, and what to take down afterwards.
    sealed class Shown : IDisposable
    {
        public int Size;
        public IDisposable Undo;

        public void Dispose()
        {
            if (Undo != null)
            {
                Undo.Dispose();
            }
        }
    }

    // The icons put in the tray by this process, each loaded with LoadImage at
    // the small icon size of the scale: what a user signed in at that scale
    // gets from Electron's own LoadImage(SM_CXSMICON).
    public static TaskbarResult TaskbarAtEveryScale(string[] paths, string outDir, string prefix)
    {
        return StepScales(paths, outDir, prefix, delegate (int slot)
        {
            Pump(4);
            Shown shown = new Shown();
            shown.Size = slot;
            shown.Undo = new TrayIcons(paths, slot);
            return shown;
        });
    }

    // The icons put in the tray by tray-electron.cjs, a real Electron that
    // picks the image of each .ico itself and follows the scale as the app
    // does. It writes the size it handed the tray to `shownFile`, then
    // "<size> hide" and "<size> show" where the app hides its icons a moment
    // once the taskbar has settled after a scale change. The app does that
    // through windows-utils, which the harness does not build, so this makes
    // the same Shell_NotifyIcon calls on Electron's icons. A scale change the
    // app does not follow that way leaves the notification area where the
    // taskbar laid it out, which is what the photograph then shows.
    public static TaskbarResult ElectronTaskbarAtEveryScale(string[] paths, string outDir, string prefix, string shownFile)
    {
        IntPtr host = FindWindow("Electron_NotifyIconHostWindow", null);
        int previous = 0;
        return StepScales(paths, outDir, prefix, delegate (int slot)
        {
            Shown shown = new Shown();
            bool changed = previous != 0 && previous != slot;
            // "<size> <mark>": the file still holds the previous scale's
            // "show" when this step starts, which must not count for it.
            string acted = "";
            DateTime end = DateTime.Now.AddSeconds(20);
            while (DateTime.Now < end)
            {
                Application.DoEvents();
                Thread.Sleep(20);
                string[] written = File.Exists(shownFile) ? File.ReadAllText(shownFile).Trim().Split(' ') : new string[0];
                int size;
                if (written.Length == 0 || !int.TryParse(written[0], out size))
                {
                    continue;
                }
                shown.Size = size;
                string mark = written.Length > 1 ? written[1] : "";
                if ((mark == "hide" || mark == "show") && size + " " + mark != acted)
                {
                    SetHidden(host, mark == "hide");
                    acted = size + " " + mark;
                }
                if (size == slot && (!changed || acted == slot + " show"))
                {
                    break;
                }
            }
            previous = slot;
            return shown;
        });
    }

    // What windows-utils' setTrayIconsHidden does to the app's icons: hides or
    // shows every icon Electron may have numbered (from 2) on its window.
    static void SetHidden(IntPtr host, bool hidden)
    {
        for (uint id = 2; id <= 33; id++)
        {
            NOTIFYICONDATA data = new NOTIFYICONDATA();
            data.cbSize = Marshal.SizeOf(typeof(NOTIFYICONDATA));
            data.hWnd = host;
            data.uID = id;
            data.uFlags = 8;
            data.dwState = hidden ? 1u : 0u;
            data.dwStateMask = 1;
            Shell_NotifyIcon(1, ref data);
        }
    }

    // Steps the primary display through every scale Windows allows on it, the
    // way Settings does, puts the icons in the tray at each, photographs the
    // notification area and looks for each drawing in it, pixel for pixel. The
    // resolution is raised first: Windows offers no scale above 100 % on the
    // 1024 x 768 a hosted runner starts at.
    static TaskbarResult StepScales(string[] paths, string outDir, string prefix, Func<int, Shown> show)
    {
        TaskbarResult result = new TaskbarResult();
        IntPtr taskbar = FindWindow("Shell_TrayWnd", null);
        if (taskbar == IntPtr.Zero || !InView(taskbar))
        {
            result.Log = "the taskbar is not in view (the session sits at the Windows setup screen), nothing to photograph";
            return result;
        }
        StringBuilder log = new StringBuilder();
        log.Append(RaiseResolution()).Append(". ");
        Pump(3);
        uint adapterLow, id;
        int adapterHigh;
        PrimarySource(out adapterLow, out adapterHigh, out id);
        DPI_SCALE_GET range = ScaleRange(adapterLow, adapterHigh, id);
        int recommended = -range.minRelative;
        int highest = Math.Min(DisplayScales.Length - 1, recommended + range.maxRelative);
        log.Append("scales offered: 100 to " + DisplayScales[highest] + " %. ");
        try
        {
            for (int index = 0; index <= highest; index++)
            {
                int scale = DisplayScales[index];
                SetScale(adapterLow, adapterHigh, id, index - recommended);
                uint dpi = (uint)(96 * scale / 100);
                int slot = (int)((16 * dpi + 48) / 96);
                using (Shown shown = show(slot))
                {
                    Pump(3);
                    if (GetDpiForWindow(taskbar) != dpi)
                    {
                        result.Failures.Add(prefix + " at " + scale + " %: the taskbar is at " + GetDpiForWindow(taskbar) + " dpi");
                    }
                    RECT rect;
                    GetWindowRect(taskbar, out rect);
                    int keep = Math.Min(rect.right - rect.left, (int)(dpi * 420 / 96));
                    Rectangle tray = new Rectangle(rect.right - keep, rect.top, keep, rect.bottom - rect.top);
                    using (Bitmap shot = Grab(tray))
                    {
                        Save(shot, Path.Combine(outDir, prefix + "-" + scale + ".png"), Math.Max(2, 8 * 96 / (int)dpi));
                        int exact = 0;
                        if (shown.Size != slot)
                        {
                            result.Failures.Add(prefix + " at " + scale + " %: images of " + shown.Size + " px in slots of " + slot + " px");
                        }
                        foreach (string path in paths)
                        {
                            Pixels drawing = Entry(path, slot);
                            if (drawing != null && ShowsExactly(shot, drawing))
                            {
                                exact++;
                            }
                            else
                            {
                                result.Failures.Add(prefix + " at " + scale + " %: " + Label(path) + " is not on the taskbar pixel for pixel");
                            }
                        }
                        log.Append(scale + " %: slots of " + slot + " px, " + exact + " of " + paths.Length + " icons shown pixel for pixel. ");
                    }
                }
            }
        }
        finally
        {
            SetScale(adapterLow, adapterHigh, id, range.currentRelative);
            Pump(2);
        }
        result.Log = log.ToString().Trim();
        return result;
    }

    static string Label(string path)
    {
        return Path.GetFileName(Path.GetDirectoryName(path)) + "/" + Path.GetFileName(path);
    }

    // Whether the taskbar is what the screen shows where it sits: a runner
    // still at the Windows setup screen has one, under the setup window.
    static bool InView(IntPtr taskbar)
    {
        RECT rect;
        GetWindowRect(taskbar, out rect);
        POINT point;
        point.x = rect.right - 60;
        point.y = (rect.top + rect.bottom) / 2;
        IntPtr hit = WindowFromPoint(point);
        return hit != IntPtr.Zero && GetAncestor(hit, 2) == taskbar;
    }

    // How far a soft edge pixel on screen may sit from the drawing laid over the
    // taskbar: the rounding of the blend, and the grain of the taskbar's own
    // material behind the icon.
    const int EdgeTolerance = 8;

    // Whether the screen shows a drawing somewhere exactly as drawn: every
    // opaque pixel in its own colour, and every soft edge pixel as its share of
    // the icon laid over the taskbar behind it. A stretched image, or one the
    // taskbar set off the pixel grid, moves both.
    static bool ShowsExactly(Bitmap shot, Pixels drawing)
    {
        BitmapData locked = shot.LockBits(new Rectangle(0, 0, shot.Width, shot.Height), ImageLockMode.ReadOnly, PixelFormat.Format24bppRgb);
        int stride = locked.Stride;
        byte[] screen = new byte[stride * shot.Height];
        Marshal.Copy(locked.Scan0, screen, 0, screen.Length);
        shot.UnlockBits(locked);
        int n = drawing.Size;
        List<int[]> ink = new List<int[]>();
        List<int[]> edge = new List<int[]>();
        List<int[]> clear = new List<int[]>();
        for (int y = 0; y < n; y++)
        {
            for (int x = 0; x < n; x++)
            {
                int at = (y * n + x) * 4;
                int[] p = new int[] { x, y, drawing.Bgra[at], drawing.Bgra[at + 1], drawing.Bgra[at + 2], drawing.Bgra[at + 3] };
                if (p[5] == 255)
                {
                    ink.Add(p);
                }
                else if (p[5] == 0)
                {
                    clear.Add(p);
                }
                else
                {
                    edge.Add(p);
                }
            }
        }
        for (int oy = 0; oy + n <= shot.Height; oy++)
        {
            for (int ox = 0; ox + n <= shot.Width; ox++)
            {
                bool match = true;
                foreach (int[] p in ink)
                {
                    int at = (oy + p[1]) * stride + (ox + p[0]) * 3;
                    if (screen[at] != p[2] || screen[at + 1] != p[3] || screen[at + 2] != p[4])
                    {
                        match = false;
                        break;
                    }
                }
                if (match && EdgesMatch(screen, stride, ox, oy, edge, clear))
                {
                    return true;
                }
            }
        }
        return false;
    }

    // The soft pixels of a drawing placed at (ox, oy), against the taskbar
    // colour read where the drawing is clear.
    static bool EdgesMatch(byte[] screen, int stride, int ox, int oy, List<int[]> edge, List<int[]> clear)
    {
        double[] panel = new double[3];
        foreach (int[] p in clear)
        {
            int at = (oy + p[1]) * stride + (ox + p[0]) * 3;
            for (int c = 0; c < 3; c++)
            {
                panel[c] += screen[at + c];
            }
        }
        for (int c = 0; c < 3; c++)
        {
            panel[c] /= Math.Max(1, clear.Count);
        }
        foreach (int[] p in edge)
        {
            int at = (oy + p[1]) * stride + (ox + p[0]) * 3;
            double share = p[5] / 255.0;
            for (int c = 0; c < 3; c++)
            {
                double expected = p[2 + c] * share + panel[c] * (1 - share);
                if (Math.Abs(screen[at + c] - expected) > EdgeTolerance)
                {
                    return false;
                }
            }
        }
        return true;
    }

    static string RaiseResolution()
    {
        DEVMODE best = new DEVMODE();
        best.dmSize = (short)Marshal.SizeOf(typeof(DEVMODE));
        DEVMODE mode = best;
        for (int i = 0; EnumDisplaySettings(null, i, ref mode); i++)
        {
            if (mode.dmBitsPerPel >= 32 && (long)mode.dmPelsWidth * mode.dmPelsHeight > (long)best.dmPelsWidth * best.dmPelsHeight)
            {
                best = mode;
            }
            mode = new DEVMODE();
            mode.dmSize = (short)Marshal.SizeOf(typeof(DEVMODE));
        }
        if (best.dmPelsWidth == 0)
        {
            return "no display mode listed";
        }
        best.dmFields = 0x80000 | 0x100000;
        int result = ChangeDisplaySettings(ref best, 0);
        return "resolution " + best.dmPelsWidth + "x" + best.dmPelsHeight + (result == 0 ? "" : " refused (" + result + ")");
    }

    static void PrimarySource(out uint adapterLow, out int adapterHigh, out uint id)
    {
        const uint QDC_ONLY_ACTIVE_PATHS = 2;
        uint pathCount, modeCount;
        Win32(GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, out pathCount, out modeCount), "GetDisplayConfigBufferSizes");
        DISPLAYCONFIG_PATH_INFO[] paths = new DISPLAYCONFIG_PATH_INFO[pathCount];
        DISPLAYCONFIG_MODE_INFO[] modes = new DISPLAYCONFIG_MODE_INFO[modeCount];
        Win32(QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, ref pathCount, paths, ref modeCount, modes, IntPtr.Zero), "QueryDisplayConfig");
        adapterLow = paths[0].sourceAdapterLow;
        adapterHigh = paths[0].sourceAdapterHigh;
        id = paths[0].sourceId;
    }

    static DPI_SCALE_GET ScaleRange(uint adapterLow, int adapterHigh, uint id)
    {
        DPI_SCALE_GET packet = new DPI_SCALE_GET();
        packet.type = -3;
        packet.size = (uint)Marshal.SizeOf(typeof(DPI_SCALE_GET));
        packet.adapterLow = adapterLow;
        packet.adapterHigh = adapterHigh;
        packet.id = id;
        Win32(DisplayConfigGetDeviceInfo(ref packet), "DisplayConfigGetDeviceInfo");
        return packet;
    }

    static void SetScale(uint adapterLow, int adapterHigh, uint id, int relative)
    {
        DPI_SCALE_SET packet = new DPI_SCALE_SET();
        packet.type = -4;
        packet.size = (uint)Marshal.SizeOf(typeof(DPI_SCALE_SET));
        packet.adapterLow = adapterLow;
        packet.adapterHigh = adapterHigh;
        packet.id = id;
        packet.relative = relative;
        Win32(DisplayConfigSetDeviceInfo(ref packet), "DisplayConfigSetDeviceInfo");
    }

    static void Win32(int result, string call)
    {
        if (result != 0)
        {
            throw new Exception(call + " failed: " + result);
        }
    }

    // A screen area as it is, and nearest-neighbour enlarged so each of its
    // pixels can be seen.
    static Bitmap Grab(Rectangle area)
    {
        Bitmap shot = new Bitmap(area.Width, area.Height, PixelFormat.Format24bppRgb);
        using (Graphics g = Graphics.FromImage(shot))
        {
            g.CopyFromScreen(area.Location, Point.Empty, area.Size);
        }
        return shot;
    }

    static void Save(Bitmap shot, string output, int zoom)
    {
        shot.Save(output, ImageFormat.Png);
        if (zoom > 1)
        {
            using (Bitmap big = new Bitmap(shot.Width * zoom, shot.Height * zoom, PixelFormat.Format24bppRgb))
            using (Graphics g = Graphics.FromImage(big))
            {
                g.InterpolationMode = System.Drawing.Drawing2D.InterpolationMode.NearestNeighbor;
                g.PixelOffsetMode = System.Drawing.Drawing2D.PixelOffsetMode.Half;
                g.DrawImage(shot, 0, 0, shot.Width * zoom, shot.Height * zoom);
                big.Save(output.Replace(".png", "-x" + zoom + ".png"), ImageFormat.Png);
            }
        }
    }

    // Tray entries for a set of icons, each loaded at `size` the way Electron
    // loads them, pinned to the taskbar rather than left in the overflow.
    sealed class TrayIcons : IDisposable
    {
        readonly List<NotifyIcon> shown = new List<NotifyIcon>();
        readonly List<IntPtr> handles = new List<IntPtr>();
        public readonly int Promoted;

        public TrayIcons(string[] paths, int size)
        {
            foreach (string path in paths)
            {
                IntPtr handle = LoadImage(IntPtr.Zero, path, IMAGE_ICON, size, size, LR_LOADFROMFILE);
                handles.Add(handle);
                NotifyIcon notify = new NotifyIcon();
                notify.Icon = Icon.FromHandle(handle);
                notify.Text = Path.GetFileNameWithoutExtension(path);
                notify.Visible = true;
                shown.Add(notify);
            }
            Pump(2);
            Promoted = Promote();
            if (Promoted > 0)
            {
                foreach (NotifyIcon notify in shown)
                {
                    notify.Visible = false;
                }
                Pump(1);
                foreach (NotifyIcon notify in shown)
                {
                    notify.Visible = true;
                }
            }
        }

        public void Dispose()
        {
            foreach (NotifyIcon notify in shown)
            {
                notify.Visible = false;
                notify.Dispose();
            }
            foreach (IntPtr handle in handles)
            {
                DestroyIcon(handle);
            }
            Pump(1);
        }
    }

    static void Pump(int seconds)
    {
        DateTime end = DateTime.Now.AddSeconds(seconds);
        while (DateTime.Now < end)
        {
            Application.DoEvents();
            Thread.Sleep(50);
        }
    }

    // Windows 11 parks a new tray icon in the overflow flyout; its settings
    // key carries the switch that pins it to the taskbar. Entries are keyed by
    // executable, so this pins the harness's own icons and Electron's.
    public static int Promote()
    {
        int promoted = 0;
        using (RegistryKey root = Registry.CurrentUser.OpenSubKey(@"Control Panel\NotifyIconSettings", true))
        {
            if (root == null)
            {
                return 0;
            }
            foreach (string name in root.GetSubKeyNames())
            {
                using (RegistryKey entry = root.OpenSubKey(name, true))
                {
                    object exe = entry == null ? null : entry.GetValue("ExecutablePath");
                    string executable = exe == null ? "" : exe.ToString().ToLowerInvariant();
                    if (executable.Contains("powershell") || executable.Contains("electron"))
                    {
                        entry.SetValue("IsPromoted", 1, RegistryValueKind.DWord);
                        promoted++;
                    }
                }
            }
        }
        return promoted;
    }
}
