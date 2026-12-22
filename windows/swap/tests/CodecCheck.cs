using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Net;
using System.Text;

// Offscreen only. No desktop capture, viewer, controller files, or network.
internal static class CodecCheck
{
    private static readonly Stopwatch Clock = Stopwatch.StartNew();

    private static void Require(bool valid, string text)
    {
        if (!valid) throw new Exception(text);
    }

    private static void Handshake(string ffmpeg)
    {
        Require(VideoPipe.Mask(null, ffmpeg, false) == -1, "Legacy request");
        Require(VideoPipe.Mask("jpeg", ffmpeg, false) == -1, "Legacy JPEG");
        Require(VideoPipe.Mask("auto", null, false) == 0, "Missing FFmpeg");
        Require(VideoPipe.Mask("hevc", ffmpeg, true) == 0, "Session recovery");
        Require(VideoPipe.Mask("h264", ffmpeg, false) == 1, "H.264 preference");
        Require(VideoPipe.Mask("hevc", ffmpeg, false) == 2, "HEVC preference");
        Require(VideoPipe.Mask("auto", ffmpeg, false) == 3, "Auto preference");

        foreach (int mask in new[] {-1, 0, 1, 2, 3})
        foreach (byte direction in new byte[] { 0x79, 0x76, 0x77 })
        {
            int chosen = mask <= 0 ? 0 : mask == 2 ? 2 : 1;
            byte[] response = mask < 0 ? new byte[] {direction} :
                new byte[] {0, 0, 0, 0, direction, (byte)chosen};
            int actual;
            Require(VideoPipe.Negotiate(new MemoryStream(response), mask, out actual) == direction &&
                chosen == actual, "Unexpected codec or direction");
            if (mask >= 0) Require(Encoding.ASCII.GetString(response, 0, 3) == "OKV" &&
                response[3] == mask, "Wire header");
        }
        try
        {
            int ignored;
            VideoPipe.Negotiate(new MemoryStream(new byte[] {0,0,0,0,0x79,2}), 1, out ignored);
            throw new Exception("Disallowed codec accepted");
        }
        catch (VideoPipe.Failure) {}
    }

    private static void Report(string label, List<double> samples)
    {
        Require(samples.Count > 1, "No video sample frames");
        double startup = samples[0];
        samples.RemoveAt(0);
        samples.Sort();
        Console.WriteLine("{0}, {1} frames, first {2:0} ms, median {3:0.0} ms, p95 {4:0.0} ms",
            label, samples.Count + 1, startup, samples[samples.Count / 2], samples[samples.Count * 95 / 100]);
    }

    private static void DecodeMac(string program, int codec, string directory)
    {
        var times = new List<double>();
        string name = VideoPipe.Name(codec);
        using (var file = File.OpenRead(Path.Combine(directory, "mac-" + name + ".bin")))
        using (var reader = new BinaryReader(file))
        using (var pipe = VideoPipe.Decoder(program, codec))
        {
            while (file.Position < file.Length)
            {
                int length = IPAddress.NetworkToHostOrder(reader.ReadInt32());
                Require(length > 0 && length <= 4000000, "Invalid Mac sample");
                var bytes = reader.ReadBytes(length);
                Require(bytes.Length == length, "Truncated frame");
                double start = Clock.Elapsed.TotalMilliseconds;
                using (var image = pipe.Decode(bytes, length))
                    times.Add(Clock.Elapsed.TotalMilliseconds - start);
            }
        }
        Report("Mac " + name + " decode", times);
    }

    private static void RoundTrip(string program, int codec, bool software)
    {
        var encode = new List<double>();
        var decode = new List<double>();
        using (var image = new Bitmap(1920, 1080, PixelFormat.Format32bppRgb))
        using (var encoder = VideoPipe.Encoder(program, codec, image.Size, software))
        using (var decoder = VideoPipe.Decoder(program, codec))
        {
            byte[] packet = new byte[4000000];
            for (int i = 0; i < 95; ++i)
            {
                using (var graphics = Graphics.FromImage(image))
                {
                    graphics.Clear(Color.Gray);
                    graphics.FillRectangle(Brushes.Red, i * 10, 0, 240, 120);
                    graphics.FillRectangle(Brushes.Green, 0, 1000, 300, 80);
                }
                double start = Clock.Elapsed.TotalMilliseconds;
                int length = encoder.Encode(image, packet);
                encode.Add(Clock.Elapsed.TotalMilliseconds - start);
                Require(length > 4 && BitConverter.ToInt32(packet, 0) == 0x01000000, "Missing Annex B header");
                start = Clock.Elapsed.TotalMilliseconds;
                using (var decoded = decoder.Decode(packet, length))
                {
                    decode.Add(Clock.Elapsed.TotalMilliseconds - start);
                    Require(decoded.Size == image.Size, "Incorrect dimensions");
                    var marker = decoded.GetPixel(i * 10 + 235, 60);
                    Require(marker.R > 175 && marker.G < 80 && marker.B < 80,
                        "Wrong color, orientation or frame number at " + i);
                }
            }
            Report(encoder.Backend + " encode", encode);
            Report(VideoPipe.Name(codec) + " " + decoder.Backend + " decode", decode);
        }
    }

    private static int Main(string[] args)
    {
        try
        {
            Handshake(args[0]);
            for (int codec = 1; codec <= 2; codec++)
            {
                if (args.Length > 2) DecodeMac(args[0], codec, args[2]);
                RoundTrip(args[0], codec, Boolean.Parse(args[1]));
            }
            return 0;
        }
        catch (Exception ex) { Console.Error.WriteLine(ex); return 1; }
    }
}
