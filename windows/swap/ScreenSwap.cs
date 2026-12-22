using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Web.Script.Serialization;
using System.Windows.Forms;

internal sealed class ScreenSwap : Form
{
    private const int LocalPort = 47836;
    private const int MaxFrameBytes = 4000000;
    private readonly ComboBox displays = new ComboBox { DropDownStyle = ComboBoxStyle.DropDownList, Width = 360 };
    private readonly Label status = new Label { AutoSize = false, Width = 360, Height = 46 };
    private readonly Button start = new Button { Text = "Start Swap", AutoSize = true };
    private readonly Button stop = new Button { Text = "Stop", AutoSize = true, Enabled = false };
    private readonly Screen[] screens = Screen.AllScreens;
    private static readonly string StatePath = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "one-keyboard-one-mouse");
    private readonly bool launchManaged = Environment.GetEnvironmentVariable("OKOM_SWAP_MANAGED") == "1";
    private readonly System.Windows.Forms.Timer managed = new System.Windows.Forms.Timer { Interval = 250 };
    private static readonly string Heartbeat = Path.Combine(StatePath, "screen-swap-helper.txt");
    private DateTime nextHeartbeat;
    private string currentRequest;
    private string fallbackReason;
    private DateTime nextConnection;
    private Session active;

    private sealed class Request
    {
        public string peer { get; set; }
        public string display { get; set; }
        public string capture_display { get; set; }
        public string codec { get; set; }
        public bool show_cursor { get; set; }
    }

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool SetWindowDisplayAffinity(IntPtr handle, uint affinity);

    [DllImport("user32.dll")]
    private static extern bool SetProcessDPIAware();

    [DllImport("user32.dll")]
    private static extern bool SetProcessDpiAwarenessContext(IntPtr context);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool SetLayeredWindowAttributes(IntPtr handle, uint color, byte alpha, uint flags);

    [DllImport("user32.dll")]
    private static extern short GetAsyncKeyState(int key);

    [StructLayout(LayoutKind.Sequential)]
    private struct CursorInfo
    {
        internal int Size;
        internal int Flags;
        internal IntPtr Cursor;
        internal Point Location;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct IconInfo
    {
        internal int IsIcon;
        internal int HotspotX;
        internal int HotspotY;
        internal IntPtr Mask;
        internal IntPtr Color;
    }

    [DllImport("user32.dll")]
    private static extern bool GetCursorInfo(ref CursorInfo info);

    [DllImport("user32.dll")]
    private static extern bool GetIconInfo(IntPtr cursor, out IconInfo info);

    [DllImport("user32.dll")]
    private static extern bool DrawIconEx(IntPtr dc, int x, int y, IntPtr icon, int width,
        int height, uint step, IntPtr brush, uint flags);

    [DllImport("gdi32.dll")]
    private static extern bool DeleteObject(IntPtr value);

    [DllImport("Magnification.dll")]
    private static extern bool MagInitialize();

    [DllImport("Magnification.dll")]
    private static extern bool MagShowSystemCursor(bool visible);

    [DllImport("Magnification.dll")]
    private static extern bool MagUninitialize();

    [STAThread]
    private static void Main()
    {
        if (!SetProcessDpiAwarenessContext(new IntPtr(-4))) SetProcessDPIAware();
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);
        Application.Run(new ScreenSwap());
    }

    private ScreenSwap()
    {
        Text = "OKOM Display Swap";
        StartPosition = FormStartPosition.CenterScreen;
        ClientSize = new Size(410, 235);
        Font = new Font("Segoe UI", 10);
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = false;
        var title = new Label { Text = "Swap one display", Font = new Font("Segoe UI Semibold", 16), AutoSize = true };
        var panel = new FlowLayoutPanel { Dock = DockStyle.Fill, Padding = new Padding(22), FlowDirection = FlowDirection.TopDown, WrapContents = false };
        panel.Controls.Add(title);
        panel.Controls.Add(new Label { Text = "Windows display", AutoSize = true, Margin = new Padding(3, 11, 3, 3) });
        panel.Controls.Add(displays);
        displays.Items.AddRange(screens.Select(screen => (object)(screen.DeviceName + " · " + screen.Bounds.Width + " × " + screen.Bounds.Height)).ToArray());
        if (displays.Items.Count > 0) displays.SelectedIndex = 0;
        status.Text = "Start the swap on the Mac first.";
        panel.Controls.Add(status);
        var buttons = new FlowLayoutPanel { AutoSize = true, FlowDirection = FlowDirection.LeftToRight };
        buttons.Controls.Add(start);
        buttons.Controls.Add(stop);
        panel.Controls.Add(buttons);
        Controls.Add(panel);
        start.Click += delegate { BeginSwap(); };
        stop.Click += delegate { EndSwap("Swap stopped."); };
        FormClosing += delegate {
            managed.Stop();
            EndSwap(null);
            try { File.Delete(Heartbeat); }
            catch (IOException) {}
            catch (UnauthorizedAccessException) {}
        };
        managed.Tick += delegate { CheckRequest(); };
        if (launchManaged) { Handle.ToInt64(); BeginInvoke((Action)CheckRequest); }
        managed.Start();
    }

    protected override void SetVisibleCore(bool value)
    {
        base.SetVisibleCore(value && !launchManaged);
    }

    private void CheckRequest()
    {
        Request request = null;
        string key = null;
        try
        {
            if (DateTime.UtcNow >= nextHeartbeat)
            {
                File.WriteAllText(Heartbeat, "");
                nextHeartbeat = DateTime.UtcNow.AddSeconds(1);
            }
            string path = Path.Combine(StatePath, "screen-swap-command.json");
            if (DateTime.UtcNow - File.GetLastWriteTimeUtc(path) < TimeSpan.FromSeconds(4))
            {
                using (var file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                using (var reader = new StreamReader(file)) key = reader.ReadToEnd();
                request = new JavaScriptSerializer().Deserialize<Request>(key);
            }
        }
        catch (IOException) {}
        catch (UnauthorizedAccessException) {}
        catch (ArgumentException) {}
        catch (InvalidOperationException) {}

        if (request == null)
        {
            if (currentRequest != null) EndSwap(null);
            currentRequest = null;
            if (launchManaged) Close();
            return;
        }
        // Compare the entire deterministic request. Rotations and mirrors
        // can change even when the selected Windows screen stays the same.
        if (currentRequest != key)
        {
            EndSwap(null);
            currentRequest = key;
            fallbackReason = null;
            nextConnection = DateTime.MinValue;
        }
        if (active != null || DateTime.UtcNow < nextConnection) return;
        var display = Screen.AllScreens.FirstOrDefault(screen => screen.DeviceName == request.display);
        var source = String.IsNullOrEmpty(request.capture_display) ? display :
            Screen.AllScreens.FirstOrDefault(screen => screen.DeviceName == request.capture_display);
        if (display == null || source == null)
        {
            status.Text = "The selected Windows display is disconnected.";
            return;
        }
        nextConnection = DateTime.UtcNow.AddSeconds(2);
        BeginSwap(display, request.peer, request.show_cursor, source, request.codec);
    }

    private async void BeginSwap(Screen selected = null, string peer = null, bool showCursor = true,
        Screen source = null, string requestedCodec = null)
    {
        if (active != null || displays.SelectedIndex < 0) return;
        string tokenPath = Path.Combine(StatePath, "screen-swap-token");
        string token;
        try { token = File.ReadAllText(tokenPath).Trim(); }
        catch (IOException) { status.Text = "The display swap pairing file is missing."; return; }
        if (token.Length != 32 || !token.All(Uri.IsHexDigit)) { status.Text = "The display swap pairing file is invalid."; return; }

        selected = selected ?? screens[displays.SelectedIndex];
        var session = new Session(selected.Bounds, (source ?? selected).Bounds, peer, showCursor,
            requestedCodec, fallbackReason, EndSwap);
        session.RequestKey = currentRequest;
        active = session;
        start.Enabled = false;
        displays.Enabled = false;
        stop.Enabled = true;
        status.Text = "Connecting to the Mac…";
        try
        {
            int direction = await Task.Run(() => session.Connect(token));
            if (active != session) return;
            if (direction == 0x77)
            {
                // The Windows desktop stays on its own panel. Transmit a copy
                // without placing a viewer or starting a second input target.
                session.StartMirror();
                Task send = Task.Run(() => session.SendFrames());
                Task disconnected = Task.Run(() => session.WaitForClose());
                await (await Task.WhenAny(send, disconnected));
                if (active == session) EndSwap("Mac ended mirroring.");
                return;
            }
            session.Viewer.FormClosed += delegate { if (active == session) EndSwap("Swap stopped."); };
            // Configure exclusion before revealing the first decoded image.
            if (!SetLayeredWindowAttributes(session.Viewer.Handle, 0, 255, 2))
                throw new InvalidOperationException("Windows could not make the viewer click-through.");
            if (!SetWindowDisplayAffinity(session.Viewer.Handle, 0x11)) throw new InvalidOperationException("Windows could not exclude the viewer from the capture.");
            Hide();
            session.StartViewer();
            Task playback = Task.Run(() => session.ReceiveFrames());
            Task decode = Task.Run(() => session.DecodeFrames());
            Task complete = direction == 0x76 ? await Task.WhenAny(playback, decode)
                : await Task.WhenAny(Task.Run(() => session.SendFrames()), playback, decode);
            await complete;
            if (active == session) EndSwap("Mac stopped the swap.");
        }
        catch (Exception error)
        {
            if (active == session)
            {
                // The next connection still uses OKV, but with a zero codec
                // mask. Keep that fallback until the user changes the request.
                if (error is VideoPipe.Failure) fallbackReason = error.Message;
                EndSwap(error.InnerException == null ? error.Message : error.InnerException.Message);
            }
        }
    }

    private void EndSwap(string message)
    {
        var session = active;
        active = null;
        if (session != null) session.Dispose();
        start.Enabled = true;
        displays.Enabled = true;
        stop.Enabled = false;
        if (message != null)
        {
            status.Text = message;
            if (!Visible && (!launchManaged || currentRequest == null)) Show();
        }
    }

    private sealed class DesktopViewer : Form
    {
        [DllImport("user32.dll")] private static extern IntPtr GetWindow(IntPtr hwnd, uint command);
        [DllImport("user32.dll")] private static extern bool GetWindowRect(IntPtr hwnd, out NativeRect rect);
        [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hwnd);
        [DllImport("user32.dll")] private static extern bool ShowWindow(IntPtr hwnd, int command);
        [StructLayout(LayoutKind.Sequential)]
        private struct NativeRect { public int Left, Top, Right, Bottom; }

        internal void MaintainCoverage(Rectangle display)
        {
            if (!IsHandleCreated || IsDisposed) return;
            // Only move our own non-activating viewer. Leave foreground
            // ownership with the actual Windows application underneath.
            if (WindowState == FormWindowState.Minimized) ShowWindow(Handle, 4);
            IntPtr above = Handle;
            for (int i = 0; i < 32; i++)
            {
                above = GetWindow(above, 3); // GW_HWNDPREV
                if (above == IntPtr.Zero) break;
                NativeRect r;
                if (!IsWindowVisible(above) || !GetWindowRect(above, out r) ||
                    !display.IntersectsWith(Rectangle.FromLTRB(r.Left, r.Top, r.Right, r.Bottom))) continue;
                SetWindowPos(Handle, new IntPtr(-1), 0, 0, 0, 0, 1 | 2 | 16 | 512);
                return;
            }
        }
        private const int ExStyle = -20, Transparent = 0x20;
        private bool passThrough = true;

        [DllImport("user32.dll", EntryPoint = "GetWindowLongW")]
        private static extern int GetStyle(IntPtr window, int index);
        [DllImport("user32.dll", EntryPoint = "SetWindowLongW", SetLastError = true)]
        private static extern int SetStyle(IntPtr window, int index, int value);
        [DllImport("user32.dll")]
        private static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);

        // Changing capture or cursor visibility alone still lets Windows hit
        // test apps behind the video, including taskbar icons and tooltips.
        // Keep the viewer non-activating and excluded from outgoing frames.
        internal void RouteToWindows(bool enabled)
        {
            if (enabled == passThrough || !IsHandleCreated || IsDisposed) return;
            int style = GetStyle(Handle, ExStyle);
            if (style == 0) return;
            int next = enabled ? style | Transparent : style & ~Transparent;
            if (style != next && SetStyle(Handle, ExStyle, next) == 0) return;
            passThrough = enabled;
            const uint noSize = 1, noMove = 2, noZOrder = 4, noActivate = 16, frameChanged = 32;
            SetWindowPos(Handle, IntPtr.Zero, 0, 0, 0, 0, noSize | noMove | noZOrder | noActivate | frameChanged);
        }

        protected override bool ShowWithoutActivation { get { return true; } }

        protected override CreateParams CreateParams
        {
            get
            {
                const int layered = 0x00080000;
                const int noActivate = 0x08000000;
                CreateParams parameters = base.CreateParams;
                parameters.ExStyle |= layered | noActivate | 0x80; // tool window, absent from task switching
                if (passThrough) parameters.ExStyle |= Transparent;
                return parameters;
            }
        }
    }

    // The chooser sits behind the local preview and is visible in the captured Windows desktop.
    private sealed class WindowSwitcher : Form
    {
        private sealed class Request
        {
            public long id { get; set; }
            public int steps { get; set; }
            public string action { get; set; }
            public int[] selection { get; set; }
            public int[] anchor { get; set; }
        }

        private delegate bool VisitWindow(IntPtr window, IntPtr data);
        [DllImport("user32.dll")] private static extern bool EnumWindows(VisitWindow visit, IntPtr data);
        [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr window);
        [DllImport("user32.dll")] private static extern bool IsIconic(IntPtr window);
        [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
        [DllImport("user32.dll")] private static extern IntPtr GetWindow(IntPtr window, uint command);
        [DllImport("user32.dll")] private static extern bool SetForegroundWindow(IntPtr window);
        [DllImport("user32.dll")] private static extern bool ShowWindowAsync(IntPtr window, int command);
        [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr window, IntPtr processId);
        [DllImport("kernel32.dll")] private static extern uint GetCurrentThreadId();
        [DllImport("user32.dll")] private static extern bool AttachThreadInput(uint caller, uint target, bool attach);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetWindowText(IntPtr window, StringBuilder text, int size);
        [DllImport("dwmapi.dll")] private static extern int DwmGetWindowAttribute(IntPtr window, int attribute, out int value, int size);

        private readonly JavaScriptSerializer json = new JavaScriptSerializer();
        private readonly ListBox list = new ListBox { Dock = DockStyle.Fill, BorderStyle = BorderStyle.None, IntegralHeight = false };
        private readonly List<IntPtr> windows = new List<IntPtr>();
        private readonly string requestPath = Path.Combine(StatePath, "screen-swap-switcher.json");
        private readonly Rectangle display;
        private readonly ProjectedApps apps;
        private bool taskPicker;
        private string previous;
        private long current;
        private DateTime updated;

        protected override bool ShowWithoutActivation { get { return true; } }
        protected override CreateParams CreateParams
        {
            get
            {
                CreateParams styles = base.CreateParams;
                styles.ExStyle |= 0x08000000; // WS_EX_NOACTIVATE
                return styles;
            }
        }

        internal WindowSwitcher(Rectangle display)
        {
            this.display = display;
            apps = new ProjectedApps(display);
            list.MouseClick += delegate(object sender, MouseEventArgs e) {
                int index = list.IndexFromPoint(e.Location);
                if (taskPicker && index >= 0 && index < windows.Count) { Hide(); ActivateWindow(windows[index]); }
            };
            list.KeyDown += delegate(object sender, KeyEventArgs e) {
                if (!taskPicker) return;
                if (e.KeyCode == Keys.Escape) Hide();
                if (e.KeyCode == Keys.Enter && list.SelectedIndex >= 0) {
                    var selected = windows[list.SelectedIndex];
                    Hide();
                    ActivateWindow(selected);
                }
            };
            Deactivate += delegate { if (taskPicker) Hide(); };
            ShowInTaskbar = false;
            FormBorderStyle = FormBorderStyle.None;
            StartPosition = FormStartPosition.Manual;
            Font = new Font("Segoe UI", 13);
            BackColor = Color.FromArgb(24, 29, 38);
            list.BackColor = BackColor;
            list.ForeColor = Color.White;
            list.Font = Font;
            Padding = new Padding(18);
            Controls.Add(list);
            Controls.Add(new Label { Text = "Switch windows", Dock = DockStyle.Top, Height = 36, ForeColor = Color.White });
            try { previous = File.ReadAllText(requestPath); }
            catch (IOException) {}
            catch (UnauthorizedAccessException) {}
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing && apps != null) apps.Dispose();
            base.Dispose(disposing);
        }

        internal void Dismiss()
        {
            if (Visible) Hide();
            if (apps.Visible) apps.Hide();
        }

        internal void Poll(VideoPictureBox picture)
        {
            if (Visible && (DateTime.UtcNow - updated).TotalSeconds >= 12) Hide();
            string contents;
            try { contents = File.ReadAllText(requestPath); }
            catch (IOException) { return; }
            catch (UnauthorizedAccessException) { return; }
            if (contents == previous) return;
            previous = contents;
            Request request;
            try { request = json.Deserialize<Request>(contents); }
            catch (ArgumentException) { return; }
            catch (InvalidOperationException) { return; }
            if (request == null || request.id == 0 || request.action == "cancel") {
                Dismiss();
                picture.SelectRegion(null, null);
                return;
            }
            if (request.action == "region")
            {
                Dismiss();
                int[] r = request.selection;
                picture.SelectRegion(r != null && r.Length == 4
                    ? (Rectangle?)new Rectangle(r[0], r[1], r[2], r[3]) : null, request.anchor);
                return;
            }
            if (request.action == "apps" || request.action == "search")
            {
                Hide();
                if (apps.Visible && request.action == "apps") { apps.Hide(); return; }
                apps.Open();
                ActivateWindow(apps.Handle);
                apps.FocusSearch();
                return;
            }
            if (apps.Visible) apps.Hide();
            if (request.action == "tasks" && Visible && taskPicker) { Hide(); return; }
            taskPicker = request.action == "tasks";
            if (request.id != current)
            {
                current = request.id;
                Populate();
            }
            if (windows.Count == 0) return;
            int index = ((request.steps % windows.Count) + windows.Count) % windows.Count;
            list.SelectedIndex = index;
            updated = DateTime.UtcNow;
            if (request.action == "select") { Hide(); ActivateWindow(windows[index]); }
            else if (!Visible) Show();
            if (taskPicker) { ActivateWindow(Handle); list.Focus(); }
        }

        private void Populate()
        {
            var foreground = GetForegroundWindow();
            var found = new List<KeyValuePair<IntPtr, string>>();
            EnumWindows(delegate(IntPtr window, IntPtr data) {
                if (!IsWindowVisible(window) || GetWindow(window, 4) != IntPtr.Zero) return true;
                int cloaked;
                if (DwmGetWindowAttribute(window, 14, out cloaked, sizeof(int)) == 0 && cloaked != 0) return true;
                var title = new StringBuilder(256);
                if (GetWindowText(window, title, title.Capacity) == 0) return true;
                string name = title.ToString();
                if (name != "OKOM Display Swap" && name != "OKOM Apps" && name != "OKOM Progress"
                    && !name.EndsWith("Esc to stop", StringComparison.Ordinal))
                    found.Add(new KeyValuePair<IntPtr, string>(window, name));
                return true;
            }, IntPtr.Zero);
            int first = found.FindIndex(entry => entry.Key == foreground);
            if (first > 0)
            {
                var active = found[first];
                found.RemoveAt(first);
                found.Insert(0, active);
            }
            windows.Clear();
            list.Items.Clear();
            foreach (var entry in found) { windows.Add(entry.Key); list.Items.Add(entry.Value); }
            int width = Math.Min(display.Width - 40, 640);
            int height = Math.Min(display.Height - 40, 88 + 27 * found.Count);
            Bounds = new Rectangle(display.X + (display.Width - width) / 2, display.Y + (display.Height - height) / 2,
                Math.Max(1, width), Math.Max(1, height));
        }

        private static void ActivateWindow(IntPtr window)
        {
            if (IsIconic(window)) ShowWindowAsync(window, 9);
            if (SetForegroundWindow(window)) return;
            uint caller = GetCurrentThreadId();
            uint foreground = GetWindowThreadProcessId(GetForegroundWindow(), IntPtr.Zero);
            if (foreground == 0 || foreground == caller || !AttachThreadInput(caller, foreground, true)) return;
            try { SetForegroundWindow(window); }
            finally { AttachThreadInput(caller, foreground, false); }
        }
    }

    private sealed class VideoPictureBox : PictureBox
    {
        private Rectangle imageArea;
        private Point? anchor;
        private Point pointer;

        internal void SelectRegion(Rectangle? screenArea, int[] start)
        {
            imageArea = screenArea.HasValue
                ? Rectangle.Intersect(ClientRectangle, RectangleToClient(screenArea.Value))
                : Rectangle.Empty;
            anchor = start != null && start.Length == 2
                ? (Point?)PointToClient(new Point(start[0], start[1])) : null;
            Cursor = imageArea.IsEmpty ? Cursors.Default : Cursors.Cross;
            if (ClientRectangle.Contains(PointToClient(System.Windows.Forms.Cursor.Position)))
                System.Windows.Forms.Cursor.Current = Cursor;
            UpdateRegion();
            Invalidate();
        }

        internal void UpdateRegion()
        {
            if (imageArea.IsEmpty) return;
            Point next = PointToClient(System.Windows.Forms.Cursor.Position);
            if (next == pointer) return;
            pointer = next;
            Invalidate();
        }

        private void PaintRegion(Graphics graphics)
        {
            if (imageArea.IsEmpty) return;
            Rectangle box = Rectangle.Empty;
            if (anchor.HasValue)
            {
                Point a = anchor.Value;
                box = Rectangle.Intersect(imageArea, Rectangle.FromLTRB(
                    Math.Min(a.X, pointer.X), Math.Min(a.Y, pointer.Y),
                    Math.Max(a.X, pointer.X) + 1, Math.Max(a.Y, pointer.Y) + 1));
            }
            using (var shade = new SolidBrush(Color.FromArgb(80, Color.Black)))
            using (var outside = new Region(imageArea))
            {
                if (!box.IsEmpty) outside.Exclude(box);
                graphics.FillRegion(shade, outside);
            }
            if (!box.IsEmpty)
                graphics.DrawRectangle(Pens.White, box.X, box.Y, box.Width - 1, box.Height - 1);
            string label = box.IsEmpty ? "Drag to capture   ·   Esc to cancel"
                : box.Width + " × " + box.Height;
            Size size = TextRenderer.MeasureText(label, Font);
            int left = Math.Max(imageArea.Left, Math.Min(pointer.X + 16, imageArea.Right - size.Width - 12));
            int top = Math.Max(imageArea.Top, Math.Min(pointer.Y + 16, imageArea.Bottom - size.Height - 8));
            graphics.FillRectangle(Brushes.Black, left, top, size.Width + 12, size.Height + 8);
            TextRenderer.DrawText(graphics, label, Font, new Point(left + 6, top + 4), Color.White);
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            CompositingMode previous = e.Graphics.CompositingMode;
            try
            {
                // Video pixels are opaque. Upscaling still needs the usual edge blending.
                if (Image != null && Math.Min(ClientSize.Width / (double)Image.Width,
                    ClientSize.Height / (double)Image.Height) <= 1)
                    e.Graphics.CompositingMode = CompositingMode.SourceCopy;
                base.OnPaint(e);
            }
            finally { e.Graphics.CompositingMode = previous; }
            PaintRegion(e.Graphics);
        }
    }

    private sealed class Session : IDisposable
    {
        private readonly Rectangle bounds;
        private readonly Rectangle captureBounds;
        private readonly string ffmpeg = Environment.GetEnvironmentVariable("OKOM_FFMPEG");
        private readonly int codecMask;
        private readonly string fallback;
        private int codec;
        private volatile string encoderName;
        private readonly VideoStats stats = new VideoStats();
        private readonly TcpClient socket = new TcpClient();
        private readonly VideoPictureBox picture = new VideoPictureBox { Dock = DockStyle.Fill, BackColor = Color.Black, SizeMode = PictureBoxSizeMode.Zoom };
        private readonly System.Windows.Forms.Timer refresh = new System.Windows.Forms.Timer { Interval = 25 };
        private readonly object frames = new object();
        private readonly string leasePath = Path.Combine(StatePath, "screen-swap-input.json");
        private readonly string targetPath = Path.Combine(StatePath, "screen-swap-target.json");
        private readonly EventWaitHandle videoCursor;
        private readonly string peer;
        private readonly bool integrated;
        private readonly bool showCursor;
        private bool magnificationReady;
        private bool cursorHidden;
        private bool mirror;
        private readonly WindowSwitcher switcher;
        private readonly TaskbarTargets taskbar;
        private long nextCoverage;
        private bool wasProjected;
        internal string RequestKey;
        private static readonly string ReadyPath = Path.Combine(StatePath, "screen-swap-ready.txt");
        private bool ready;
        private readonly Stopwatch leaseClock = Stopwatch.StartNew();
        private long nextRenewal;
        private long escapeSince = -1;
        private bool wroteLease;
        // A complete JPEG can replace an older JPEG. Predictive streams retain
        // all references. Only decoded images may be skipped before display.
        private sealed class Frame
        {
            internal byte[] Bytes;
            internal int Length;
            internal MemoryStream Stream;
            internal Image Image;
        }
        private readonly Stack<Frame> recycled = new Stack<Frame>();
        private Frame pending, latest, displayed;
        private volatile bool closed;
        internal readonly DesktopViewer Viewer;

        internal Session(Rectangle bounds, Rectangle captureBounds, string peer, bool showCursor,
            string requestedCodec, string fallback, Action<string> stop)
        {
            this.bounds = bounds;
            this.captureBounds = captureBounds;
            codecMask = VideoPipe.Mask(requestedCodec, ffmpeg, fallback != null);
            this.fallback = fallback ?? (codecMask == 0 ? "FFmpeg not found." : null);
            this.peer = peer ?? "mac";
            integrated = peer != null;
            if (integrated) switcher = new WindowSwitcher(bounds);
            if (integrated && bounds == captureBounds) taskbar = new TaskbarTargets(bounds);
            this.showCursor = showCursor;
            if (integrated && showCursor)
            {
                try { videoCursor = new EventWaitHandle(false, EventResetMode.ManualReset, @"Local\OneKeyboardOneMouse.VideoCursor"); }
                catch (UnauthorizedAccessException) {}
                catch (WaitHandleCannotBeOpenedException) {}
            }
            Viewer = new DesktopViewer { Bounds = bounds, StartPosition = FormStartPosition.Manual,
                FormBorderStyle = FormBorderStyle.None, BackColor = Color.Black,
                TopMost = true, ShowInTaskbar = false, Text = "Mac display · F12 to switch control · Esc to stop" };
            Viewer.Controls.Add(picture);
            refresh.Tick += delegate {
                if (!integrated && GetAsyncKeyState((int)Keys.Escape) < 0)
                {
                    long now = leaseClock.ElapsedMilliseconds;
                    if (escapeSince < 0) escapeSince = now;
                    else if (now - escapeSince >= 750)
                    {
                        stop("Swap stopped.");
                        return;
                    }
                }
                else escapeSince = -1;
                UpdateCursor();
                if (integrated && stats.Due) PublishStats();
                if (switcher != null) switcher.Poll(picture);
                picture.UpdateRegion();
                if (integrated && !mirror && picture.Image != null && leaseClock.ElapsedMilliseconds >= nextCoverage)
                {
                    nextCoverage = leaseClock.ElapsedMilliseconds + 120;
                    Viewer.MaintainCoverage(bounds);
                }
                if (mirror && firstSent) MarkReady();
                if (picture.Image == null || leaseClock.ElapsedMilliseconds < nextRenewal) return;
                try { RenewLease(picture.Image.Size); }
                catch (IOException error) { stop("Could not enable swap controls. " + error.Message); }
                catch (UnauthorizedAccessException error) { stop("Could not enable swap controls. " + error.Message); }
            };
        }

        private void UpdateCursor()
        {
            if (!integrated || (!mirror && picture.Image == null)) return;
            UpdateHover();
            bool onDisplay = bounds.Contains(Cursor.Position);
            // The input controller owns visibility when the keyboard and mouse
            // are on Windows. Here we only hide a receiving PC's local pointer.
            if (showCursor || mirror) return;
            bool hide = onDisplay;
            if (!hide && !cursorHidden) return;
            if (!magnificationReady) magnificationReady = MagInitialize();
            if (magnificationReady && MagShowSystemCursor(!hide)) cursorHidden = hide;
        }

        private void RenewLease(Size image)
        {
            var serializer = new JavaScriptSerializer();
            var display = new { x = bounds.Left, y = bounds.Top, width = bounds.Width, height = bounds.Height };
            WriteAtomically(targetPath, serializer.Serialize(display));
            WriteAtomically(leasePath, serializer.Serialize(new {
                peer, display, image_width = image.Width, image_height = image.Height, integrated,
                buttons = taskbar == null ? null : taskbar.Current
            }));
            if (taskbar != null) taskbar.Refresh();
            wroteLease = true;
            nextRenewal = leaseClock.ElapsedMilliseconds + 1000;
        }

        private static void WriteAtomically(string path, string data)
        {
            string temporary = path + ".tmp";
            File.WriteAllText(temporary, data);
            if (File.Exists(path)) File.Replace(temporary, path, null);
            else File.Move(temporary, path);
        }

        internal int Connect(string token)
        {
            socket.Connect(IPAddress.Loopback, LocalPort);
            socket.NoDelay = true;
            socket.ReceiveTimeout = 10000;
            socket.SendTimeout = 10000;
            NetworkStream stream = socket.GetStream();
            byte[] secret = Encoding.ASCII.GetBytes(token);
            stream.Write(secret, 0, secret.Length);
            int response = VideoPipe.Negotiate(stream, codecMask, out codec);
            socket.ReceiveTimeout = 0;
            return response;
        }

        private void PublishStats()
        {
            try
            {
                WriteAtomically(Path.Combine(StatePath, "screen-swap-codec.json"),
                    stats.Snapshot(codec, encoderName, fallback));
            }
            catch (IOException) {}
            catch (UnauthorizedAccessException) {}
        }

        internal void StartViewer() { if (integrated) PublishStats(); refresh.Start(); }
        private volatile bool firstSent;
        private void MarkReady()
        {
            if (ready || !integrated || RequestKey == null || closed) return;
            try { WriteAtomically(ReadyPath, RequestKey); ready = true; }
            catch (IOException) {}
            catch (UnauthorizedAccessException) {}
        }
        internal void StartMirror() { mirror = true; UpdateCursor(); StartViewer(); }
        internal void WaitForClose() { socket.GetStream().ReadByte(); }

        private void UpdateHover()
        {
            // Remote input is forwarded by the controller before hit testing.
            // When Windows receives input from the Mac it still needs ordinary
            // click-through for the injected mouse events.
            if (!closed && !mirror && integrated && showCursor && videoCursor != null)
            {
                bool projected = CanDrawCursor();
                if (wasProjected && !projected) switcher.Dismiss();
                wasProjected = projected;
                Viewer.RouteToWindows(projected);
            }
        }

        private bool CanDrawCursor()
        {
            if (!integrated) return showCursor;
            try { return !closed && videoCursor != null && videoCursor.WaitOne(0); }
            catch (ObjectDisposedException) { return false; }
        }

        private void DrawCursor(Graphics graphics)
        {
            var cursor = new CursorInfo { Size = Marshal.SizeOf(typeof(CursorInfo)) };
            IconInfo icon;
            if (!GetCursorInfo(ref cursor) || (cursor.Flags & 1) == 0 ||
                !captureBounds.Contains(cursor.Location) || !CanDrawCursor() || !GetIconInfo(cursor.Cursor, out icon)) return;
            try
            {
                IntPtr dc = graphics.GetHdc();
                try
                {
                    DrawIconEx(dc, cursor.Location.X - captureBounds.Left - icon.HotspotX,
                        cursor.Location.Y - captureBounds.Top - icon.HotspotY, cursor.Cursor, 0, 0, 0, IntPtr.Zero, 3);
                }
                finally { graphics.ReleaseHdc(dc); }
            }
            finally
            {
                if (icon.Mask != IntPtr.Zero) DeleteObject(icon.Mask);
                if (icon.Color != IntPtr.Zero) DeleteObject(icon.Color);
            }
        }

        // Use a per-stream high-resolution timer without changing system timer
        // resolution. Fall back to Sleep if the OS declines the timer.
        private sealed class FrameTimer : WaitHandle
        {
            [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
            private static extern Microsoft.Win32.SafeHandles.SafeWaitHandle CreateWaitableTimerEx(
                IntPtr attributes, string name, uint flags, uint access);
            [DllImport("kernel32.dll")]
            private static extern bool SetWaitableTimer(Microsoft.Win32.SafeHandles.SafeWaitHandle timer,
                ref long dueTime, int period, IntPtr callback, IntPtr state, bool resume);

            internal FrameTimer()
            {
                const uint highResolution = 2, synchronizeAndModify = 0x100002;
                SafeWaitHandle = CreateWaitableTimerEx(IntPtr.Zero, null, highResolution, synchronizeAndModify);
            }

            internal void Delay(long ticks)
            {
                if (ticks <= 0) return;
                long relative = -ticks;
                if (!SafeWaitHandle.IsInvalid &&
                    SetWaitableTimer(SafeWaitHandle, ref relative, 0, IntPtr.Zero, IntPtr.Zero, false))
                    WaitOne();
                else Thread.Sleep(TimeSpan.FromTicks(ticks));
            }
        }

        internal void SendFrames()
        {
            NetworkStream stream = socket.GetStream();
            double scale = Math.Min(1, Math.Min(1920.0 / captureBounds.Width, 1080.0 / captureBounds.Height));
            int width = Math.Max(1, (int)(captureBounds.Width * scale));
            int height = Math.Max(1, (int)(captureBounds.Height * scale));
            // 4:2:0 chroma requires even dimensions on both axes.
            if (codec != 0) { width = Math.Max(2, width & ~1); height = Math.Max(2, height & ~1); }
            var format = codec == 0 ? PixelFormat.Format24bppRgb : PixelFormat.Format32bppRgb;
            byte[] packet = codec == 0 ? null : new byte[MaxFrameBytes];
            var encoder = ImageCodecInfo.GetImageEncoders().First(formatInfo => formatInfo.FormatID == ImageFormat.Jpeg.Guid);
            using (var video = codec == 0 ? null : new VideoEncoder(ffmpeg, codec))
            using (var capture = new Bitmap(captureBounds.Width, captureBounds.Height, format))
            using (var scaled = new Bitmap(width, height, format))
            using (var desktop = DesktopCapture.TryCreate(captureBounds))
            using (var destination = Graphics.FromImage(scaled))
            using (var coding = new EncoderParameters(1))
            using (var timer = new FrameTimer())
            using (var jpeg = new MemoryStream())
            {
                coding.Param[0] = new EncoderParameter(System.Drawing.Imaging.Encoder.Quality, 90L);
                destination.InterpolationMode = InterpolationMode.HighQualityBicubic;
                var clock = Stopwatch.StartNew();
                bool accelerated = desktop != null;
                long nextFrame = 0;
                while (!closed)
                {
                    // Maintain a 60 Hz deadline without a burst after a slow capture.
                    long interval = TimeSpan.TicksPerSecond / (accelerated ? 60 : 30);
                    long now = clock.Elapsed.Ticks;
                    nextFrame = (now > nextFrame + interval ? now : nextFrame) + interval;
                    if (accelerated)
                    {
                        try
                        {
                            if (!desktop.Read(capture))
                            {
                                timer.Delay(nextFrame - clock.Elapsed.Ticks);
                                continue;
                            }
                        }
                        catch (COMException) { desktop.Dispose(); accelerated = false; }
                    }
                    bool cursor = CanDrawCursor();
                    if (!accelerated || cursor)
                    {
                        using (var source = Graphics.FromImage(capture))
                        {
                            if (!accelerated)
                                source.CopyFromScreen(captureBounds.Left, captureBounds.Top, 0, 0, capture.Size, CopyPixelOperation.SourceCopy);
                            if (cursor) DrawCursor(source);
                        }
                    }
                    var image = capture;
                    if (capture.Size != scaled.Size)
                    {
                        destination.DrawImage(capture, 0, 0, width, height);
                        image = scaled;
                    }
                    long began = Stopwatch.GetTimestamp();
                    int length;
                    if (video == null)
                    {
                        jpeg.SetLength(0);
                        image.Save(jpeg, encoder, coding);
                        length = (int)jpeg.Length;
                        packet = jpeg.GetBuffer();
                        encoderName = "gdi+";
                    }
                    else
                    {
                        length = video.Encode(image, packet);
                        encoderName = video.Backend;
                    }
                    long elapsed = Stopwatch.GetTimestamp() - began;
                    if (length <= MaxFrameBytes)
                    {
                        byte[] header = BitConverter.GetBytes(IPAddress.HostToNetworkOrder(length));
                        stream.Write(header, 0, header.Length);
                        stream.Write(packet, 0, length);
                        stats.Sent(length, elapsed);
                        firstSent = true;
                    }
                    timer.Delay(nextFrame - clock.Elapsed.Ticks);
                }
            }
        }

        internal void ReceiveFrames()
        {
            NetworkStream stream = socket.GetStream();
            byte[] header = new byte[4];
            while (!closed && ReadComplete(stream, header))
            {
                int length = IPAddress.NetworkToHostOrder(BitConverter.ToInt32(header, 0));
                if (length < 1 || length > MaxFrameBytes) throw new IOException("Mac sent an invalid video frame.");
                Frame frame;
                lock (frames) frame = recycled.Count == 0 ? new Frame() : recycled.Pop();
                if (frame.Bytes == null || frame.Bytes.Length < length)
                    frame.Bytes = new byte[Math.Min(MaxFrameBytes, length + 65536)];
                frame.Length = length;
                if (!ReadComplete(stream, frame.Bytes, length)) return;
                stats.Received(length);
                lock (frames)
                {
                    // Bounded backpressure. An inter frame depends on every
                    // reference since the last IDR and must reach the decoder.
                    while (codec != 0 && !closed && pending != null) Monitor.Wait(frames);
                    if (closed) return;
                    if (pending != null) recycled.Push(pending);
                    pending = frame;
                    Monitor.Pulse(frames);
                }
            }
        }

        internal void DecodeFrames()
        {
            using (var decoder = codec == 0 ? null : VideoPipe.Decoder(ffmpeg, codec))
            while (!closed)
            {
                Frame frame;
                lock (frames)
                {
                    while (!closed && pending == null) Monitor.Wait(frames);
                    if (closed) return;
                    frame = pending;
                    pending = null;
                    if (codec != 0) Monitor.Pulse(frames);
                }
                try
                {
                    long began = Stopwatch.GetTimestamp();
                    if (decoder != null) frame.Image = decoder.Decode(frame.Bytes, frame.Length);
                    else
                    {
                        // GDI+ requires the stream to stay alive for the image's lifetime.
                        frame.Stream = new MemoryStream(frame.Bytes, 0, frame.Length, false);
                        frame.Image = Image.FromStream(frame.Stream, false, true);
                        if (frame.Image.Width > 1920 || frame.Image.Height > 1080)
                            throw new IOException("Mac sent an oversized display frame.");
                    }
                    stats.Decoded(Stopwatch.GetTimestamp() - began);
                }
                catch { Recycle(frame); throw; }
                bool notify;
                lock (frames)
                {
                    if (closed) { Recycle(frame); return; }
                    notify = latest == null;
                    Recycle(latest);
                    latest = frame;
                }
                if (notify) Viewer.BeginInvoke((Action)PresentLatest);
            }
        }

        private void PresentLatest()
        {
            Frame next;
            lock (frames) { next = latest; latest = null; }
            if (next == null) return;
            UpdateHover();
            picture.Image = next.Image;
            if (!Viewer.Visible) Viewer.Show();
            MarkReady();
            stats.Presented();
            Recycle(displayed);
            displayed = next;
        }

        private void Recycle(Frame frame)
        {
            if (frame == null) return;
            if (frame.Image != null) frame.Image.Dispose();
            if (frame.Stream != null) frame.Stream.Dispose();
            frame.Image = null;
            frame.Stream = null;
            lock (frames) { if (!closed) recycled.Push(frame); }
        }

        private static bool ReadComplete(Stream stream, byte[] bytes, int length = 4)
        {
            int offset = 0;
            while (offset < length)
            {
                int count = stream.Read(bytes, offset, length - offset);
                if (count == 0) return false;
                offset += count;
            }
            return true;
        }

        public void Dispose()
        {
            if (closed) return;
            closed = true;
            socket.Close();
            refresh.Dispose();
            if (ready)
            {
                try { File.Delete(ReadyPath); }
                catch (IOException) {}
                catch (UnauthorizedAccessException) {}
            }
            if (switcher != null) switcher.Dispose();
            if (videoCursor != null) videoCursor.Dispose();
            if (magnificationReady)
            {
                if (cursorHidden) MagShowSystemCursor(true);
                MagUninitialize();
            }
            if (wroteLease)
            {
                try { File.Delete(leasePath); File.Delete(targetPath); }
                catch (IOException) { /* The routing lease will expire. */ }
                catch (UnauthorizedAccessException) { /* The routing lease will expire. */ }
            }
            lock (frames)
            {
                Monitor.PulseAll(frames);
                pending = null;
                recycled.Clear();
                Recycle(latest);
                latest = null;
            }
            picture.Image = null;
            Recycle(displayed);
            displayed = null;
            Viewer.Close();
        }
    }
}

// IDXGIOutputDuplication supplies a BGRA desktop texture without a blocking
// GDI screen read. Use only a matching landscape output on the default GPU.
// All COM references and mapped memory stay on the capture thread.
internal sealed class DesktopCapture : IDisposable
{
    [DllImport("d3d11.dll")]
    private static extern int D3D11CreateDevice(IntPtr adapter, uint kind, IntPtr software,
        uint flags, IntPtr levels, uint count, uint sdk, out IntPtr device, out uint feature, out IntPtr context);
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct OutputDesc
    {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] internal string Name;
        internal int Left, Top, Right, Bottom, Attached, Rotation;
        internal IntPtr Monitor;
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct TextureDesc
    {
        internal int Width, Height, Mips, Layers, Format, Samples, Quality, Usage, Bind, Access, Misc;
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct Mapped { internal IntPtr Pixels; internal int Pitch, Depth; }
    [StructLayout(LayoutKind.Sequential, Size = 48)]
    private struct FrameInfo { internal long Presented; }
    private delegate int GetAdapter(IntPtr self, out IntPtr adapter);
    private delegate int EnumOutputs(IntPtr self, int index, out IntPtr output);
    private delegate int GetDesc(IntPtr self, out OutputDesc desc);
    private delegate int DuplicateOutput(IntPtr self, IntPtr device, out IntPtr duplication);
    private delegate int CreateTexture(IntPtr self, ref TextureDesc desc, IntPtr initial, out IntPtr texture);
    private delegate int AcquireFrame(IntPtr self, uint timeout, out FrameInfo info, out IntPtr resource);
    private delegate int ReleaseFrame(IntPtr self);
    private delegate void CopyResource(IntPtr self, IntPtr destination, IntPtr source);
    private delegate int Map(IntPtr self, IntPtr resource, int subresource, int type, int flags, out Mapped data);
    private delegate void Unmap(IntPtr self, IntPtr resource, int subresource);

    private static T Method<T>(IntPtr instance, int slot) where T : class
    {
        IntPtr address = Marshal.ReadIntPtr(Marshal.ReadIntPtr(instance), slot * IntPtr.Size);
        return (T)(object)Marshal.GetDelegateForFunctionPointer(address, typeof(T));
    }

    private static IntPtr Query(IntPtr instance, string iid)
    {
        Guid id = new Guid(iid);
        IntPtr result;
        Marshal.ThrowExceptionForHR(Marshal.QueryInterface(instance, ref id, out result));
        return result;
    }

    private IntPtr device, context, duplication, texture;
    private AcquireFrame acquire;
    private ReleaseFrame release;
    private CopyResource copy;
    private Map map;
    private Unmap unmap;
    private readonly Rectangle bounds;
    private bool ready, rotated;

    internal DesktopCapture(Rectangle bounds)
    {
        this.bounds = bounds;
        IntPtr dxgi = IntPtr.Zero, adapter = IntPtr.Zero;
        try
        {
            uint feature;
            Marshal.ThrowExceptionForHR(D3D11CreateDevice(IntPtr.Zero, 1, IntPtr.Zero, 0,
                IntPtr.Zero, 0, 7, out device, out feature, out context));
            dxgi = Query(device, "54ec77fa-1377-44e6-8c32-88fd5f44c84c");
            Marshal.ThrowExceptionForHR(Method<GetAdapter>(dxgi, 7)(dxgi, out adapter));
            for (int i = 0; ; i++)
            {
                IntPtr output;
                Marshal.ThrowExceptionForHR(Method<EnumOutputs>(adapter, 7)(adapter, i, out output));
                try
                {
                    OutputDesc desc;
                    Marshal.ThrowExceptionForHR(Method<GetDesc>(output, 7)(output, out desc));
                    if (desc.Attached == 0 || desc.Rotation != 1 && desc.Rotation != 3 ||
                        Rectangle.FromLTRB(desc.Left, desc.Top, desc.Right, desc.Bottom) != bounds) continue;
                    rotated = desc.Rotation == 3;
                    var output1 = Query(output, "00cddea8-939b-4b83-a340-a685226666cc");
                    try { Marshal.ThrowExceptionForHR(Method<DuplicateOutput>(output1, 22)(output1, device, out duplication)); }
                    finally { Marshal.Release(output1); }
                    break;
                }
                finally { Marshal.Release(output); }
            }
            var config = new TextureDesc { Width = bounds.Width, Height = bounds.Height, Mips = 1,
                Layers = 1, Format = 87, Samples = 1, Usage = 3, Access = 0x20000 };
            Marshal.ThrowExceptionForHR(Method<CreateTexture>(device, 5)(device, ref config, IntPtr.Zero, out texture));
            acquire = Method<AcquireFrame>(duplication, 8);
            release = Method<ReleaseFrame>(duplication, 14);
            copy = Method<CopyResource>(context, 47);
            map = Method<Map>(context, 14);
            unmap = Method<Unmap>(context, 15);
        }
        catch { Dispose(); throw; }
        finally
        {
            if (adapter != IntPtr.Zero) Marshal.Release(adapter);
            if (dxgi != IntPtr.Zero) Marshal.Release(dxgi);
        }
    }

    internal static DesktopCapture TryCreate(Rectangle bounds)
    {
        try { return new DesktopCapture(bounds); }
        catch (COMException) { return null; }
        catch (InvalidCastException) { return null; }
        catch (ArgumentException) { return null; }
        catch (DllNotFoundException) { return null; }
        catch (EntryPointNotFoundException) { return null; }
    }

    internal bool Read(Bitmap destination)
    {
        FrameInfo info;
        IntPtr resource;
        int result = acquire(duplication, ready ? 0u : 100u, out info, out resource);
        if (result == unchecked((int)0x887A0027))
        {
            if (!ready) throw new COMException("No initial desktop frame.");
        }
        else
        {
            Marshal.ThrowExceptionForHR(result);
            try
            {
                if (info.Presented != 0)
                {
                    var source = Query(resource, "6f15aaf2-d208-4e89-9ab4-489535d34f9c");
                    try { copy(context, texture, source); }
                    finally { Marshal.Release(source); }
                    ready = true;
                }
            }
            finally { Marshal.Release(resource); Marshal.ThrowExceptionForHR(release(duplication)); }
        }
        if (!ready) return false;
        Mapped data;
        Marshal.ThrowExceptionForHR(map(context, texture, 0, 1, 0, out data));
        try
        {
            using (var image = new Bitmap(bounds.Width, bounds.Height, data.Pitch, PixelFormat.Format32bppRgb, data.Pixels))
            using (var graphics = Graphics.FromImage(destination))
                graphics.DrawImageUnscaled(image, 0, 0);
            if (rotated) destination.RotateFlip(RotateFlipType.Rotate180FlipNone);
        }
        finally { unmap(context, texture, 0); }
        return true;
    }

    public void Dispose()
    {
        foreach (IntPtr item in new[] { texture, duplication, context, device })
            if (item != IntPtr.Zero) Marshal.Release(item);
        texture = duplication = context = device = IntPtr.Zero;
    }
}
