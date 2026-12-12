using System;
using System.Collections.Generic;
using System.Drawing;
using System.IO;
using System.Linq;
using System.Text.RegularExpressions;
using System.Threading;
using System.Web.Script.Serialization;
using System.Windows.Forms;

namespace OneKeyboardOneMouse
{
    internal sealed class LayoutEditor : Form
    {
        private static readonly Color Background = Color.FromArgb(244, 247, 251);
        private static readonly Color Surface = Color.White;
        private static readonly Color Ink = Color.FromArgb(22, 41, 67);
        private static readonly Color Secondary = Color.FromArgb(66, 90, 123);
        private static readonly Color Accent = Color.FromArgb(27, 85, 187);
        private const string ReloadEvent = @"Local\OneKeyboardOneMouse.ReloadLayout";

        private readonly LayoutDocument document;
        private readonly DisplayCanvas canvas;
        private readonly ComboBox displayPicker = Picker("Selected display");
        private readonly ComboBox from = Picker("Source key");
        private readonly ComboBox to = Picker("Destination key");
        private readonly NumericUpDown x = Coordinate("X position", -1000000, 1000000);
        private readonly NumericUpDown y = Coordinate("Y position", -1000000, 1000000);
        private readonly NumericUpDown width = Coordinate("Width", 1, 32768);
        private readonly NumericUpDown height = Coordinate("Height", 1, 32768);
        private readonly ListView keys = new ListView();
        private readonly Label status = Caption("", 9f);
        private readonly Label keyHelp = Caption("Select a display to edit its mappings.", 9f);
        private readonly Button save = ActionButton("Save and apply", true);
        private readonly Button removeDisplay = ActionButton("Remove display");
        private readonly Button removeMapping = ActionButton("Remove");
        private readonly Button setMapping = ActionButton("Set mapping");
        private readonly ComboBox windowsDisplay = Picker("Windows swap display");
        private readonly ComboBox macDisplay = Picker("Mac swap display");
        private readonly Button swap = ActionButton("Swap displays");
        private readonly ListBox priority = new ListBox { Dock = DockStyle.Fill, AccessibleName = "Controller priority" };
        private readonly Label swapStatus = Caption("", 9f);
        private readonly Dictionary<int, KeyOption> choices = new Dictionary<int, KeyOption>();

        private string selected;
        private bool updating;
        private bool dirty;

        [STAThread]
        private static void Main(string[] args)
        {
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            try
            {
                if (args.Length != 1) throw new ArgumentException("Open the layout editor from the One Keyboard One Mouse tray menu.");
                Application.Run(new LayoutEditor(new LayoutDocument(args[0])));
            }
            catch (Exception error)
            {
                MessageBox.Show(error.Message, "One Keyboard One Mouse", MessageBoxButtons.OK, MessageBoxIcon.Error);
            }
        }

        internal LayoutEditor(LayoutDocument document)
        {
            this.document = document;
            Text = "One Keyboard One Mouse | Layout and keys";
            Font = new Font("Segoe UI", 10f);
            BackColor = Background;
            ForeColor = Ink;
            ClientSize = new Size(1120, 733);
            MinimumSize = new Size(880, 690);
            StartPosition = FormStartPosition.CenterScreen;
            AutoScaleMode = AutoScaleMode.Dpi;
            KeyPreview = true;

            canvas = new DisplayCanvas(document) { Dock = DockStyle.Fill, Margin = new Padding(0, 9, 0, 0) };
            Controls.Add(BuildWindow());
            ConfigureKeyOptions();
            RefreshDisplays(document.Displays.ContainsKey("brick") ? "brick" : document.Displays.Keys.FirstOrDefault());
            RefreshStatus();
            if (document.Managed)
            {
                RefreshManaged();
                var refresh = new System.Windows.Forms.Timer { Interval = 1000 };
                refresh.Tick += delegate { RefreshManaged(); };
                refresh.Start();
                FormClosed += delegate { refresh.Dispose(); };
            }
            Shown += delegate { canvas.Fit(); };
            FormClosing += ConfirmClose;
        }

        private Control BuildWindow()
        {
            var shell = Table(1, 3);
            shell.Padding = new Padding(24, 14, 24, 14);
            shell.RowStyles.Add(new RowStyle(SizeType.Absolute, 76));
            shell.RowStyles.Add(new RowStyle(SizeType.Percent, 100));
            shell.RowStyles.Add(new RowStyle(SizeType.Absolute, 52));

            var header = Table(1, 2);
            header.RowStyles.Add(new RowStyle(SizeType.Absolute, 43));
            header.RowStyles.Add(new RowStyle(SizeType.Percent, 100));
            header.Controls.Add(Heading("Layout and key mappings", 22f), 0, 0);
            header.Controls.Add(Caption("Arrange your computers and choose how special keys behave on each one.", 10f), 0, 1);
            shell.Controls.Add(header, 0, 0);

            var body = Table(2, 1);
            body.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100));
            body.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, 346));
            body.Controls.Add(BuildDiagram(), 0, 0);
            body.Controls.Add(BuildSidebar(), 1, 0);
            shell.Controls.Add(body, 0, 1);

            var footer = Table(2, 1);
            footer.Margin = new Padding(0, 9, 0, 0);
            footer.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100));
            footer.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            status.Margin = new Padding(5, 0, 12, 0);
            footer.Controls.Add(status, 0, 0);
            var actions = Row();
            actions.Anchor = AnchorStyles.Right;
            var close = ActionButton("Close");
            close.Click += delegate { Close(); };
            save.Click += delegate { Save(); };
            actions.Controls.Add(close);
            actions.Controls.Add(save);
            footer.Controls.Add(actions, 1, 0);
            shell.Controls.Add(footer, 0, 2);
            return shell;
        }

        private Control BuildDiagram()
        {
            var card = Table(1, 3);
            card.BackColor = Surface;
            card.Padding = new Padding(16);
            card.Margin = new Padding(0, 0, 12, 0);
            card.RowStyles.Add(new RowStyle(SizeType.Absolute, 38));
            card.RowStyles.Add(new RowStyle(SizeType.Percent, 100));
            card.RowStyles.Add(new RowStyle(SizeType.Absolute, 31));
            var heading = Table(2, 1);
            heading.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100));
            heading.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            heading.Controls.Add(Heading("Display arrangement", 13f), 0, 0);
            var fit = ActionButton("Fit view");
            fit.Click += delegate { canvas.Fit(); };
            heading.Controls.Add(fit, 1, 0);
            card.Controls.Add(heading, 0, 0);
            card.Controls.Add(canvas, 0, 1);
            card.Controls.Add(Caption("Drag a display to move it. Hold Shift to turn off edge snapping.", 9f), 0, 2);
            canvas.SelectDisplay += SelectDisplay;
            canvas.DisplayMoved += delegate { RefreshBounds(); Changed(); };
            return card;
        }

        private Control BuildSidebar()
        {
            var scroll = new Panel { Dock = DockStyle.Fill, AutoScroll = true, BackColor = Surface };
            var sidebar = Table(1, 0);
            sidebar.Dock = DockStyle.Top;
            sidebar.AutoSize = true;
            sidebar.AutoSizeMode = AutoSizeMode.GrowAndShrink;
            sidebar.Padding = new Padding(16, 10, 16, 14);
            scroll.Controls.Add(sidebar);

            if (document.Managed) AddManagedControls(sidebar);
            AddRow(sidebar, Heading("Display settings", 13f), 31);
            AddRow(sidebar, displayPicker, 36);
            displayPicker.SelectedIndexChanged += delegate
            {
                if (!updating) SelectDisplay(displayPicker.SelectedItem as string);
            };
            var geometry = Table(2, 2);
            geometry.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 50));
            geometry.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 50));
            geometry.RowStyles.Add(new RowStyle(SizeType.Percent, 50));
            geometry.RowStyles.Add(new RowStyle(SizeType.Percent, 50));
            geometry.Controls.Add(Field("X position", x), 0, 0);
            geometry.Controls.Add(Field("Y position", y), 1, 0);
            geometry.Controls.Add(Field("Width", width), 0, 1);
            geometry.Controls.Add(Field("Height", height), 1, 1);
            AddRow(sidebar, geometry, 104);
            foreach (NumericUpDown field in new[] { x, y, width, height }) field.ValueChanged += BoundsChanged;
            var displayActions = Row();
            var add = ActionButton("Add display");
            add.Click += delegate { AddDisplay(); };
            removeDisplay.Click += delegate { RemoveDisplay(); };
            displayActions.Controls.Add(add);
            displayActions.Controls.Add(removeDisplay);
            AddRow(sidebar, displayActions, 41);
            AddRow(sidebar, new Panel { BackColor = Background, Dock = DockStyle.Fill }, 2);

            AddRow(sidebar, Heading("Key mappings", 13f), 36);
            AddRow(sidebar, keyHelp, 28);
            keys.View = View.Details;
            keys.Dock = DockStyle.Fill;
            keys.FullRowSelect = true;
            keys.HideSelection = false;
            keys.MultiSelect = false;
            keys.ForeColor = Ink;
            keys.BorderStyle = BorderStyle.FixedSingle;
            keys.HeaderStyle = ColumnHeaderStyle.Nonclickable;
            keys.AccessibleName = "Key mappings for the selected computer";
            keys.Columns.Add("From", 140);
            keys.Columns.Add("To", 140);
            keys.Resize += delegate
            {
                int size = Math.Max(40, (keys.ClientSize.Width - 18) / 2);
                keys.Columns[0].Width = size;
                keys.Columns[1].Width = size;
            };
            keys.SelectedIndexChanged += MappingSelected;
            AddRow(sidebar, keys, 132);

            var keyFields = Table(2, 1);
            keyFields.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 50));
            keyFields.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 50));
            keyFields.Controls.Add(Field("From key", from), 0, 0);
            keyFields.Controls.Add(Field("To key", to), 1, 0);
            AddRow(sidebar, keyFields, 54);
            var mappingActions = Row();
            mappingActions.Controls.Add(setMapping);
            mappingActions.Controls.Add(removeMapping);
            setMapping.Click += delegate { SetMapping(); };
            removeMapping.Click += delegate { RemoveMapping(); };
            from.SelectedIndexChanged += delegate { RefreshMappingButtons(); };
            to.SelectedIndexChanged += delegate { RefreshMappingButtons(); };
            AddRow(sidebar, mappingActions, 38);
            return scroll;
        }

        private void AddManagedControls(TableLayoutPanel sidebar)
        {
            AddRow(sidebar, Heading("Display swap", 13f), 32);
            AddRow(sidebar, Field("Windows display", windowsDisplay), 54);
            AddRow(sidebar, Field("Mac display", macDisplay), 54);
            var swapActions = Row();
            swapActions.Controls.Add(swap);
            swap.Click += delegate { ToggleSwap(); };
            AddRow(sidebar, swapActions, 38);
            AddRow(sidebar, swapStatus, 34);
            AddRow(sidebar, Heading("Controller priority", 13f), 32);
            AddRow(sidebar, priority, 76);
            var order = Row();
            foreach (var choice in new[] { new { Text = "Move up", Step = -1 }, new { Text = "Move down", Step = 1 } })
            {
                var move = ActionButton(choice.Text);
                int step = choice.Step;
                move.Click += delegate
                {
                    int i = priority.SelectedIndex, next = i + step;
                    if (i < 0 || next < 0 || next >= document.Priority.Count) return;
                    string name = document.Priority[i];
                    document.Priority.RemoveAt(i);
                    document.Priority.Insert(next, name);
                    DrawPriority(name);
                    Changed();
                };
                order.Controls.Add(move);
            }
            AddRow(sidebar, order, 40);
            DrawPriority(null);
        }

        private bool SwapEnabled
        {
            get
            {
                object enabled;
                return document.Swap != null
                    && (!document.Swap.TryGetValue("enabled", out enabled) || !Object.Equals(enabled, false));
            }
        }

        private void RefreshManaged()
        {
            try { document.RefreshSnapshot(); }
            catch (System.IO.IOException) { return; }
            if (!dirty && document.ReloadChanges()) RefreshDisplays(selected);
            FillDisplays(windowsDisplay, "windows");
            FillDisplays(macDisplay, "mac");
            swap.Text = SwapEnabled ? "Stop swap" : "Swap displays";
            swap.Enabled = SwapEnabled || (windowsDisplay.SelectedItem != null && macDisplay.SelectedItem != null);
            windowsDisplay.Enabled = macDisplay.Enabled = !SwapEnabled;
            string main = document.Snapshot["leader"] as string;
            swapStatus.Text = SwapEnabled
                ? (Object.Equals(document.Snapshot["swap_active"], true) ? "Swap running" : "Waiting for both displays")
                : (main == null ? "No controller available" : "Main device · " + main);
        }

        private void DrawPriority(string selectedName)
        {
            foreach (string name in document.Displays.Keys)
                if (!document.Priority.Contains(name)) document.Priority.Add(name);
            document.Priority.RemoveAll(name => !document.Displays.ContainsKey(name));
            priority.Items.Clear();
            priority.Items.AddRange(document.Priority.Cast<object>().ToArray());
            if (selectedName != null) priority.SelectedItem = selectedName;
        }

        private sealed class MonitorChoice
        {
            public string Device, Id, Label;
            public override string ToString() { return Device + " · " + Label; }
        }

        private void FillDisplays(ComboBox picker, string platform)
        {
            var current = picker.SelectedItem as MonitorChoice;
            string name = current != null ? current.Device : null;
            string id = current != null ? current.Id : null;
            if ((SwapEnabled || current == null) && document.Swap != null)
            {
                name = document.Swap[platform] as string;
                id = document.Swap[platform + "_display"] as string;
            }
            var options = new List<MonitorChoice>();
            foreach (var entry in (Dictionary<string, object>)document.Snapshot["devices"])
            {
                if (!document.Displays.ContainsKey(entry.Key)) continue;
                var device = (Dictionary<string, object>)entry.Value;
                if (!Object.Equals(device["platform"], platform)) continue;
                foreach (Dictionary<string, object> display in (object[])device["displays"])
                    options.Add(new MonitorChoice { Device = entry.Key, Id = (string)display["id"], Label = (string)display["label"] });
            }
            var previous = picker.Items.Cast<MonitorChoice>();
            if (!previous.Select(choice => choice.Device + "\n" + choice.Id).SequenceEqual(options.Select(choice => choice.Device + "\n" + choice.Id)))
            {
                picker.Items.Clear();
                picker.Items.AddRange(options.Cast<object>().ToArray());
            }
            var selectedDisplay = picker.Items.Cast<MonitorChoice>().FirstOrDefault(choice => choice.Device == name && choice.Id == id);
            if (selectedDisplay != null) picker.SelectedItem = selectedDisplay;
            else if (picker.Items.Count > 0) picker.SelectedIndex = 0;
        }

        private void ToggleSwap()
        {
            var previous = document.Swap;
            if (SwapEnabled)
            {
                document.Swap = new Dictionary<string, object>(previous);
                document.Swap["enabled"] = false;
            }
            else
            {
                var w = windowsDisplay.SelectedItem as MonitorChoice;
                var m = macDisplay.SelectedItem as MonitorChoice;
                if (w == null || m == null) return;
                document.Swap = new Dictionary<string, object> {
                    { "windows", w.Device }, { "windows_display", w.Id },
                    { "mac", m.Device }, { "mac_display", m.Id }, { "enabled", true },
                };
            }
            if (!SaveLayout()) document.Swap = previous;
            RefreshManaged();
        }

        private void RefreshDisplays(string desired)
        {
            if (document.Managed) DrawPriority(priority.SelectedItem as string);
            updating = true;
            displayPicker.Items.Clear();
            displayPicker.Items.AddRange(document.Displays.Keys.Cast<object>().ToArray());
            updating = false;
            SelectDisplay(desired);
            canvas.Fit();
        }

        private void SelectDisplay(string name)
        {
            if (name != null && !document.Displays.ContainsKey(name)) name = document.Displays.Keys.FirstOrDefault();
            selected = name;
            updating = true;
            displayPicker.SelectedItem = name;
            updating = false;
            canvas.SelectedName = name;
            canvas.Invalidate();
            removeDisplay.Enabled = name != null && name != document.Home;
            keyHelp.Text = name == null ? "Select a display to edit its mappings." : "Applied when controlling " + name + ".";
            RefreshBounds();
            RefreshMappings(null);
        }

        private void RefreshBounds()
        {
            updating = true;
            Rectangle rect = selected == null ? new Rectangle(0, 0, 1, 1) : document.Displays[selected];
            SetValue(x, rect.X); SetValue(y, rect.Y); SetValue(width, rect.Width); SetValue(height, rect.Height);
            foreach (NumericUpDown field in new[] { x, y, width, height }) field.Enabled = selected != null;
            updating = false;
        }

        private void BoundsChanged(object sender, EventArgs e)
        {
            if (updating || selected == null) return;
            var rect = new Rectangle((int)x.Value, (int)y.Value, (int)width.Value, (int)height.Value);
            if (rect == document.Displays[selected]) return;
            document.Displays[selected] = rect;
            canvas.Invalidate();
            Changed();
        }

        private void AddDisplay()
        {
            using (var dialog = new Form { Text = "Add display", StartPosition = FormStartPosition.CenterParent,
                FormBorderStyle = FormBorderStyle.FixedDialog, ShowInTaskbar = false, MaximizeBox = false,
                MinimizeBox = false, ClientSize = new Size(380, 124), Font = Font, BackColor = Surface })
            {
                var stack = Table(1, 0);
                stack.Padding = new Padding(15, 8, 15, 8);
                dialog.Controls.Add(stack);
                AddRow(stack, Caption("Device label used when pairing", 10f), 26);
                var name = Picker("Device label");
                name.DropDownStyle = ComboBoxStyle.DropDown;
                name.Items.AddRange(UnlistedPeers().Cast<object>().ToArray());
                if (name.Items.Count > 0) name.SelectedIndex = 0;
                AddRow(stack, name, 32);
                var actions = Row();
                var add = ActionButton("Add", true);
                var cancel = ActionButton("Cancel");
                cancel.DialogResult = DialogResult.Cancel;
                add.Click += delegate {
                    string label = name.Text.Trim();
                    if (!Regex.IsMatch(label, "^[A-Za-z0-9_-]+$") || document.Displays.ContainsKey(label))
                    {
                        MessageBox.Show(dialog, "Use an unused label containing letters, digits, hyphens, or underscores.", "Device label");
                        return;
                    }
                    Rectangle existing = document.Displays.Count == 0 ? new Rectangle(-1920, 0, 1920, 1080)
                        : document.Displays.Values.OrderByDescending(rect => rect.Right).First();
                    document.Displays.Add(label, new Rectangle(existing.Right, existing.Y, 1920, 1080));
                    RefreshDisplays(label);
                    Changed();
                    dialog.DialogResult = DialogResult.OK;
                };
                actions.Controls.Add(cancel);
                actions.Controls.Add(add);
                AddRow(stack, actions, 43);
                dialog.AcceptButton = add;
                dialog.CancelButton = cancel;
                dialog.ShowDialog(this);
            }
        }

        private IEnumerable<string> UnlistedPeers()
        {
            try
            {
                string state = Environment.GetEnvironmentVariable("OKOM_STATE");
                if (String.IsNullOrEmpty(state)) state = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "one-keyboard-one-mouse");
                string path = Path.Combine(state, "peers.json");
                if (File.Exists(path))
                    return new JavaScriptSerializer().Deserialize<Dictionary<string, object>>(File.ReadAllText(path)).Keys
                        .Where(name => !document.Displays.ContainsKey(name)).OrderBy(name => name).ToArray();
            }
            catch (IOException) { }
            catch (ArgumentException) { }
            return Enumerable.Empty<string>();
        }

        private void RemoveDisplay()
        {
            if (selected == null || selected == document.Home) return;
            if (document.Swap != null && (Object.Equals(document.Swap["windows"], selected)
                || Object.Equals(document.Swap["mac"], selected))) document.Swap = null;
            document.Displays.Remove(selected);
            document.Mappings.Remove(selected);
            RefreshDisplays(document.Displays.Keys.FirstOrDefault());
            Changed();
        }

        private void ConfigureKeyOptions()
        {
            AddOptions(224, "Left Ctrl", "Left Shift", "Left Alt / Option", "Left Win / Command",
                "Right Ctrl", "Right Shift", "Right Alt / Option", "Right Win / Command");
            AddOptions(40, "Enter", "Escape", "Backspace", "Tab", "Space", "Minus", "Equals", "Left bracket", "Right bracket", "Backslash");
            AddOptions(51, "Semicolon", "Apostrophe", "Grave", "Comma", "Period", "Slash", "Caps Lock");
            AddOptions(58, Enumerable.Range(1, 12).Select(n => "F" + n).ToArray());
            AddOptions(70, "Print Screen", "Scroll Lock", "Pause", "Insert", "Home", "Page Up", "Delete", "End", "Page Down",
                "Right Arrow", "Left Arrow", "Down Arrow", "Up Arrow", "Num Lock", "Keypad /", "Keypad *", "Keypad -", "Keypad +", "Keypad Enter");
            AddOptions(89, Enumerable.Range(1, 9).Concat(new[] { 0 }).Select(n => "Keypad " + n).Concat(new[] { "Keypad .", "ISO backslash" }).ToArray());
            AddOptions(104, Enumerable.Range(13, 8).Select(n => "F" + n).ToArray());
            AddOptions(127, "Volume Mute", "Volume Up", "Volume Down");
            AddOptions(4, "ABCDEFGHIJKLMNOPQRSTUVWXYZ".Select(ch => ch.ToString()).ToArray());
            AddOptions(30, "1234567890".Select(ch => ch.ToString()).ToArray());
            foreach (var key in document.Mappings.Values.SelectMany(map => map).SelectMany(pair => new[] { pair.Key, pair.Value }))
                if (!choices.ContainsKey(key)) AddOptions(key, "HID " + key);
        }

        private void AddOptions(int start, params string[] names)
        {
            for (int index = 0; index < names.Length; index++)
            {
                var option = new KeyOption(start + index, names[index]);
                choices.Add(option.Code, option);
                from.Items.Add(option);
                to.Items.Add(option);
            }
        }

        private void RefreshMappings(int? keep)
        {
            keys.BeginUpdate();
            keys.Items.Clear();
            if (selected != null)
                foreach (var pair in document.ForDisplay(selected))
                {
                    var row = new ListViewItem(new[] { choices[pair.Key].Name, choices[pair.Value].Name }) { Tag = pair.Key };
                    keys.Items.Add(row);
                    if (keep.HasValue && pair.Key == keep.Value) row.Selected = true;
                }
            keys.EndUpdate();
            if (!keep.HasValue) { from.SelectedIndex = -1; to.SelectedIndex = -1; }
            RefreshMappingButtons();
        }

        private void MappingSelected(object sender, EventArgs e)
        {
            if (selected != null && keys.SelectedItems.Count == 1)
            {
                int code = (int)keys.SelectedItems[0].Tag;
                from.SelectedItem = choices[code];
                to.SelectedItem = choices[document.ForDisplay(selected)[code]];
            }
            RefreshMappingButtons();
        }

        private void RefreshMappingButtons()
        {
            setMapping.Enabled = selected != null && from.SelectedItem is KeyOption && to.SelectedItem is KeyOption;
            removeMapping.Enabled = selected != null && keys.SelectedItems.Count == 1;
        }

        private void SetMapping()
        {
            if (!setMapping.Enabled) return;
            int source = ((KeyOption)from.SelectedItem).Code;
            int destination = ((KeyOption)to.SelectedItem).Code;
            document.ForDisplay(selected)[source] = destination;
            RefreshMappings(source);
            Changed();
        }

        private void RemoveMapping()
        {
            if (!removeMapping.Enabled) return;
            document.ForDisplay(selected).Remove((int)keys.SelectedItems[0].Tag);
            RefreshMappings(null);
            Changed();
        }

        private void Changed() { dirty = true; RefreshStatus(); }

        private void RefreshStatus()
        {
            string error = document.Validate();
            status.Text = error ?? (dirty ? "Unsaved changes" : "The running controller picks up saved changes automatically.");
            status.ForeColor = error == null ? Secondary : Color.FromArgb(171, 36, 58);
            save.Enabled = dirty && error == null;
        }

        private void Save() { SaveLayout(); }

        private bool SaveLayout()
        {
            try { document.Save(); }
            catch (Exception error) { MessageBox.Show(this, error.Message, "Layout could not be saved", MessageBoxButtons.OK, MessageBoxIcon.Error); return false; }
            dirty = false;
            RefreshStatus();
            bool requested = false;
            try
            {
                if (document.IsControllerLayout)
                    using (var reload = EventWaitHandle.OpenExisting(ReloadEvent)) requested = reload.Set();
            }
            catch (WaitHandleCannotBeOpenedException) { }
            catch (UnauthorizedAccessException) { }
            status.Text = requested ? "Saved. The controller can apply these changes without reconnecting." : "Saved.";
            return true;
        }

        private void ConfirmClose(object sender, FormClosingEventArgs e)
        {
            if (dirty && e.CloseReason == CloseReason.UserClosing)
                e.Cancel = MessageBox.Show(this, "Close and discard the unsaved layout changes?", "Unsaved changes",
                    MessageBoxButtons.YesNo, MessageBoxIcon.Question, MessageBoxDefaultButton.Button2) != DialogResult.Yes;
        }

        protected override bool ProcessCmdKey(ref Message msg, Keys keyData)
        {
            if (keyData == (Keys.Control | Keys.S) && save.Enabled) { Save(); return true; }
            return base.ProcessCmdKey(ref msg, keyData);
        }

        private static void SetValue(NumericUpDown field, int value) { field.Value = Math.Min(field.Maximum, Math.Max(field.Minimum, value)); }

        private static NumericUpDown Coordinate(string name, int min, int max)
        {
            return new NumericUpDown { Minimum = min, Maximum = max, Dock = DockStyle.Fill,
                Margin = new Padding(0, 0, 7, 0), AccessibleName = name, ForeColor = Ink };
        }

        private static ComboBox Picker(string name)
        {
            return new ComboBox { DropDownStyle = ComboBoxStyle.DropDownList, Dock = DockStyle.Fill,
                Margin = new Padding(0, 1, 7, 0), AccessibleName = name, ForeColor = Ink, IntegralHeight = false, MaxDropDownItems = 13 };
        }

        private static TableLayoutPanel Table(int columns, int rows)
        {
            return new TableLayoutPanel { ColumnCount = columns, RowCount = rows, Dock = DockStyle.Fill, Margin = Padding.Empty };
        }

        private static void AddRow(TableLayoutPanel table, Control child, int pixels)
        {
            int row = table.RowCount++;
            table.RowStyles.Add(new RowStyle(SizeType.Absolute, pixels));
            table.Controls.Add(child, 0, row);
        }

        private static Control Field(string label, Control field)
        {
            var table = Table(1, 2);
            table.RowStyles.Add(new RowStyle(SizeType.Absolute, 21));
            table.RowStyles.Add(new RowStyle(SizeType.Percent, 100));
            table.Controls.Add(Caption(label, 9f), 0, 0);
            table.Controls.Add(field, 0, 1);
            return table;
        }

        private static Label Caption(string text, float size)
        {
            return new Label { Text = text, Font = new Font("Segoe UI", size), Dock = DockStyle.Fill,
                TextAlign = ContentAlignment.MiddleLeft, ForeColor = Secondary, Margin = Padding.Empty, AutoEllipsis = true };
        }

        private static Label Heading(string text, float size)
        {
            Label heading = Caption(text, size);
            heading.Font = new Font("Segoe UI Semibold", size);
            heading.ForeColor = Ink;
            return heading;
        }

        private static FlowLayoutPanel Row()
        {
            return new FlowLayoutPanel { AutoSize = true, Dock = DockStyle.Fill, WrapContents = false, Margin = Padding.Empty };
        }

        private static Button ActionButton(string text, bool primary = false)
        {
            var button = new Button { Text = text, FlatStyle = FlatStyle.Flat, AutoSize = true, UseVisualStyleBackColor = false,
                Padding = new Padding(10, 0, 10, 0), MinimumSize = new Size(0, 31), Margin = new Padding(0, 3, 7, 3),
                BackColor = primary ? Accent : Surface, ForeColor = primary ? Color.White : Ink };
            button.FlatAppearance.BorderColor = primary ? Accent : Color.FromArgb(177, 192, 213);
            button.FlatAppearance.MouseOverBackColor = primary ? Color.FromArgb(25, 74, 156) : Background;
            return button;
        }

        private sealed class KeyOption
        {
            public readonly int Code;
            public readonly string Name;
            public KeyOption(int code, string name) { Code = code; Name = name; }
            public override string ToString() { return Name; }
        }
    }
}
