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

    // Empty when Windows hands back exactly the pixels drawn for that size,
    // every one of them fully opaque or fully transparent.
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
        int soft = 0;
        int differ = 0;
        for (int i = 0; i < size * size; i++)
        {
            byte a = loaded.Bgra[i * 4 + 3];
            if (a != 0 && a != 255)
            {
                soft++;
            }
            if (a != drawn.Bgra[i * 4 + 3])
            {
                differ++;
            }
            else if (a == 255 && (loaded.Bgra[i * 4] != drawn.Bgra[i * 4] || loaded.Bgra[i * 4 + 1] != drawn.Bgra[i * 4 + 1] || loaded.Bgra[i * 4 + 2] != drawn.Bgra[i * 4 + 2]))
            {
                differ++;
            }
        }
        StringBuilder problems = new StringBuilder();
        if (differ > 0)
        {
            problems.Append(differ + " pixels differ from the drawing at " + size + " px. ");
        }
        if (soft > 0)
        {
            problems.Append(soft + " semi-transparent pixels at " + size + " px. ");
        }
        return problems.ToString().Trim();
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
        List<NotifyIcon> shown = new List<NotifyIcon>();
        List<IntPtr> handles = new List<IntPtr>();
        try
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
            int promoted = Promote();
            if (promoted > 0)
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
            Pump(seconds);
            Rectangle bounds = Screen.PrimaryScreen.Bounds;
            using (Bitmap shot = new Bitmap(bounds.Width, bounds.Height, PixelFormat.Format24bppRgb))
            {
                using (Graphics g = Graphics.FromImage(shot))
                {
                    g.CopyFromScreen(bounds.Location, Point.Empty, bounds.Size);
                }
                shot.Save(screenshot, ImageFormat.Png);
            }
            return "small icon " + size + " px, " + promoted + " tray entries promoted";
        }
        finally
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
    // key carries the switch that pins it to the taskbar.
    static int Promote()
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
                    if (exe != null && exe.ToString().ToLowerInvariant().Contains("powershell"))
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
