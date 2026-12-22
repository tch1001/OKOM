using System;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Forms;

internal static class UiCheck
{
    [DllImport("user32.dll")]
    private static extern IntPtr SetThreadDpiAwarenessContext(IntPtr dpi);

    private static void Require(bool ok, string message)
    {
        if (!ok) throw new InvalidOperationException(message);
        Console.WriteLine("Passed: " + message);
    }

    [STAThread]
    private static void Main()
    {
        SetThreadDpiAwarenessContext((IntPtr)(-4));
        var buttons = TaskbarTargets.Read(Screen.PrimaryScreen.Bounds);
        Console.WriteLine("Available shell targets: " + string.Join(", ", buttons.Keys));
        if (!buttons.ContainsKey("start"))
            Console.WriteLine("Start is unavailable. Check taskbar visibility and UI Automation support.");
        var path = Path.Combine(Path.GetTempPath(), "okom-ui-" + Guid.NewGuid().ToString("N"));
        var command = Path.Combine(path, "screen-swap-command.json");
        var helper = Path.Combine(path, "screen-swap-helper.txt");
        var ready = Path.Combine(path, "screen-swap-ready.txt");
        try
        {
            Directory.CreateDirectory(path);
            using (var window = new OkomSwapProgress(path))
            {
                window.VisibleChanged += delegate {
                    if (window.Visible) window.Location = new Point(-10000, -10000);
                };
                window.RefreshState();
                Require(!window.Visible, "Idle");
                File.WriteAllText(command, "first");
                File.SetLastWriteTimeUtc(command, DateTime.UtcNow.AddSeconds(-2));
                window.RefreshState();
                Require(window.Visible, "Starting");
                File.WriteAllText(command, "second");
                File.SetLastWriteTimeUtc(command, DateTime.UtcNow.AddSeconds(-1));
                File.WriteAllText(helper, "");
                File.WriteAllText(ready, "first");
                window.RefreshState();
                Require(window.Visible, "Ignored previous picture");
                File.WriteAllText(ready, "second");
                window.RefreshState();
                Require(!window.Visible, "Current picture ready");
                File.WriteAllText(command, "third");
                window.RefreshState();
                Require(window.Visible, "Started new request");
                File.Delete(command);
                window.RefreshState();
                Require(!window.Visible, "Cancelled");
                File.WriteAllText(command, "expired");
                File.SetLastWriteTimeUtc(command, DateTime.UtcNow.AddSeconds(-6));
                window.RefreshState();
                Require(!window.Visible, "Expired request");
            }
        }
        finally
        {
            File.Delete(command);
            File.Delete(ready);
            File.Delete(helper);
            if (Directory.Exists(path)) Directory.Delete(path);
        }
    }
}
