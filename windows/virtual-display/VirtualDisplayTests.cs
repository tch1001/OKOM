using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using Mode = VirtualDisplay.Mode;
using Output = VirtualDisplay.Output;

// Only synthetic monitor data. These tests cannot add or detach a display.
internal static class VirtualDisplayTests
{
    private static void Reject(Action operation)
    {
        try { operation(); }
        catch (InvalidOperationException) { return; }
        throw new Exception("Unsafe display operation was accepted.");
    }

    private static void Check(bool condition)
    {
        if (!condition) throw new Exception("Unexpected virtual display or mode.");
    }

    private static void Test()
    {
        var primary = new Output {
            Active = true, Primary = true, Name = "DISPLAY5", Key = "Physical",
            Current = new Mode { Width = 2560, Height = 1600 }
        };
        var secondary = new Output {
            Active = true, Name = "DISPLAY6", Key = "External",
            Current = new Mode { X = 2560, Y = -200, Width = 1440, Height = 900 }
        };
        var outputs = new List<Output> { primary, secondary };
        Reject(() => VirtualDisplay.Select(outputs, null));
        Reject(() => VirtualDisplay.Select(outputs, "Physical"));

        var vdd = new Output {
            Vdd = true, Name = "DISPLAY9", Key = "Reserved",
            Current = new Mode { X = 4000, Y = -200, Width = 1920, Height = 1080, Hz = 60, Bits = 32 }
        };
        outputs.Add(vdd);
        Reject(() => VirtualDisplay.Select(outputs, null)); // disconnected
        vdd.Active = true;
        Reject(() => VirtualDisplay.Select(outputs, null)); // wrong EDID
        vdd.DefaultMonitor = true;
        Check(VirtualDisplay.Select(outputs, null) == vdd);
        Reject(() => VirtualDisplay.Select(outputs, "Other"));
        Check(VirtualDisplay.Select(outputs, "reserved") == vdd);

        Mode above = VirtualDisplay.Plan(outputs, vdd, vdd.Current, 320, -1080);
        Check(above.Matches(1920, 1080, 320, -1080) && above.Fields == 0x20);
        Check(!vdd.Current.Matches(1920, 1080, 320, -1080));
        Check(VirtualDisplay.Plan(outputs, vdd, vdd.Current, -1920, 300).X == -1920);
        Reject(() => VirtualDisplay.Plan(outputs, vdd, vdd.Current, 0, -1079)); // overlaps primary
        Reject(() => VirtualDisplay.Plan(outputs, vdd, vdd.Current, 0, -1081)); // gap
        Reject(() => VirtualDisplay.Plan(outputs, vdd, vdd.Current, -1920, -1080)); // corner
        Reject(() => VirtualDisplay.Plan(outputs, vdd, vdd.Current, 2560, 0)); // overlaps secondary

        Mode stop = VirtualDisplay.Plan(outputs, vdd, new Mode());
        Check(stop.Width == 0 && stop.Height == 0 && stop.Fields == 0x180020);
        vdd.Active = vdd.DefaultMonitor = false;
        vdd.Name = "DISPLAY10";
        Check(VirtualDisplay.Select(outputs, "Reserved").Name == "DISPLAY10");
        Mode start = VirtualDisplay.Plan(outputs, vdd, vdd.Current);
        Check(start.Matches(1920, 1080) && start.X == 4000 && start.Y == -200);
        Mode attach = VirtualDisplay.Plan(outputs, vdd, vdd.Current, 0, -1080);
        Check(attach.Matches(1920, 1080, 0, -1080) && attach.Fields == 0x180020);
        Check(primary.Current.X == 0 && secondary.Current.X == 2560);
        secondary.Current.X = -1440;
        Check(VirtualDisplay.Plan(outputs, vdd, vdd.Current).X == 2560);

        outputs.Add(new Output { Vdd = true, Active = true, Key = "Other" });
        Reject(() => VirtualDisplay.Select(outputs, "Reserved"));
        outputs.RemoveAt(outputs.Count - 1);
        vdd.Active = true;
        vdd.Cloned = true;
        Reject(() => VirtualDisplay.Plan(outputs, vdd, new Mode()));
        vdd.Cloned = false;
        vdd.Current.X = vdd.Current.Y = 0;
        Reject(() => VirtualDisplay.Plan(outputs, vdd, new Mode()));
        vdd.Current.X = 2560;
        vdd.Primary = true;
        Reject(() => VirtualDisplay.Plan(outputs, vdd, new Mode()));
        primary.Primary = vdd.Primary = false;
        Reject(() => VirtualDisplay.Plan(outputs, vdd, new Mode()));
    }

    private static int Main()
    {
        using (var writer = new StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false)))
        {
            try { Test(); writer.WriteLine("Virtual display safety tests passed."); return 0; }
            catch (Exception e) { writer.WriteLine(e); return 1; }
        }
    }
}
