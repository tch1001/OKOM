using System;
using System.Collections.Generic;
using System.Drawing;
using System.Linq;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Automation;
using System.Windows.Forms;

// Windows 11 taskbar buttons are XAML controls. Their positions change on
// center-aligned taskbars when new apps open. Never infer them from icons.
internal sealed class TaskbarTargets
{
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string name, string title);

    private readonly Rectangle display;
    private volatile Dictionary<string, object> latest;
    private int running;
    private DateTime sampled;
    internal TaskbarTargets(Rectangle display) { this.display = display; Refresh(); }

    internal object Current
    {
        get
        {
            if ((DateTime.UtcNow - sampled).TotalSeconds > 3) return null;
            return latest;
        }
    }

    internal void Refresh()
    {
        if (Interlocked.Exchange(ref running, 1) != 0) return;
        // UI Automation may block on Explorer. Keep it off both the input
        // hook and the presentation thread, including during Explorer restarts.
        Task.Run(delegate {
            try { latest = Read(display); sampled = DateTime.UtcNow; }
            catch (Exception) { latest = null; }
            finally { Interlocked.Exchange(ref running, 0); }
        });
    }

    internal static Dictionary<string, object> Read(Rectangle display)
    {
        var result = new Dictionary<string, object>();
        var filter = new OrCondition(new[] { "StartButton", "SearchButton", "TaskViewButton" }
            .Select(id => (Condition)new PropertyCondition(AutomationElement.AutomationIdProperty, id)).ToArray());
        foreach (string name in new[] { "Shell_TrayWnd", "Shell_SecondaryTrayWnd" })
        {
            IntPtr bar = IntPtr.Zero;
            while ((bar = FindWindowEx(IntPtr.Zero, bar, name, null)) != IntPtr.Zero)
            {
                var element = AutomationElement.FromHandle(bar);
                foreach (AutomationElement button in element.FindAll(TreeScope.Descendants, filter))
                {
                    if (button.Current.IsOffscreen) continue;
                    var bounds = button.Current.BoundingRectangle;
                    if (bounds.IsEmpty) continue;
                    var area = Rectangle.Intersect(display, Rectangle.FromLTRB((int)bounds.Left, (int)bounds.Top,
                        (int)bounds.Right, (int)bounds.Bottom));
                    if (area.Width < 1 || area.Height < 1) continue;
                    string id = button.Current.AutomationId;
                    string key = id == "StartButton" ? "start" : id == "SearchButton" ? "search" : "tasks";
                    result[key] = new { x = area.X, y = area.Y, width = area.Width, height = area.Height };
                }
            }
        }
        return result;
    }
}

// Keep Start and Search on the desktop being transmitted. Windows shell
// flyouts can draw above a normal topmost window on the physical monitor.
internal sealed class ProjectedApps : Form
{
    private sealed class Entry
    {
        internal string Name;
        internal string Id;
        public override string ToString() { return Name; }
    }

    private readonly TextBox search = new TextBox { BorderStyle = BorderStyle.None, Dock = DockStyle.Fill };
    private readonly ListBox results = new ListBox {
        BorderStyle = BorderStyle.None, Dock = DockStyle.Fill, IntegralHeight = false,
        DrawMode = DrawMode.OwnerDrawFixed, TabStop = false
    };
    private readonly Label heading = new Label { Dock = DockStyle.Top, Text = "Apps", Height = 38 };
    private List<Entry> apps;
    private bool loading;

    internal ProjectedApps(Rectangle display)
    {
        FormBorderStyle = FormBorderStyle.None;
        ShowInTaskbar = false;
        StartPosition = FormStartPosition.Manual;
        KeyPreview = true;
        Text = "OKOM Apps";
        var work = Screen.FromRectangle(display).WorkingArea;
        int width = Math.Min(484, Math.Max(1, work.Width - 32));
        int height = Math.Min(578, Math.Max(1, work.Height - 32));
        Bounds = new Rectangle(work.Left + (work.Width - width) / 2, work.Bottom - height - 12, width, height);
        Padding = new Padding(22, 19, 22, 16);
        BackColor = Color.FromArgb(26, 30, 39);
        ForeColor = Color.WhiteSmoke;
        Font = new Font("Segoe UI", 11);
        heading.Font = new Font("Segoe UI Semibold", 14);
        var field = new Panel { Dock = DockStyle.Top, Height = 41, BackColor = Color.FromArgb(50, 57, 71),
            Padding = new Padding(12, 9, 12, 7) };
        search.BackColor = field.BackColor;
        search.ForeColor = Color.White;
        field.Controls.Add(search);
        results.BackColor = BackColor;
        results.ForeColor = ForeColor;
        results.ItemHeight = 35;
        results.DrawItem += delegate(object sender, DrawItemEventArgs e) {
            if (e.Index < 0 || e.Index >= results.Items.Count) return;
            bool selected = (e.State & DrawItemState.Selected) != 0;
            using (var brush = new SolidBrush(selected ? Color.FromArgb(48, 84, 120) : BackColor))
                e.Graphics.FillRectangle(brush, e.Bounds);
            TextRenderer.DrawText(e.Graphics, results.Items[e.Index].ToString(), Font,
                Rectangle.Inflate(e.Bounds, -10, 0), ForeColor,
                TextFormatFlags.Left | TextFormatFlags.VerticalCenter | TextFormatFlags.NoPrefix | TextFormatFlags.EndEllipsis);
        };
        Controls.Add(results);
        Controls.Add(new Panel { Dock = DockStyle.Top, Height = 12 });
        Controls.Add(field);
        Controls.Add(heading);
        Controls.Add(new Label { Dock = DockStyle.Bottom, Height = 25, ForeColor = Color.LightSteelBlue,
            TextAlign = ContentAlignment.BottomLeft, Text = "Type to search     Enter to open     Esc to close" });
        search.TextChanged += delegate { Filter(); };
        results.MouseClick += delegate(object sender, MouseEventArgs e) {
            if (e.Button == MouseButtons.Left && results.IndexFromPoint(e.Location) >= 0) Launch();
        };
        Deactivate += delegate { Hide(); };
    }

    internal void Open()
    {
        search.Clear();
        Show();
        if (apps != null) { Filter(); return; }
        if (loading) return;
        loading = true;
        heading.Text = "Loading apps…";
        var worker = new Thread(delegate() {
            var found = new List<Entry>();
            try
            {
                dynamic shell = Activator.CreateInstance(Type.GetTypeFromProgID("Shell.Application"));
                foreach (dynamic item in shell.NameSpace("shell:AppsFolder").Items())
                {
                    string name = item.Name, id = item.Path;
                    if (!String.IsNullOrWhiteSpace(name) && !String.IsNullOrEmpty(id))
                        found.Add(new Entry { Name = name, Id = id });
                }
            }
            catch (Exception error) { System.Diagnostics.Trace.WriteLine(error.Message); }
            try { BeginInvoke((Action)delegate {
                loading = false;
                apps = found.OrderBy(a => a.Name, StringComparer.CurrentCultureIgnoreCase).ToList();
                Filter();
            }); } catch (InvalidOperationException) {}
        });
        worker.IsBackground = true;
        worker.SetApartmentState(ApartmentState.STA);
        worker.Start();
    }

    internal void FocusSearch() { search.Focus(); }

    private void Filter()
    {
        if (apps == null) return;
        string query = search.Text.Trim();
        results.BeginUpdate();
        results.Items.Clear();
        foreach (Entry app in apps)
            if (app.Name.IndexOf(query, StringComparison.CurrentCultureIgnoreCase) >= 0) results.Items.Add(app);
        heading.Text = apps.Count == 0 ? "Apps unavailable" : results.Items.Count == 0 ? "No matching apps" : "Apps";
        if (results.Items.Count > 0) results.SelectedIndex = 0;
        results.EndUpdate();
    }

    private void Launch()
    {
        var selected = results.SelectedItem as Entry;
        if (selected == null) return;
        // Resolve only the chosen item from the installed-app catalog.
        try
        {
            dynamic shell = Activator.CreateInstance(Type.GetTypeFromProgID("Shell.Application"));
            dynamic item = shell.NameSpace("shell:AppsFolder").ParseName(selected.Id);
            if (item == null) { heading.Text = "App unavailable"; return; }
            Hide();
            item.InvokeVerb();
        }
        catch (Exception error) { System.Diagnostics.Trace.WriteLine(error.Message); heading.Text = "Could not open app"; }
    }

    protected override bool ProcessCmdKey(ref Message message, Keys key)
    {
        if (key == Keys.Escape) { Hide(); return true; }
        if (key == Keys.Enter) { Launch(); return true; }
        if (key == Keys.Up || key == Keys.Down)
        {
            int count = results.Items.Count;
            if (count != 0) results.SelectedIndex = (results.SelectedIndex + (key == Keys.Up ? count - 1 : 1)) % count;
            return true;
        }
        return base.ProcessCmdKey(ref message, key);
    }
}
