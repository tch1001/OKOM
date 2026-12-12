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
    private readonly System.Windows.Forms.Timer managed = new System.Windows.Forms.Timer { Interval = 1000 };
    private string currentRequest;
    private DateTime nextConnection;
    private Session active;

    private sealed class Request
    {
        public string peer { get; set; }
        public string display { get; set; }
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
        FormClosing += delegate { managed.Stop(); EndSwap(null); };
        managed.Tick += delegate { CheckRequest(); };
        if (launchManaged) Handle.ToInt64();
        managed.Start();
    }

    protected override void SetVisibleCore(bool value)
    {
        base.SetVisibleCore(value && !launchManaged);
    }

    private void CheckRequest()
    {
        Request request = null;
        try
        {
            File.WriteAllText(Path.Combine(StatePath, "screen-swap-helper.txt"), "");
            string path = Path.Combine(StatePath, "screen-swap-command.json");
            if (DateTime.UtcNow - File.GetLastWriteTimeUtc(path) < TimeSpan.FromSeconds(4))
                request = new JavaScriptSerializer().Deserialize<Request>(File.ReadAllText(path));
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
        string key = request.peer + "\n" + request.display + "\n" + request.show_cursor;
        if (currentRequest != key)
        {
            EndSwap(null);
            currentRequest = key;
            nextConnection = DateTime.MinValue;
        }
        if (active != null || DateTime.UtcNow < nextConnection) return;
        var display = Screen.AllScreens.FirstOrDefault(screen => screen.DeviceName == request.display);
        if (display == null)
        {
            status.Text = "The selected Windows display is disconnected.";
            return;
        }
        nextConnection = DateTime.UtcNow.AddSeconds(2);
        BeginSwap(display, request.peer, request.show_cursor);
    }

    private async void BeginSwap(Screen selected = null, string peer = null, bool showCursor = true)
    {
        if (active != null || displays.SelectedIndex < 0) return;
        string tokenPath = Path.Combine(StatePath, "screen-swap-token");
        string token;
        try { token = File.ReadAllText(tokenPath).Trim(); }
        catch (IOException) { status.Text = "The display swap pairing file is missing."; return; }
        if (token.Length != 32 || !token.All(Uri.IsHexDigit)) { status.Text = "The display swap pairing file is invalid."; return; }

        var session = new Session((selected ?? screens[displays.SelectedIndex]).Bounds, peer, showCursor, EndSwap);
        active = session;
        start.Enabled = false;
        displays.Enabled = false;
        stop.Enabled = true;
        status.Text = "Connecting to the Mac…";
        try
        {
            await Task.Run(() => session.Connect(token));
            if (active != session) return;
            session.Viewer.FormClosed += delegate { if (active == session) EndSwap("Swap stopped."); };
            session.Viewer.Show();
            if (!SetLayeredWindowAttributes(session.Viewer.Handle, 0, 255, 2))
                throw new InvalidOperationException("Windows could not make the viewer click-through.");
            if (!SetWindowDisplayAffinity(session.Viewer.Handle, 0x11)) throw new InvalidOperationException("Windows could not exclude the viewer from the capture.");
            Hide();
            session.StartViewer();
            Task capture = Task.Run(() => session.SendFrames());
            Task playback = Task.Run(() => session.ReceiveFrames());
            Task decode = Task.Run(() => session.DecodeFrames());
            Task complete = await Task.WhenAny(capture, playback, decode);
            await complete;
            if (active == session) EndSwap("Mac stopped the swap.");
        }
        catch (Exception error)
        {
            if (active == session) EndSwap(error.InnerException == null ? error.Message : error.InnerException.Message);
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

    private sealed class ClickThroughViewer : Form
    {
        protected override bool ShowWithoutActivation { get { return true; } }

        protected override CreateParams CreateParams
        {
            get
            {
                const int layered = 0x00080000;
                const int transparent = 0x00000020;
                const int noActivate = 0x08000000;
                CreateParams parameters = base.CreateParams;
                parameters.ExStyle |= layered | transparent | noActivate;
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

        internal void Poll()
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
            if (request == null || request.id == 0 || request.action == "cancel") { Hide(); return; }
            if (request.action == "apps")
            {
                Hide();
                try { Process.Start("explorer.exe", "shell:AppsFolder"); }
                catch (System.ComponentModel.Win32Exception error) { Trace.WriteLine(error.Message); }
                return;
            }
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
                if (name != "OKOM Display Swap" && !name.EndsWith("Esc to stop", StringComparison.Ordinal))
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
        protected override void OnPaint(PaintEventArgs e)
        {
            CompositingMode previous = e.Graphics.CompositingMode;
            try
            {
                // JPEG pixels are opaque. Upscaling still needs the usual edge blending.
                if (Image != null && Math.Min(ClientSize.Width / (double)Image.Width,
                    ClientSize.Height / (double)Image.Height) <= 1)
                    e.Graphics.CompositingMode = CompositingMode.SourceCopy;
                base.OnPaint(e);
            }
            finally { e.Graphics.CompositingMode = previous; }
        }
    }

    private sealed class Session : IDisposable
    {
        private readonly Rectangle bounds;
        private readonly TcpClient socket = new TcpClient();
        private readonly PictureBox picture = new VideoPictureBox { Dock = DockStyle.Fill, BackColor = Color.Black, SizeMode = PictureBoxSizeMode.Zoom };
        private readonly System.Windows.Forms.Timer refresh = new System.Windows.Forms.Timer { Interval = 25 };
        private readonly object frames = new object();
        private readonly string leasePath = Path.Combine(StatePath, "screen-swap-input.json");
        private readonly string targetPath = Path.Combine(StatePath, "screen-swap-target.json");
        private readonly string cursorPath = Path.Combine(StatePath, "screen-swap-cursor");
        private readonly string peer;
        private readonly bool integrated;
        private readonly bool showCursor;
        private bool magnificationReady;
        private bool cursorHidden;
        private bool pointerOnVideo;
        private readonly WindowSwitcher switcher;
        private volatile bool drawProjectedCursor;
        private readonly Stopwatch leaseClock = Stopwatch.StartNew();
        private long nextRenewal;
        private long escapeSince = -1;
        private bool wroteLease;
        // A complete JPEG can replace any older JPEG without a reference frame.
        // Keep at most one waiting for decode and one waiting for the UI.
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
        internal readonly Form Viewer;

        internal Session(Rectangle bounds, string peer, bool showCursor, Action<string> stop)
        {
            this.bounds = bounds;
            this.peer = peer ?? "mac";
            integrated = peer != null;
            if (integrated) switcher = new WindowSwitcher(bounds);
            this.showCursor = showCursor;
            Viewer = new ClickThroughViewer { Bounds = bounds, StartPosition = FormStartPosition.Manual,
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
                if (switcher != null) switcher.Poll();
                if (picture.Image == null || leaseClock.ElapsedMilliseconds < nextRenewal) return;
                try { RenewLease(picture.Image.Size); }
                catch (IOException error) { stop("Could not enable swap controls. " + error.Message); }
                catch (UnauthorizedAccessException error) { stop("Could not enable swap controls. " + error.Message); }
            };
        }

        private void UpdateCursor()
        {
            if (!integrated || picture.Image == null) return;
            bool onDisplay = bounds.Contains(Cursor.Position);
            if (showCursor)
            {
                try { pointerOnVideo = File.ReadAllText(cursorPath) == "video"; }
                catch (IOException) {}
                catch (UnauthorizedAccessException) {}
            }
            bool onVideo = showCursor && onDisplay && pointerOnVideo;
            drawProjectedCursor = onVideo;
            bool hide = onDisplay && (!showCursor || onVideo);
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
                peer, display, image_width = image.Width, image_height = image.Height, integrated
            }));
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

        internal void Connect(string token)
        {
            socket.Connect(IPAddress.Loopback, LocalPort);
            socket.NoDelay = true;
            socket.ReceiveTimeout = 10000;
            socket.SendTimeout = 10000;
            NetworkStream stream = socket.GetStream();
            byte[] secret = Encoding.ASCII.GetBytes(token);
            stream.Write(secret, 0, secret.Length);
            if (stream.ReadByte() != 0x79) throw new IOException("The Mac is not accepting a swap. Choose Start Swap on the Mac first.");
            socket.ReceiveTimeout = 0;
        }

        internal void StartViewer() { refresh.Start(); }

        private void DrawCursor(Graphics graphics)
        {
            var cursor = new CursorInfo { Size = Marshal.SizeOf(typeof(CursorInfo)) };
            IconInfo icon;
            if (!GetCursorInfo(ref cursor) || (cursor.Flags & 1) == 0 ||
                !bounds.Contains(cursor.Location) || !GetIconInfo(cursor.Cursor, out icon)) return;
            try
            {
                IntPtr dc = graphics.GetHdc();
                try
                {
                    DrawIconEx(dc, cursor.Location.X - bounds.Left - icon.HotspotX,
                        cursor.Location.Y - bounds.Top - icon.HotspotY, cursor.Cursor, 0, 0, 0, IntPtr.Zero, 3);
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
            double scale = Math.Min(1, Math.Min(1920.0 / bounds.Width, 1080.0 / bounds.Height));
            int width = Math.Max(1, (int)(bounds.Width * scale));
            int height = Math.Max(1, (int)(bounds.Height * scale));
            var encoder = ImageCodecInfo.GetImageEncoders().First(codec => codec.FormatID == ImageFormat.Jpeg.Guid);
            using (var capture = new Bitmap(bounds.Width, bounds.Height, PixelFormat.Format24bppRgb))
            using (var scaled = new Bitmap(width, height, PixelFormat.Format24bppRgb))
            using (var desktop = DesktopCapture.TryCreate(bounds))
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
                    bool cursor = integrated ? drawProjectedCursor : showCursor;
                    if (!accelerated || cursor)
                    {
                        using (var source = Graphics.FromImage(capture))
                        {
                            if (!accelerated)
                                source.CopyFromScreen(bounds.Left, bounds.Top, 0, 0, capture.Size, CopyPixelOperation.SourceCopy);
                            if (cursor) DrawCursor(source);
                        }
                    }
                    jpeg.SetLength(0);
                    if (capture.Size == scaled.Size) capture.Save(jpeg, encoder, coding);
                    else {
                        destination.DrawImage(capture, 0, 0, width, height);
                        scaled.Save(jpeg, encoder, coding);
                    }
                    int length = (int)jpeg.Length;
                    if (length <= MaxFrameBytes)
                    {
                        byte[] header = BitConverter.GetBytes(IPAddress.HostToNetworkOrder(length));
                        stream.Write(header, 0, header.Length);
                        stream.Write(jpeg.GetBuffer(), 0, length);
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
                lock (frames)
                {
                    if (closed) return;
                    if (pending != null) recycled.Push(pending);
                    pending = frame;
                    Monitor.Pulse(frames);
                }
            }
        }

        internal void DecodeFrames()
        {
            while (!closed)
            {
                Frame frame;
                lock (frames)
                {
                    while (!closed && pending == null) Monitor.Wait(frames);
                    if (closed) return;
                    frame = pending;
                    pending = null;
                }
                try
                {
                    // GDI+ requires the stream to stay alive for the image's lifetime.
                    frame.Stream = new MemoryStream(frame.Bytes, 0, frame.Length, false);
                    frame.Image = Image.FromStream(frame.Stream, false, true);
                    if (frame.Image.Width > 1920 || frame.Image.Height > 1080)
                        throw new IOException("Mac sent an oversized display frame.");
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
            picture.Image = next.Image;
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
            if (switcher != null) switcher.Dispose();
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
