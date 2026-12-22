// A single user-reserved MttVDD output. No driver, service or elevation changes
// at run time. GDI names can change on every attach, so never save DISPLAYn.
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Web.Script.Serialization;

internal static class VirtualDisplay
{
    private static readonly string Reservation = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "OKOM", "virtual-display.txt");

    internal sealed class Output
    {
        internal string Name, Key;
        internal bool Vdd, DefaultMonitor, Primary, Active, Cloned;
        internal Mode Current;
    }

    // DEVMODEW display fields, independent of x86/x64 pointer size.
    [StructLayout(LayoutKind.Explicit, Size = 220)]
    internal struct Mode
    {
        [FieldOffset(68)] public ushort Size;
        [FieldOffset(72)] public int Fields;
        [FieldOffset(76)] public int X;
        [FieldOffset(80)] public int Y;
        [FieldOffset(84)] public int Orientation;
        [FieldOffset(168)] public int Bits;
        [FieldOffset(172)] public int Width;
        [FieldOffset(176)] public int Height;
        [FieldOffset(180)] public int Flags;
        [FieldOffset(184)] public int Hz;
        public bool Matches(int width, int height, int? x = null, int? y = null)
        {
            return Width == width && Height == height && Hz == 60 && Orientation == 0
                && (!x.HasValue || X == x.Value) && (!y.HasValue || Y == y.Value);
        }
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct Device
    {
        public int Size;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Name;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Description;
        public int Flags;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Id;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Key;
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern bool EnumDisplayDevices(string device, int index, ref Device data, int flags);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern bool EnumDisplaySettings(string name, int index, ref Mode mode);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int ChangeDisplaySettingsEx(string name, ref Mode mode, IntPtr hwnd, int flags, IntPtr param);

    private const int Attached = 1, Primary = 4, CurrentSettings = -1;
    private const int Position = 0x20, Orientation = 0x80, Bits = 0x40000, Width = 0x80000, Height = 0x100000,
        Flags = 0x200000, Frequency = 0x400000;
    private const int UpdateRegistry = 1, Test = 2;

    private static IEnumerable<Device> Devices(string parent)
    {
        for (int i = 0; ; i++)
        {
            Device device = new Device { Size = Marshal.SizeOf(typeof(Device)) };
            if (!EnumDisplayDevices(parent, i, ref device, 0)) yield break;
            yield return device;
        }
    }

    private static bool IsVdd(Device adapter)
    {
        return string.Equals(adapter.Description, "Virtual Display Driver", StringComparison.OrdinalIgnoreCase)
            && (string.Equals(adapter.Id, @"ROOT\MttVDD", StringComparison.OrdinalIgnoreCase)
                || string.Equals(adapter.Id, "MttVDD", StringComparison.OrdinalIgnoreCase)
                || adapter.Id.StartsWith(@"ROOT\MttVDD\", StringComparison.OrdinalIgnoreCase));
    }

    private static Mode EmptyMode()
    {
        return new Mode { Size = (ushort)Marshal.SizeOf(typeof(Mode)) };
    }

    private static List<Output> Read()
    {
        var outputs = new List<Output>();
        foreach (Device adapter in Devices(null))
        {
            bool vdd = IsVdd(adapter), active = (adapter.Flags & Attached) != 0;
            if (!vdd && !active) continue;
            var mode = EmptyMode();
            if (active && !EnumDisplaySettings(adapter.Name, CurrentSettings, ref mode))
                throw new InvalidOperationException("Windows is changing displays. Try again.");
            var monitors = vdd ? Devices(adapter.Name).ToArray() : new Device[0];
            outputs.Add(new Output {
                Name = adapter.Name, Key = adapter.Key, Vdd = vdd, Active = active,
                Primary = (adapter.Flags & Primary) != 0, Current = mode,
                DefaultMonitor = monitors.Any(m => m.Id.StartsWith(@"MONITOR\MTT1337\", StringComparison.OrdinalIgnoreCase)),
                Cloned = monitors.Count(m => (m.Flags & Attached) != 0) > 1
            });
        }
        return outputs;
    }

    internal static Output Select(List<Output> outputs, string key)
    {
        // Unused GDI source slots can share the driver's hardware ID. Require
        // the stock EDID on registration and the same adapter key afterwards.
        var devices = outputs.Where(o => o.Vdd && (o.DefaultMonitor || o.Active
            || (key != null && string.Equals(key, o.Key, StringComparison.OrdinalIgnoreCase)))).ToList();
        if (devices.Count != 1)
            throw new InvalidOperationException("OKOM needs one dedicated Virtual Display Driver monitor. Check windows/virtual-display/README.md.");
        Output output = devices[0];
        if (string.IsNullOrWhiteSpace(output.Key) || (key != null && !string.Equals(key, output.Key, StringComparison.OrdinalIgnoreCase)))
            throw new InvalidOperationException("The dedicated Windows display has changed. Register it again.");
        if (key == null && (!output.Active || !output.DefaultMonitor))
            throw new InvalidOperationException("Set the stock Virtual Display Driver monitor to Extend in Windows Display settings before registration.");
        return output;
    }

    internal static void CheckSecondary(List<Output> outputs, Output output)
    {
        if (output.Primary || !outputs.Any(o => !o.Vdd && o.Active && o.Primary))
            throw new InvalidOperationException("Make a physical screen your main Windows display first.");
        if (output.Cloned || (output.Active && outputs.Any(o => o != output && o.Active
            && o.Current.X == output.Current.X && o.Current.Y == output.Current.Y)))
            throw new InvalidOperationException("Set the virtual display to Extend in Windows Display settings first.");
    }

    private static Mode FindMode(Output output, int width, int height)
    {
        for (int i = 0; ; i++)
        {
            Mode mode = EmptyMode();
            if (!EnumDisplaySettings(output.Name, i, ref mode)) break;
            if (mode.Matches(width, height) && mode.Bits == 32 && (mode.Flags & 2) == 0)
                return mode;
        }
        throw new InvalidOperationException("The VDD driver does not advertise the requested resolution at 60 Hz.");
    }

    private static void CheckPosition(List<Output> outputs, Output output, Mode mode)
    {
        bool adjacent = false;
        foreach (var other in outputs.Where(o => o.Active && o != output))
        {
            Mode m = other.Current;
            long dx = Math.Min((long)mode.X + mode.Width, (long)m.X + m.Width) - Math.Max(mode.X, m.X);
            long dy = Math.Min((long)mode.Y + mode.Height, (long)m.Y + m.Height) - Math.Max(mode.Y, m.Y);
            if (dx > 0 && dy > 0)
                throw new InvalidOperationException("The Windows virtual display would overlap another screen.");
            if ((dx == 0 && dy > 0) || (dy == 0 && dx > 0)) adjacent = true;
        }
        if (!adjacent)
            throw new InvalidOperationException("The Windows virtual display must share an edge with another screen.");
    }

    internal static Mode Plan(List<Output> outputs, Output output, Mode mode, int? x = null, int? y = null)
    {
        CheckSecondary(outputs, output);
        // Request only geometry on detach. Zero BPP or zero Hz gives
        // DISP_CHANGE_BADMODE on the 26.12.3 indirect display.
        mode.Fields = Position | Width | Height;
        if (mode.Width == 0) return mode; // zero-sized secondary detaches
        if (output.Active)
        {
            if (output.Current.Matches(mode.Width, mode.Height)) mode.Fields = Position;
            else mode.Fields |= Orientation | Bits | Frequency | Flags;
        }
        if (x.HasValue && y.HasValue)
        {
            mode.X = x.Value;
            mode.Y = y.Value;
        }
        else
        {
            // Compatibility for a manual ensure without an OKOM layout.
            Output edge = outputs.Where(o => o.Active && o != output)
                .OrderByDescending(o => o.Current.X + o.Current.Width).First();
            mode.X = edge.Current.X + edge.Current.Width;
            mode.Y = edge.Current.Y;
        }
        CheckPosition(outputs, output, mode);
        return mode;
    }

    private static void Apply(Output output, Mode mode)
    {
        if (!output.Active)
        {
            DisplayPaths.Attach(output.Name, mode);
            return;
        }
        int result = ChangeDisplaySettingsEx(output.Name, ref mode, IntPtr.Zero, Test, IntPtr.Zero);
        if (result != 0)
            throw new InvalidOperationException("Windows rejected the virtual display mode test (" + result + "). Check Display settings.");
        var outputs = Read();
        var current = Select(outputs, output.Key);
        CheckSecondary(outputs, current);
        if (current.Name != output.Name || current.Active != output.Active)
            throw new InvalidOperationException("The Windows display list changed. Try again.");
        if (mode.Width != 0) CheckPosition(outputs, current, mode);
        result = ChangeDisplaySettingsEx(output.Name, ref mode, IntPtr.Zero, UpdateRegistry, IntPtr.Zero);
        if (result != 0)
            throw new InvalidOperationException("Windows rejected the virtual display change (" + result + "). Check Display settings.");
    }

    private static Output Change(string key, bool enable, int width, int height, int? x, int? y)
    {
        List<Output> outputs = Read();
        Output output = Select(outputs, key);
        if (!enable && !output.Active) return output;
        CheckSecondary(outputs, output);
        if (enable && output.Active && output.Current.Matches(width, height, x, y)) return output;
        Mode requested = !enable ? EmptyMode() :
            output.Active && output.Current.Matches(width, height) ? output.Current : FindMode(output, width, height);
        Apply(output, Plan(outputs, output, requested, x, y));
        // Resolve the new GDI name and wait for the live mode. A detached
        // adapter can still be enumerated, but it must not be captured.
        for (int attempt = 0; attempt < 30; attempt++)
        {
            Thread.Sleep(100);
            try
            {
                var latest = Read();
                var current = Select(latest, key);
                if (!enable && !current.Active) return current;
                if (enable && current.Active && current.Current.Matches(width, height, x, y))
                {
                    CheckSecondary(latest, current);
                    return current;
                }
            }
            catch (InvalidOperationException) { /* transient display re-enumeration */ }
        }
        // Undo an unsuccessful attachment, without blindly reusing a stale name.
        if (enable && !output.Active)
        {
            outputs = Read();
            Output added = Select(outputs, key);
            if (added.Active) Apply(added, Plan(outputs, added, EmptyMode()));
        }
        throw new InvalidOperationException("Windows did not confirm the requested virtual display state. Check Display settings.");
    }

    private static Output Run(string[] args)
    {
        string action = args.Length == 0 ? "" : args[0];
        int width = 1920, height = 1080;
        int x = 0, y = 0;
        bool ensure = action == "ensure" && (args.Length == 3 || args.Length == 5)
            && int.TryParse(args[1], out width) && width > 0 && int.TryParse(args[2], out height) && height > 0
            && (args.Length == 3 || (int.TryParse(args[3], out x) && int.TryParse(args[4], out y)));
        if (!ensure && (args.Length != 1 || !new[] { "status", "register", "unregister", "stop" }.Contains(action)))
            throw new ArgumentException("Use status, register, ensure 1920 1080 [x y], stop or unregister.");
        if (action == "register")
        {
            List<Output> outputs = Read();
            Output output = Select(outputs, null);
            CheckSecondary(outputs, output);
            FindMode(output, 1920, 1080);
            Directory.CreateDirectory(Path.GetDirectoryName(Reservation));
            File.WriteAllText(Reservation, output.Key);
            return output;
        }
        if (action == "unregister")
        {
            if (File.Exists(Reservation)) File.Delete(Reservation);
            return null;
        }
        if (!File.Exists(Reservation))
        {
            if (ensure)
                throw new InvalidOperationException("Install and register the Windows virtual display first. See windows/virtual-display/README.md.");
            return null;
        }
        string key = File.ReadAllText(Reservation);
        if (action == "status") return Select(Read(), key);
        return Change(key, ensure, width, height, args.Length == 5 ? (int?)x : null, args.Length == 5 ? (int?)y : null);
    }

    private static int Main(string[] args)
    {
        Output output = null;
        string error = null;
        try
        {
            using (var mutex = new Mutex(false, @"Local\OKOM.VirtualDisplay"))
            {
                bool acquired;
                try { acquired = mutex.WaitOne(5000); }
                catch (AbandonedMutexException) { acquired = true; }
                if (!acquired) throw new TimeoutException("The virtual display is busy. Try again.");
                try { output = Run(args); }
                finally { mutex.ReleaseMutex(); }
            }
        }
        catch (Exception e) { error = e.Message; }

        var result = new { available = output != null, display = output != null && output.Active ? output.Name : null, error = error };
        using (var writer = new StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false)))
            writer.WriteLine(new JavaScriptSerializer().Serialize(result));
        return error == null ? 0 : 1;
    }
}
