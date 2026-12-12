using System;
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
        managed.Start();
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
            Task complete = await Task.WhenAny(capture, playback);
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

    private sealed class Session : IDisposable
    {
        private readonly Rectangle bounds;
        private readonly TcpClient socket = new TcpClient();
        private readonly PictureBox picture = new PictureBox { Dock = DockStyle.Fill, BackColor = Color.Black, SizeMode = PictureBoxSizeMode.Zoom };
        private readonly System.Windows.Forms.Timer refresh = new System.Windows.Forms.Timer { Interval = 25 };
        private readonly object frames = new object();
        private readonly string leasePath = Path.Combine(StatePath, "screen-swap-input.json");
        private readonly string targetPath = Path.Combine(StatePath, "screen-swap-target.json");
        private readonly string peer;
        private readonly bool integrated;
        private readonly bool showCursor;
        private readonly Stopwatch leaseClock = Stopwatch.StartNew();
        private long nextRenewal;
        private bool wroteLease;
        private Bitmap latest;
        private volatile bool closed;
        internal readonly Form Viewer;

        internal Session(Rectangle bounds, string peer, bool showCursor, Action<string> stop)
        {
            this.bounds = bounds;
            this.peer = peer ?? "mac";
            integrated = peer != null;
            this.showCursor = showCursor;
            Viewer = new ClickThroughViewer { Bounds = bounds, StartPosition = FormStartPosition.Manual,
                FormBorderStyle = FormBorderStyle.None, BackColor = Color.Black,
                TopMost = true, ShowInTaskbar = false, Text = "Mac display · F12 to switch control · Esc to stop" };
            Viewer.Controls.Add(picture);
            refresh.Tick += delegate {
                if (!integrated && GetAsyncKeyState((int)Keys.Escape) < 0)
                {
                    stop("Swap stopped.");
                    return;
                }
                Bitmap frame;
                lock (frames) { frame = latest; latest = null; }
                if (frame != null)
                {
                    var old = picture.Image;
                    picture.Image = frame;
                    if (old != null) old.Dispose();
                }
                if (picture.Image == null || leaseClock.ElapsedMilliseconds < nextRenewal) return;
                try { RenewLease(picture.Image.Size); }
                catch (IOException error) { stop("Could not enable swap controls. " + error.Message); }
                catch (UnauthorizedAccessException error) { stop("Could not enable swap controls. " + error.Message); }
            };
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

        internal void SendFrames()
        {
            NetworkStream stream = socket.GetStream();
            double scale = Math.Min(1, Math.Min(1920.0 / bounds.Width, 1080.0 / bounds.Height));
            int width = Math.Max(1, (int)(bounds.Width * scale));
            int height = Math.Max(1, (int)(bounds.Height * scale));
            var encoder = ImageCodecInfo.GetImageEncoders().First(codec => codec.FormatID == ImageFormat.Jpeg.Guid);
            using (var capture = new Bitmap(bounds.Width, bounds.Height, PixelFormat.Format24bppRgb))
            using (var scaled = new Bitmap(width, height, PixelFormat.Format24bppRgb))
            using (var source = Graphics.FromImage(capture))
            using (var destination = Graphics.FromImage(scaled))
            using (var coding = new EncoderParameters(1))
            using (var jpeg = new MemoryStream())
            {
                coding.Param[0] = new EncoderParameter(System.Drawing.Imaging.Encoder.Quality, 90L);
                destination.InterpolationMode = InterpolationMode.HighQualityBicubic;
                var clock = Stopwatch.StartNew();
                while (!closed)
                {
                    long nextFrame = clock.ElapsedMilliseconds + 50;
                    source.CopyFromScreen(bounds.Left, bounds.Top, 0, 0, capture.Size, CopyPixelOperation.SourceCopy);
                    if (showCursor) DrawCursor(source);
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
                    int delay = (int)(nextFrame - clock.ElapsedMilliseconds);
                    if (delay > 0) Thread.Sleep(delay);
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
                byte[] frame = new byte[length];
                if (!ReadComplete(stream, frame)) return;
                using (var encoded = new MemoryStream(frame, false))
                using (var decoded = Image.FromStream(encoded, false, true))
                {
                    if (decoded.Width > 1920 || decoded.Height > 1080) throw new IOException("Mac sent an oversized display frame.");
                    var copy = new Bitmap(decoded);
                    lock (frames)
                    {
                        if (closed) { copy.Dispose(); return; }
                        if (latest != null) latest.Dispose();
                        latest = copy;
                    }
                }
            }
        }

        private static bool ReadComplete(Stream stream, byte[] bytes)
        {
            int offset = 0;
            while (offset < bytes.Length)
            {
                int count = stream.Read(bytes, offset, bytes.Length - offset);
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
            if (wroteLease)
            {
                try { File.Delete(leasePath); File.Delete(targetPath); }
                catch (IOException) { /* The routing lease will expire. */ }
                catch (UnauthorizedAccessException) { /* The routing lease will expire. */ }
            }
            lock (frames) { if (latest != null) latest.Dispose(); latest = null; }
            if (picture.Image != null) picture.Image.Dispose();
            picture.Image = null;
            Viewer.Close();
        }
    }
}
