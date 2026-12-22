using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Linq;
using System.Windows.Forms;

namespace OneKeyboardOneMouse
{
    internal sealed class DisplayCanvas : Control
    {
        private readonly LayoutDocument document;
        private float scale = 1;
        private PointF origin;
        private Point dragStart;
        private Rectangle original;
        private string dragging;

        public string SelectedName { get; set; }
        public event Action<string> SelectDisplay;
        public event Action DisplayMoved;

        public DisplayCanvas(LayoutDocument document)
        {
            this.document = document;
            SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer, true);
            BackColor = Color.FromArgb(236, 241, 247);
            TabStop = false;
            AccessibleName = "Display arrangement. Use the position fields to arrange displays with the keyboard.";
        }

        public void Fit()
        {
            Rectangle extent = Rectangle.Empty;
            foreach (Rectangle display in document.Displays.Values)
                extent = extent.IsEmpty ? display : Rectangle.Union(extent, display);
            if (extent.IsEmpty || Width < 2 || Height < 2) return;
            scale = Math.Max(0.0001f, Math.Min(0.80f, Math.Min((Width - 68f) / extent.Width, (Height - 68f) / extent.Height)));
            origin = new PointF((Width - extent.Width * scale) / 2 - extent.X * scale,
                (Height - extent.Height * scale) / 2 - extent.Y * scale);
            Invalidate();
        }

        protected override void OnResize(EventArgs e)
        {
            base.OnResize(e);
            Fit();
        }

        private Rectangle View(Rectangle rect)
        {
            return new Rectangle((int)Math.Round(origin.X + rect.X * scale), (int)Math.Round(origin.Y + rect.Y * scale),
                Math.Max(2, (int)Math.Round(rect.Width * scale)), Math.Max(2, (int)Math.Round(rect.Height * scale)));
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            base.OnPaint(e);
            var graphics = e.Graphics;
            graphics.SmoothingMode = SmoothingMode.AntiAlias;
            using (var dots = new SolidBrush(Color.FromArgb(200, 211, 225)))
            {
                for (int x = 12; x < Width; x += 18)
                    for (int y = 12; y < Height; y += 18)
                        graphics.FillEllipse(dots, x, y, 2, 2);
            }
            foreach (var display in document.Displays)
                if (display.Key != SelectedName) DrawDisplay(graphics, display.Key, display.Value, false);
            Rectangle selected;
            if (SelectedName != null && document.Displays.TryGetValue(SelectedName, out selected))
                DrawDisplay(graphics, SelectedName, selected, true);
        }

        private void DrawDisplay(Graphics graphics, string name, Rectangle rect, bool selected)
        {
            Rectangle view = View(rect);
            bool overlap = false;
            foreach (var display in document.Displays)
                if (display.Key != name && rect.IntersectsWith(display.Value)) overlap = true;

            Color border = overlap ? Color.FromArgb(190, 50, 70) : selected ? Color.FromArgb(39, 106, 225) : Color.FromArgb(99, 124, 158);
            Color fill = overlap ? Color.FromArgb(255, 232, 234) : selected ? Color.FromArgb(222, 236, 255) : Color.FromArgb(249, 252, 255);
            if (view.Width < 9 || view.Height < 9)
            {
                using (var brush = new SolidBrush(border)) graphics.FillRectangle(brush, view);
                return;
            }

            using (var outline = RoundRect(view, Math.Min(10, Math.Min(view.Width, view.Height) / 3)))
            using (var brush = new SolidBrush(fill))
            using (var pen = new Pen(border, selected ? 2.5f : 1.3f) { Alignment = PenAlignment.Inset })
            {
                graphics.FillPath(brush, outline);
                graphics.DrawPath(pen, outline);
            }

            if (view.Width < 52 || view.Height < 34) return;
            string label = document.LabelOf(name);
            var text = Rectangle.Inflate(view, -10, -4);
            var flags = TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis |
                TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix;
            Color heading = Color.FromArgb(21, 43, 77);
            using (var title = new Font("Segoe UI Semibold", 12f))
            using (var detail = new Font("Segoe UI", 9f))
            {
                if (view.Height < 69)
                {
                    TextRenderer.DrawText(graphics, label, title, text, heading, flags);
                    return;
                }
                int middle = view.Y + view.Height / 2;
                int offset = document.Managed ? 10 : 0;
                TextRenderer.DrawText(graphics, label, title, new Rectangle(text.X, middle - 24 - offset, text.Width, 27), heading, flags);
                TextRenderer.DrawText(graphics, rect.Width + " × " + rect.Height, detail,
                    new Rectangle(text.X, middle + 1 - offset, text.Width, 21), Color.FromArgb(64, 86, 116), flags);
                if (document.Managed)
                {
                    string desktop = document.SourceOf(name);
                    bool mirrored = document.Mirrors(name).Any();
                    string caption = (mirrored ? "Mirror · " : "") + document.DesktopLabel(name, desktop);
                    TextRenderer.DrawText(graphics, caption, detail,
                        new Rectangle(text.X, middle + 12, text.Width, 22),
                        mirrored ? Color.FromArgb(0, 109, 106) :
                            desktop == name ? Color.FromArgb(64,86,116) : Color.FromArgb(15,83,184), flags);
                }
                else if (name == "brick" && view.Height > 105)
                    TextRenderer.DrawText(graphics, "This PC", detail, new Rectangle(text.X, view.Bottom - 30, text.Width, 24), heading, flags);
            }
        }

        private static GraphicsPath RoundRect(Rectangle rect, int radius)
        {
            int diameter = radius * 2;
            var path = new GraphicsPath();
            path.AddArc(rect.Left, rect.Top, diameter, diameter, 180, 90);
            path.AddArc(rect.Right - diameter, rect.Top, diameter, diameter, 270, 90);
            path.AddArc(rect.Right - diameter, rect.Bottom - diameter, diameter, diameter, 0, 90);
            path.AddArc(rect.Left, rect.Bottom - diameter, diameter, diameter, 90, 90);
            path.CloseFigure();
            return path;
        }

        protected override void OnMouseDown(MouseEventArgs e)
        {
            base.OnMouseDown(e);
            if (e.Button != MouseButtons.Left) return;
            string hit = Hit(e.Location);
            if (hit == null) return;
            dragging = hit;
            dragStart = e.Location;
            original = document.Displays[hit];
            Capture = true;
            Cursor = Cursors.SizeAll;
            if (SelectDisplay != null) SelectDisplay(hit);
        }

        protected override void OnMouseMove(MouseEventArgs e)
        {
            base.OnMouseMove(e);
            if (dragging == null)
            {
                Cursor = Hit(e.Location) != null ? Cursors.SizeAll : Cursors.Default;
                return;
            }
            if (Math.Abs(e.X - dragStart.X) + Math.Abs(e.Y - dragStart.Y) < 2 && document.Displays[dragging] == original) return;
            int x = original.X + (int)Math.Round((e.X - dragStart.X) / scale);
            int y = original.Y + (int)Math.Round((e.Y - dragStart.Y) / scale);
            if ((ModifierKeys & Keys.Shift) == 0)
            {
                int tolerance = Math.Min(120, (int)(8 / scale));
                int closestX = tolerance + 1, closestY = tolerance + 1;
                int snappedX = x, snappedY = y;
                foreach (var display in document.Displays)
                {
                    if (display.Key == dragging) continue;
                    Rectangle r = display.Value;
                    Snap(x, r.Left, ref snappedX, ref closestX);
                    Snap(x, r.Right, ref snappedX, ref closestX);
                    Snap(x, r.Left - original.Width, ref snappedX, ref closestX);
                    Snap(x, r.Right - original.Width, ref snappedX, ref closestX);
                    Snap(y, r.Top, ref snappedY, ref closestY);
                    Snap(y, r.Bottom, ref snappedY, ref closestY);
                    Snap(y, r.Top - original.Height, ref snappedY, ref closestY);
                    Snap(y, r.Bottom - original.Height, ref snappedY, ref closestY);
                }
                x = snappedX;
                y = snappedY;
            }
            var next = new Rectangle(Math.Max(-1000000, Math.Min(1000000, x)), Math.Max(-1000000, Math.Min(1000000, y)), original.Width, original.Height);
            if (next == document.Displays[dragging]) return;
            document.Displays[dragging] = next;
            Invalidate();
            if (DisplayMoved != null) DisplayMoved();
        }

        protected override void OnMouseUp(MouseEventArgs e)
        {
            base.OnMouseUp(e);
            if (e.Button != MouseButtons.Left) return;
            dragging = null;
            Capture = false;
        }

        protected override void OnMouseCaptureChanged(EventArgs e)
        {
            base.OnMouseCaptureChanged(e);
            if (!Capture) dragging = null;
        }

        private string Hit(Point point)
        {
            Rectangle rect;
            if (SelectedName != null && document.Displays.TryGetValue(SelectedName, out rect) && View(rect).Contains(point)) return SelectedName;
            foreach (var display in document.Displays)
                if (View(display.Value).Contains(point)) return display.Key;
            return null;
        }

        private static void Snap(int coordinate, int candidate, ref int value, ref int best)
        {
            int distance = Math.Abs(candidate - coordinate);
            if (distance < best) { value = candidate; best = distance; }
        }
    }
}
