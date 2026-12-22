// Windows can enumerate modes on an inactive indirect output but reject GDI
// activation. Append exactly that output to the current CCD path list. Keep
// physical modes verbatim and do not allow Windows to substitute other modes.
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

internal static class DisplayPaths
{
    // DISPLAYCONFIG_PATH_INFO contains a 20-byte source and a 48-byte target.
    [StructLayout(LayoutKind.Sequential)]
    internal struct PathInfo
    {
        internal int SourceLow, SourceHigh, SourceId, SourceMode, SourceStatus;
        internal int TargetLow, TargetHigh, TargetId, TargetMode, Technology;
        internal int Rotation, Scaling, Rate, Divisor, ScanLine, Available, TargetStatus;
        internal int Flags;
    }

    // Preserve the entire source / target union returned by QueryDisplayConfig.
    [StructLayout(LayoutKind.Explicit, Size = 64)]
    internal struct ModeInfo
    {
        [FieldOffset(0)] internal int Type;
        [FieldOffset(4)] internal int Id;
        [FieldOffset(8)] internal int Low;
        [FieldOffset(12)] internal int High;
        [FieldOffset(16)] internal int Width;
        [FieldOffset(20)] internal int Height;
        [FieldOffset(24)] internal int Format;
        [FieldOffset(28)] internal int X;
        [FieldOffset(32)] internal int Y;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct SourceName
    {
        internal int Type, Size, Low, High, Id;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] internal string Name;
    }

    [DllImport("user32.dll")]
    private static extern int GetDisplayConfigBufferSizes(int flags, out int paths, out int modes);
    [DllImport("user32.dll")]
    private static extern int QueryDisplayConfig(int flags, ref int paths, [Out] PathInfo[] pathInfo,
        ref int modes, [Out] ModeInfo[] modeInfo, IntPtr topology);
    [DllImport("user32.dll")]
    private static extern int DisplayConfigGetDeviceInfo(ref SourceName source);
    [DllImport("user32.dll")]
    private static extern int SetDisplayConfig(int paths, PathInfo[] pathInfo, int modes, ModeInfo[] modeInfo, int flags);

    private const int AllPaths = 1, Active = 1, Source = 1, PixelFormat32 = 4;
    private const int Supplied = 0x20, Validate = 0x40, Apply = 0x80, Save = 0x200;

    private static void Check(int result, string action)
    {
        if (result != 0)
            throw new InvalidOperationException("Windows could not " + action + " the virtual display path (" + result + ").");
    }

    internal static string Name(PathInfo path)
    {
        var source = new SourceName {
            Type = Source, Size = Marshal.SizeOf(typeof(SourceName)),
            Low = path.SourceLow, High = path.SourceHigh, Id = path.SourceId
        };
        return DisplayConfigGetDeviceInfo(ref source) == 0 ? source.Name : null;
    }

    internal static PathInfo[] Read(out ModeInfo[] modes)
    {
        int nPaths, nModes;
        Check(GetDisplayConfigBufferSizes(AllPaths, out nPaths, out nModes), "enumerate");
        var paths = new PathInfo[nPaths];
        modes = new ModeInfo[nModes];
        Check(QueryDisplayConfig(AllPaths, ref nPaths, paths, ref nModes, modes, IntPtr.Zero), "query");
        Array.Resize(ref paths, nPaths);
        Array.Resize(ref modes, nModes);
        return paths;
    }

    internal static void Attach(string name, VirtualDisplay.Mode mode)
    {
        ModeInfo[] modes;
        var paths = new List<PathInfo>();
        PathInfo? candidate = null;
        foreach (PathInfo path in Read(out modes))
        {
            if ((path.Flags & Active) != 0)
            {
                if (Name(path) == name) throw new InvalidOperationException("The requested Windows display is already active.");
                paths.Add(path);
            }
            else if (path.Available != 0 && Name(path) == name)
            {
                if (candidate.HasValue) throw new InvalidOperationException("Multiple targets share this Windows display path.");
                candidate = path;
            }
        }
        if (paths.Count == 0 || !candidate.HasValue)
            throw new InvalidOperationException("No dedicated Windows virtual display path is available.");
        PathInfo added = candidate.Value;
        added.SourceMode = modes.Length;
        added.TargetMode = -1; // Windows chooses the matching target timing.
        added.Rotation = 1; // landscape
        added.Scaling = 128; // preferred
        added.Rate = mode.Hz;
        added.Divisor = 1;
        added.ScanLine = 1; // progressive
        added.Flags = Active;
        paths.Add(added);
        Array.Resize(ref modes, modes.Length + 1);
        modes[added.SourceMode] = new ModeInfo {
            Type = Source, Low = added.SourceLow, High = added.SourceHigh, Id = added.SourceId,
            Width = mode.Width, Height = mode.Height, Format = PixelFormat32, X = mode.X, Y = mode.Y
        };
        var requested = paths.ToArray();
        Check(SetDisplayConfig(requested.Length, requested, modes.Length, modes, Supplied | Validate), "validate");
        Check(SetDisplayConfig(requested.Length, requested, modes.Length, modes, Supplied | Apply | Save), "apply");
    }
}
