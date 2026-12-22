using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Forms;

// Hosted by the tray, so the user gets feedback before PowerShell, SSH,
// the capture processes or the hardware decoders have started.
public sealed class OkomSwapProgress : Form
{
    [DllImport("user32.dll")]
    private static extern bool SetWindowDisplayAffinity(IntPtr window, uint affinity);
    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr window, int attribute, ref int value, int size);

    private readonly string command, ready, failure, heartbeat;
    private readonly Timer poll = new Timer { Interval = 100 };
    private readonly Font titleFont = new Font("Segoe UI Semibold", 12);
    private readonly Font detailFont = new Font("Segoe UI", 9.5f);
    private readonly System.Diagnostics.Stopwatch elapsed = new System.Diagnostics.Stopwatch();
    private string pending;
    private DateTime lastChange, started;
    private bool finished, failed;
    private float scale;

    public OkomSwapProgress(string state)
    {
        command = Path.Combine(state, "screen-swap-command.json");
        ready = Path.Combine(state, "screen-swap-ready.txt");
        failure = Path.Combine(state, "screen-swap-launch-error.log");
        heartbeat = Path.Combine(state, "screen-swap-helper.txt");
        StartPosition = FormStartPosition.Manual;
        FormBorderStyle = FormBorderStyle.None;
        TopMost = true;
        ShowInTaskbar = false;
        Text = "OKOM Progress";
        DoubleBuffered = true;
        BackColor = Color.FromArgb(28, 33, 44);
        using (Graphics g = Graphics.FromHwnd(IntPtr.Zero)) scale = g.DpiX / 96f;
        ClientSize = new Size((int)(318 * scale), (int)(92 * scale));
        poll.Tick += delegate { RefreshState(); };
        poll.Start();
    }

    protected override bool ShowWithoutActivation { get { return true; } }
    protected override CreateParams CreateParams
    {
        get
        {
            var value = base.CreateParams;
            // Layered click-through, non-activating tool window.
            value.ExStyle |= 0x80000 | 0x20 | 0x08000000 | 0x80;
            return value;
        }
    }

    [DllImport("user32.dll")]
    private static extern bool SetLayeredWindowAttributes(IntPtr hwnd, uint key, byte alpha, uint flags);

    protected override void OnHandleCreated(EventArgs e)
    {
        base.OnHandleCreated(e);
        SetLayeredWindowAttributes(Handle, 0, 255, 2);
        SetWindowDisplayAffinity(Handle, 0x11);
        int rounded = 2;
        DwmSetWindowAttribute(Handle, 33, ref rounded, sizeof(int));
    }

    private static string Read(string path)
    {
        using (var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
        using (var reader = new StreamReader(stream)) return reader.ReadToEnd();
    }

    private void Done()
    {
        if (Visible) Hide();
        poll.Interval = 100;
        finished = true;
    }

    internal void RefreshState()
    {
        try
        {
            DateTime now = DateTime.UtcNow;
            DateTime stamp = File.GetLastWriteTimeUtc(command);
            if ((now - stamp).TotalSeconds >= 4)
            {
                if (pending != null) { Done(); pending = null; }
                return;
            }
            if (stamp != lastChange || pending == null)
            {
                string key = Read(command);
                lastChange = stamp;
                if (pending != key)
                {
                    pending = key;
                    started = stamp;
                    elapsed.Restart();
                    finished = failed = false;
                }
            }
            if (finished) return;
            if ((now - File.GetLastWriteTimeUtc(heartbeat)).TotalSeconds < 4 &&
                File.Exists(ready) && Read(ready) == pending)
            {
                Done();
                return;
            }
            if (!failed && (File.GetLastWriteTimeUtc(failure) > started || elapsed.Elapsed.TotalSeconds >= 20))
            {
                failed = true;
                elapsed.Restart();
            }
            if (failed && elapsed.Elapsed.TotalSeconds >= 4) { Done(); return; }
            if (!Visible)
            {
                Rectangle area = Screen.FromPoint(Cursor.Position).WorkingArea;
                Location = new Point(area.Left + (area.Width - Width) / 2, area.Top + (area.Height - Height) / 2);
                Show();
                poll.Interval = 40;
            }
            Invalidate();
        }
        catch (IOException) { /* A request can be replaced between reads. */ }
        catch (UnauthorizedAccessException) { Done(); }
    }

    protected override void OnPaint(PaintEventArgs e)
    {
        base.OnPaint(e);
        var g = e.Graphics;
        g.SmoothingMode = SmoothingMode.AntiAlias;
        g.ScaleTransform(scale, scale);
        var ring = new Rectangle(24, 30, 32, 32);
        using (var track = new Pen(Color.FromArgb(60, 72, 90), 3.5f)) g.DrawEllipse(track, ring);
        if (!failed)
        {
            using (var arc = new Pen(Color.FromArgb(115, 210, 251), 3.5f))
            {
                arc.StartCap = arc.EndCap = LineCap.Round;
                g.DrawArc(arc, ring, (float)(elapsed.Elapsed.TotalSeconds * 370 % 360), 106);
            }
        }
        else g.DrawString("!", titleFont, Brushes.Khaki, 35, 35);
        g.ResetTransform();
        string title = failed ? "Displays still waiting" : "Switching displays…";
        string detail = failed ? "Check the connection in Layout" : "Hold Esc to cancel";
        TextRenderer.DrawText(g, title, titleFont, new Point((int)(76*scale), (int)(22*scale)), Color.White);
        TextRenderer.DrawText(g, detail, detailFont, new Point((int)(77*scale), (int)(49*scale)), Color.FromArgb(192, 205, 222));
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing) { poll.Dispose(); titleFont.Dispose(); detailFont.Dispose(); }
        base.Dispose(disposing);
    }
}
