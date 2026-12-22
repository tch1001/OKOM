using System;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;
using System.Web.Script.Serialization;
using Microsoft.Win32.SafeHandles;

// One persistent, hidden FFmpeg process per active direction. No files contain
// pixel data. The peer sees only length-prefixed Annex B access units.
internal sealed class VideoPipe : IDisposable
{
    internal sealed class Failure : IOException
    {
        internal Failure(string description, Exception cause) : base(description, cause) {}
    }

    private const int FrameLimit = 4000000;
    private readonly Process child;
    private readonly FileStream input, output;
    private readonly Timer watchdog;
    private readonly bool encode;
    private readonly byte[] delimiter;
    private readonly byte[] bitmapHeader = new byte[54];
    private volatile string error;
    private bool aviStarted;
    private long deadline;
    internal readonly string Backend;

    internal static string Name(int codec) { return codec == 1 ? "h264" : codec == 2 ? "hevc" : "jpeg"; }

    // An explicit JPEG preference and old controllers use the old protocol.
    internal static int Mask(string requested, string executable, bool fallback)
    {
        if (requested != "h264" && requested != "hevc" && requested != "auto") return -1;
        if (fallback || !File.Exists(executable)) return 0;
        return requested == "h264" ? 1 : requested == "hevc" ? 2 : 3;
    }

    internal static int Negotiate(Stream network, int mask, out int codec)
    {
        codec = 0;
        if (mask >= 0)
            network.Write(new byte[] { (byte)'O', (byte)'K', (byte)'V', (byte)mask }, 0, 4);
        int direction = network.ReadByte();
        if (direction != 0x79 && direction != 0x76 && direction != 0x77)
            throw new IOException("The Mac is not accepting a display connection.");
        if (mask >= 0)
        {
            codec = network.ReadByte();
            if (codec < 0 || codec > 2 || (codec & mask) != codec)
                throw new Failure("Invalid display codec response.", null);
        }
        return direction;
    }

    internal static VideoPipe Encoder(string program, int codec, Size size, bool software)
    {
        string backend = software ? (codec == 1 ? "libx264" : "libx265") : Name(codec) + "_nvenc";
        string quality = software
            ? "-pix_fmt yuv420p -preset ultrafast -tune zerolatency " +
              (codec == 1 ? "-x264-params " : "-x265-params ") + "repeat-headers=1:annexb=1:aud=1"
            : "-preset p2 -tune ull -zerolatency 1 -rc-lookahead 0 -delay 0 -aud 1 -rc vbr";
        // Non-seekable AVI provides a size for each complete access unit.
        // Unlike looking for the next start code this adds no frame of latency.
        string args = "-f rawvideo -pix_fmt bgra -video_size " + size.Width + "x" + size.Height +
            " -framerate 60 -i pipe:0 -fps_mode passthrough -c:v " + backend + " " + quality +
            " -b:v 36M -maxrate 44M -bufsize 2M -bf 0 -g 60 -f avi";
        return new VideoPipe(program, args, backend, codec, true);
    }

    internal static VideoPipe Decoder(string program, int codec)
    {
        // Emit top-down DIB pixels by compensating for BMP's usual row order.
        string args = "-flags +low_delay -threads 1 -hwaccel d3d11va -f " + Name(codec) +
            " -i pipe:0 -fps_mode passthrough -vf vflip -c:v bmp -threads 1 -pix_fmt bgr24 -f image2pipe";
        return new VideoPipe(program, args, "d3d11va", codec, false);
    }

    private VideoPipe(string program, string arguments, string backend, int codec, bool encode)
    {
        Backend = backend;
        this.encode = encode;
        // End a complete access unit immediately, even on a static desktop.
        // These delimiters are local to FFmpeg and never travel on the wire.
        delimiter = codec == 1 ? new byte[] { 0, 0, 0, 1, 9, 16 } : new byte[] { 0, 0, 0, 1, 70, 1, 80 };
        var info = new ProcessStartInfo {
            FileName = program, UseShellExecute = false, CreateNoWindow = true, WindowStyle = ProcessWindowStyle.Hidden,
            RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true,
            Arguments = "-nostdin -hide_banner -loglevel error -xerror -probesize 32 -analyzeduration 1 -fpsprobesize 0 " +
                        "-filter_threads 4 " + arguments + " -flush_packets 1 pipe:1"
        };
        child = new Process { StartInfo = info };
        child.ErrorDataReceived += delegate(object sender, DataReceivedEventArgs e) {
            if (!String.IsNullOrWhiteSpace(e.Data) && error == null)
                error = e.Data.Substring(0, Math.Min(e.Data.Length, 240));
        };
        try
        {
            child.Start();
            child.BeginErrorReadLine();
            input = (FileStream)child.StandardInput.BaseStream;
            output = (FileStream)child.StandardOutput.BaseStream;
            watchdog = new Timer(CheckDeadline, null, 250, 250);
        }
        catch (Exception ex)
        {
            Dispose();
            throw new Failure("Could not start " + backend + ".", ex);
        }
    }

    private void CheckDeadline(object unused)
    {
        long due = Interlocked.Read(ref deadline);
        if (due == 0 || Stopwatch.GetTimestamp() < due) return;
        error = "Timed out waiting for a video frame.";
        StopChild();
    }

    private void StopChild()
    {
        try { if (!child.HasExited) child.Kill(); }
        catch (InvalidOperationException) {}
        catch (System.ComponentModel.Win32Exception) {}
    }

    public void Dispose()
    {
        if (watchdog != null) watchdog.Dispose();
        StopChild();
        if (input != null) input.Dispose();
        if (output != null) output.Dispose();
        child.Dispose();
    }

    private Failure Failed(Exception ex)
    {
        return new Failure(Backend + (encode ? " encoder" : " decoder") + ": " + (error ?? ex.Message), ex);
    }

    // Transfer the bitmap directly through the pipe, without a second 8 MB
    // managed buffer or per-row interop calls on each 1080p frame.
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool WriteFile(SafeFileHandle handle, IntPtr buffer, int size, out int written, IntPtr overlapped);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool ReadFile(SafeFileHandle handle, IntPtr buffer, int size, out int read, IntPtr overlapped);

    private static void Transfer(SafeFileHandle handle, IntPtr pointer, int length, bool write)
    {
        while (length > 0)
        {
            int count;
            bool ok = write ? WriteFile(handle, pointer, length, out count, IntPtr.Zero)
                            : ReadFile(handle, pointer, length, out count, IntPtr.Zero);
            if (!ok || count == 0) throw new EndOfStreamException("Video pipe closed.");
            length -= count;
            pointer = IntPtr.Add(pointer, count);
        }
    }

    internal int Encode(Bitmap image, byte[] packet)
    {
        Interlocked.Exchange(ref deadline, Stopwatch.GetTimestamp() + Stopwatch.Frequency * 4);
        try
        {
            var data = image.LockBits(new Rectangle(Point.Empty, image.Size), ImageLockMode.ReadOnly, PixelFormat.Format32bppRgb);
            try
            {
                if (data.Stride != image.Width * 4) throw new IOException("Unexpected encoder stride.");
                Transfer(input.SafeFileHandle, data.Scan0, data.Stride * image.Height, true);
            }
            finally { image.UnlockBits(data); }

            if (!aviStarted)
            {
                // Skip FFmpeg's RIFF header and optional metadata chunks.
                int tag = 0;
                for (int n = 0; tag != 0x6d6f7669; n++) // movi
                {
                    int b = output.ReadByte();
                    if (b < 0 || n >= 65536) throw new IOException("Missing video packet header.");
                    tag = (tag << 8) | b;
                }
                aviStarted = true;
            }
            ReadPacket(packet, 8);
            int length = BitConverter.ToInt32(packet, 4);
            if (packet[0] != '0' || packet[1] != '0' || packet[2] != 'd' || packet[3] != 'c' ||
                length <= 0 || length > FrameLimit) throw new IOException("Invalid encoder packet.");
            ReadPacket(packet, length + (length & 1));
            return NormalizeStartCodes(packet, length);
        }
        catch (Exception ex) { throw Failed(ex); }
        finally { Interlocked.Exchange(ref deadline, 0); }
    }

    private void ReadPacket(byte[] bytes, int length)
    {
        for (int offset = 0; offset < length;)
        {
            int count = output.Read(bytes, offset, length - offset);
            if (count == 0) throw new EndOfStreamException("The encoder stopped.");
            offset += count;
        }
    }

    // FFmpeg can mix three- and four-byte delimiters. Normalize before sending.
    internal static int NormalizeStartCodes(byte[] bytes, int length)
    {
        if (length < 4 || bytes[0] != 0 || bytes[1] != 0 ||
            (bytes[2] != 1 && (bytes[2] != 0 || bytes[3] != 1))) throw new IOException("Expected Annex B.");
        for (int i = 2; i < length; i++)
        {
            if (bytes[i] != 1 || bytes[i - 1] != 0 || bytes[i - 2] != 0 ||
                (i >= 3 && bytes[i - 3] == 0)) continue;
            if (length >= Math.Min(FrameLimit, bytes.Length)) throw new IOException("Video packet too large.");
            Buffer.BlockCopy(bytes, i, bytes, i + 1, length - i);
            bytes[i++] = 0;
            length++;
        }
        return length;
    }

    internal Bitmap Decode(byte[] bytes, int length)
    {
        Interlocked.Exchange(ref deadline, Stopwatch.GetTimestamp() + Stopwatch.Frequency * 4);
        try
        {
            input.Write(bytes, 0, length);
            input.Write(delimiter, 0, delimiter.Length);
            input.Flush();
            var pinned = GCHandle.Alloc(bitmapHeader, GCHandleType.Pinned);
            try { Transfer(output.SafeFileHandle, pinned.AddrOfPinnedObject(), bitmapHeader.Length, false); }
            finally { pinned.Free(); }
            int width = BitConverter.ToInt32(bitmapHeader, 18);
            int height = BitConverter.ToInt32(bitmapHeader, 22);
            if (bitmapHeader[0] != 'B' || bitmapHeader[1] != 'M' ||
                BitConverter.ToInt32(bitmapHeader, 10) != bitmapHeader.Length ||
                BitConverter.ToInt16(bitmapHeader, 28) != 24 ||
                width <= 0 || width > 1920 || height <= 0 || height > 1080)
                throw new IOException("Invalid decoded video frame.");
            var image = new Bitmap(width, height, PixelFormat.Format24bppRgb);
            try
            {
                var data = image.LockBits(new Rectangle(Point.Empty, image.Size), ImageLockMode.WriteOnly, image.PixelFormat);
                try
                {
                    int size = data.Stride * height;
                    if (data.Stride <= 0 || size + bitmapHeader.Length != BitConverter.ToInt32(bitmapHeader, 2))
                        throw new IOException("Invalid decoder stride.");
                    Transfer(output.SafeFileHandle, data.Scan0, size, false);
                }
                finally { image.UnlockBits(data); }
                return image;
            }
            catch { image.Dispose(); throw; }
        }
        catch (Exception ex) { throw Failed(ex); }
        finally { Interlocked.Exchange(ref deadline, 0); }
    }
}

internal sealed class VideoEncoder : IDisposable
{
    private readonly string program;
    private readonly int codec;
    private VideoPipe pipe;
    internal string Backend { get { return pipe.Backend; } }

    internal VideoEncoder(string program, int codec)
    {
        this.program = program;
        this.codec = codec;
    }

    internal int Encode(Bitmap image, byte[] packet)
    {
        if (pipe != null) return pipe.Encode(image, packet);
        try
        {
            pipe = VideoPipe.Encoder(program, codec, image.Size, false);
            return pipe.Encode(image, packet);
        }
        catch (VideoPipe.Failure)
        {
            // A machine without NVENC can use x264/x265. Switch only before
            // the first packet. Later failures require a new JPEG session.
            if (pipe != null) pipe.Dispose();
            pipe = VideoPipe.Encoder(program, codec, image.Size, true);
            return pipe.Encode(image, packet);
        }
    }

    public void Dispose() { if (pipe != null) pipe.Dispose(); }
}

internal sealed class VideoStats
{
    private readonly Stopwatch clock = Stopwatch.StartNew();
    private long sent, received, decoded, shown, txBytes, rxBytes, encodeTicks, decodeTicks;
    internal bool Due { get { return clock.ElapsedMilliseconds >= 1500; } }

    internal void Sent(int bytes, long ticks)
    {
        lock (clock) { sent++; txBytes += bytes; encodeTicks += ticks; }
    }

    internal void Received(int bytes) { lock (clock) { received++; rxBytes += bytes; } }
    internal void Decoded(long ticks) { lock (clock) { decoded++; decodeTicks += ticks; } }
    internal void Presented() { lock (clock) { shown++; } }

    internal string Snapshot(int codec, string encoder, string fallback)
    {
        lock (clock)
        {
            double seconds = Math.Max(0.001, clock.Elapsed.TotalSeconds);
            var report = new {
                codec = VideoPipe.Name(codec), encoder,
                decoder = received == 0 ? null : codec == 0 ? "gdi+" : "d3d11va",
                fallback,
                tx_fps = Math.Round(sent / seconds, 1), rx_fps = Math.Round(received / seconds, 1),
                presented_fps = Math.Round(shown / seconds, 1),
                tx_mbps = Math.Round(txBytes * 8e-6 / seconds, 2), rx_mbps = Math.Round(rxBytes * 8e-6 / seconds, 2),
                encode_ms = Math.Round(encodeTicks * 1000.0 / Stopwatch.Frequency / Math.Max(sent, 1), 2),
                decode_ms = Math.Round(decodeTicks * 1000.0 / Stopwatch.Frequency / Math.Max(decoded, 1), 2)
            };
            sent = received = decoded = shown = txBytes = rxBytes = encodeTicks = decodeTicks = 0;
            clock.Restart();
            return new JavaScriptSerializer().Serialize(report);
        }
    }
}
