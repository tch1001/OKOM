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
        private readonly ComboBox desktopSource = Picker("Desktop shown on this monitor");
        private readonly Label mirrorHint = Caption("", 9f);
        private readonly Button swap = ActionButton("Restore original displays");
        private readonly ComboBox physical = Picker("Physical configuration");
        private readonly ComboBox virtuals = Picker("Virtual configuration");
        private readonly Dictionary<string, string> lastVirtual = new Dictionary<string, string>();
        private Control configurations;
        private bool editingConfiguration;
        private readonly ListBox priority = new ListBox { Dock = DockStyle.Fill, AccessibleName = "Controller priority" };
        private readonly Label swapStatus = Caption("", 9f);
        private readonly Dictionary<int, KeyOption> choices = new Dictionary<int, KeyOption>();

        private string selected;
        private bool updating;
        private bool dirty;
        private Label monitorHeading;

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
            ClientSize = new Size(1120, 775);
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
                var refresh = new System.Windows.Forms.Timer { Interval = 350 };
                refresh.Tick += delegate { RefreshManaged(); };
                refresh.Start();
                FormClosed += delegate { refresh.Dispose(); };
            }
            Shown += delegate { canvas.Fit(); };
            FormClosing += ConfirmClose;
        }

        private Control BuildWindow()
        {
            var shell = Table(1, 4);
            shell.Padding = new Padding(24, 14, 24, 14);
            shell.RowStyles.Add(new RowStyle(SizeType.Absolute, 72));
            shell.RowStyles.Add(new RowStyle(SizeType.Absolute, document.Managed ? 80 : 0));
            shell.RowStyles.Add(new RowStyle(SizeType.Percent, 100));
            shell.RowStyles.Add(new RowStyle(SizeType.Absolute, 52));

            var header = Table(1, 2);
            header.RowStyles.Add(new RowStyle(SizeType.Absolute, 43));
            header.RowStyles.Add(new RowStyle(SizeType.Percent, 100));
            var title = Table(2, 1);
            title.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100));
            title.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            title.Controls.Add(Heading("Layout and key mappings", 22f), 0, 0);
            if (document.Managed) {
                var shortcuts = ActionButton("Display shortcuts…");
                shortcuts.Click += delegate { EditShortcuts(); };
                title.Controls.Add(shortcuts, 1, 0);
            }
            header.Controls.Add(title, 0, 0);
            header.Controls.Add(Caption(document.Managed
                ? "Physical configurations set monitor positions. Virtual configurations choose the desktops shown on those monitors."
                : "Drag the physical monitors into place.", 10f), 0, 1);
            shell.Controls.Add(header, 0, 0);
            if (document.Managed)
            {
                configurations = BuildConfigurations();
                shell.Controls.Add(configurations, 0, 1);
            }

            var body = Table(2, 1);
            body.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100));
            body.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, 346));
            body.Controls.Add(BuildDiagram(), 0, 0);
            body.Controls.Add(BuildSidebar(), 1, 0);
            shell.Controls.Add(body, 0, 2);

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
            shell.Controls.Add(footer, 0, 3);
            return shell;
        }

        private Control BuildConfigurations()
        {
            var bar = Table(2, 1);
            bar.BackColor = Surface;
            bar.Margin = new Padding(0, 0, 0, 10);
            bar.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 50));
            bar.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 50));
            bar.Controls.Add(ConfigurationField(true, physical), 0, 0);
            bar.Controls.Add(ConfigurationField(false, virtuals), 1, 0);
            physical.SelectionChangeCommitted += delegate {
                var chosen = physical.SelectedItem as LayoutDocument.Configuration;
                if (chosen == null || chosen == document.ActivePhysical) return;
                string recent;
                lastVirtual.TryGetValue(chosen.Id, out recent);
                var child = document.Virtuals.Where(v => v.PhysicalId == chosen.Id)
                    .OrderByDescending(v => v.Id == recent).FirstOrDefault();
                if (child != null) SelectConfiguration(child);
                else RefreshConfigurations();
            };
            virtuals.SelectionChangeCommitted += delegate {
                var chosen = virtuals.SelectedItem as LayoutDocument.Configuration;
                if (chosen != null && chosen != document.ActiveVirtual) SelectConfiguration(chosen);
            };
            return bar;
        }

        private Control ConfigurationField(bool isPhysical, ComboBox picker)
        {
            string label = isPhysical ? "Physical configuration" : "Virtual configuration";
            var field = Table(3, 2);
            field.Padding = new Padding(14, 5, 7, 3);
            field.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100));
            field.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            field.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            field.RowStyles.Add(new RowStyle(SizeType.Absolute, 23));
            field.RowStyles.Add(new RowStyle(SizeType.Percent, 100));
            var caption = Heading(label, 10f);
            field.Controls.Add(caption, 0, 0);
            field.SetColumnSpan(caption, 3);
            picker.Margin = new Padding(0, 4, 9, 0);
            picker.DropDownWidth = 320;
            field.Controls.Add(picker, 0, 1);
            var create = ActionButton("New…");
            var edit = ActionButton("Edit…");
            create.AccessibleName = "New " + label.ToLowerInvariant();
            edit.AccessibleName = "Rename or delete " + label.ToLowerInvariant();
            create.Click += delegate { EditConfiguration(isPhysical, true); };
            edit.Click += delegate { EditConfiguration(isPhysical, false); };
            field.Controls.Add(create, 1, 1);
            field.Controls.Add(edit, 2, 1);
            return field;
        }

        private void RefreshConfigurations()
        {
            if (!document.Managed) return;
            configurations.Enabled = document.Configured;
            physical.Items.Clear();
            virtuals.Items.Clear();
            if (!document.Configured) return;
            string parent = document.ActivePhysical.Id;
            lastVirtual[parent] = document.ActiveVirtual.Id;
            physical.Items.AddRange(document.Physical.ToArray());
            physical.SelectedItem = document.ActivePhysical;
            virtuals.Items.AddRange(document.Virtuals.Where(v => v.PhysicalId == parent).ToArray());
            virtuals.SelectedItem = document.ActiveVirtual;
        }

        private void SelectConfiguration(LayoutDocument.Configuration choice)
        {
            // Reset the pickers before prompting. The current draft still
            // belongs to the old pair until the controller accepts the switch.
            RefreshConfigurations();
            RunConfiguration("select_virtual", choice.Id);
        }

        private void RunConfiguration(string kind, string id = null, string name = null, string parent = null)
        {
            editingConfiguration = true;
            try
            {
                if (dirty)
                {
                    var decision = MessageBox.Show(this,
                        "Save the current edits before continuing? Choose No to discard them.",
                        "Unsaved changes", MessageBoxButtons.YesNoCancel, MessageBoxIcon.Question,
                        MessageBoxDefaultButton.Button3);
                    if (decision == DialogResult.Cancel || (decision == DialogResult.Yes && !SaveLayout())) return;
                    if (decision == DialogResult.No)
                    {
                        bool changedElsewhere = document.DiscardChanges();
                        dirty = false;
                        RefreshDisplays(selected);
                        RefreshStatus();
                        // A stale confirmation cannot authorize deleting new
                        // child configurations or changing a different parent.
                        if (changedElsewhere)
                        {
                            status.Text = "The layout changed on another device. Review the updated settings and try again.";
                            return;
                        }
                    }
                }
                document.ChangeConfiguration(kind, id, name, parent);
                RefreshDisplays(selected);
                RefreshStatus();
            }
            catch (Exception error)
            {
                MessageBox.Show(this, error.Message, "Could not update configurations", MessageBoxButtons.OK, MessageBoxIcon.Warning);
            }
            finally { editingConfiguration = false; }
        }

        private void EditShortcuts()
        {
            if (!document.Configured || dirty) {
                status.Text = dirty ? "Save or discard your layout edits before setting shortcuts." : "Waiting for the controller.";
                return;
            }
            editingConfiguration = true;
            try {
                using (var dialog = new ShortcutDialog(document)) {
                    if (dialog.ShowDialog(this) != DialogResult.OK) return;
                    document.SaveShortcuts(dialog.Bindings);
                    RefreshDisplays(selected);
                    RefreshStatus();
                    status.Text = "Display shortcuts saved on all paired computers.";
                }
            } catch (Exception error) {
                MessageBox.Show(this, error.Message, "Display shortcuts", MessageBoxButtons.OK, MessageBoxIcon.Warning);
            } finally { editingConfiguration = false; }
        }

        private sealed class ShortcutDialog : Form
        {
            internal readonly Dictionary<string, int> Bindings = new Dictionary<string, int>();
            private readonly LayoutDocument doc;
            private readonly ListView list = new ListView { Dock = DockStyle.Fill, View = View.Details,
                MultiSelect = false, FullRowSelect = true, HideSelection = false,
                HeaderStyle = ColumnHeaderStyle.Nonclickable, AccessibleName = "Display shortcuts" };
            private readonly Button press = ActionButton("Press key", true);
            private readonly Button clear = ActionButton("Clear");
            private readonly Button apply = ActionButton("Save shortcuts", true);
            private readonly Label hint = Caption("", 10f);
            private readonly System.Windows.Forms.Timer poll = new System.Windows.Forms.Timer { Interval = 70 };
            private string token;
            private DateTime deadline;
            private ListViewItem Selected { get { return list.SelectedItems.Count == 1 ? list.SelectedItems[0] : null; } }

            internal ShortcutDialog(LayoutDocument document)
            {
                doc = document;
                Text = "Display shortcuts";
                Font = new Font("Segoe UI", 10f);
                BackColor = Background;
                ForeColor = Ink;
                AutoScaleMode = AutoScaleMode.Dpi;
                StartPosition = FormStartPosition.CenterParent;
                ShowInTaskbar = false;
                MaximizeBox = MinimizeBox = false;
                ClientSize = new Size(644, 400);
                MinimumSize = new Size(620, 370);
                var shell = Table(1, 5);
                shell.Padding = new Padding(20, 13, 20, 15);
                foreach (int height in new[] { 36, 45, 0, 53, 42 })
                    shell.RowStyles.Add(height == 0 ? new RowStyle(SizeType.Percent, 100) : new RowStyle(SizeType.Absolute, height));
                shell.Controls.Add(Heading("Display shortcuts", 16f), 0, 0);
                shell.Controls.Add(Caption("Select a preset, then choose Press key. Use F13–F20 for both computers.\nHold Esc to restore the original displays. F12 switches control.", 10f), 0, 1);
                list.Columns.Add("Physical layout", 175);
                list.Columns.Add("Virtual configuration", 290);
                list.Columns.Add("Key", 90);
                foreach (var v in doc.Virtuals) {
                    var p = doc.Physical.First(x => x.Id == v.PhysicalId);
                    if (v.Shortcut != 0) Bindings[v.Id] = v.Shortcut;
                    var row = new ListViewItem(new[] { p.Name, v.Name, v.Shortcut == 0 ? "—" : "F" + v.Shortcut }) { Tag = v.Id };
                    list.Items.Add(row);
                    if (v.Id == doc.ActiveVirtual.Id) row.Selected = true;
                }
                shell.Controls.Add(list, 0, 2);
                shell.Controls.Add(hint, 0, 3);
                var footer = Table(3, 1);
                footer.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
                footer.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100));
                footer.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
                var left = Row(); left.Controls.AddRange(new Control[] { press, clear });
                var cancel = ActionButton("Cancel");
                cancel.DialogResult = DialogResult.Cancel;
                CancelButton = cancel;
                apply.DialogResult = DialogResult.OK;
                var right = Row(); right.Controls.AddRange(new Control[] { cancel, apply });
                footer.Controls.Add(left, 0, 0); footer.Controls.Add(right, 2, 0);
                shell.Controls.Add(footer, 0, 4);
                Controls.Add(shell);
                list.SelectedIndexChanged += delegate { UpdateActions(); };
                Shown += delegate { UpdateActions(); list.Focus(); };
                press.Click += delegate { if (token == null) StartListening(); else StopListening("Recording cancelled."); };
                clear.Click += delegate { Assign(0); };
                poll.Tick += delegate { ReadKey(); };
                Deactivate += delegate { if (token != null) StopListening("Recording cancelled."); };
                FormClosed += delegate { StopListening(""); poll.Dispose(); };
            }

            private void UpdateActions()
            {
                press.Enabled = Selected != null;
                press.Text = token == null ? "Press key" : "Stop listening";
                apply.Enabled = list.Enabled = token == null;
                clear.Enabled = token == null && Selected != null && Bindings.ContainsKey((string)Selected.Tag);
            }

            private void StartListening()
            {
                if (Selected == null) return;
                try {
                    token = Guid.NewGuid().ToString("N");
                    File.WriteAllText(doc.ListenerPath, token, new System.Text.UTF8Encoding(false));
                    deadline = DateTime.UtcNow.AddSeconds(12);
                    hint.Text = "Preparing keyboard…";
                    UpdateActions();
                    poll.Start();
                } catch (Exception ex) { StopListening(ex.Message); }
            }

            private void StopListening(string message)
            {
                poll.Stop();
                if (token != null) {
                    try { if (File.ReadAllText(doc.ListenerPath) == token) File.Delete(doc.ListenerPath); }
                    catch (IOException) {} catch (UnauthorizedAccessException) {}
                }
                token = null;
                hint.Text = message;
                UpdateActions();
            }

            private void ReadKey()
            {
                if (token == null) return;
                if (DateTime.UtcNow >= deadline) { StopListening("No key received. Check that OKOM is running and try again."); return; }
                try {
                    var number = doc.ReadShortcut(token);
                    if (number == 0) hint.Text = "Press F1–F11 or F13–F24 without modifiers. F21–F24 require a Windows keyboard host.";
                    else if (number.HasValue) {
                        StopListening("");
                        Assign(number.Value);
                    }
                } catch (IOException) {}
                catch (Exception ex) { StopListening(ex.Message); }
            }

            private void Assign(int key)
            {
                var row = Selected;
                if (row == null) return;
                string id = (string)row.Tag;
                foreach (ListViewItem other in list.Items) {
                    int value;
                    if (other != row && Bindings.TryGetValue((string)other.Tag, out value) && value == key) {
                        hint.Text = "F" + key + " is assigned to " + other.Text + " / " + other.SubItems[1].Text + ". Clear it first.";
                        return;
                    }
                }
                if (key == 0) Bindings.Remove(id); else Bindings[id] = key;
                row.SubItems[2].Text = key == 0 ? "—" : "F" + key;
                hint.Text = "Choose Save shortcuts to sync your changes.";
                UpdateActions();
            }
        }

        private void EditConfiguration(bool isPhysical, bool create)
        {
            if (!document.Configured) return;
            editingConfiguration = true;
            try
            {
                var current = isPhysical ? document.ActivePhysical : document.ActiveVirtual;
                var children = document.Virtuals.Where(v => v.PhysicalId == document.ActivePhysical.Id).ToList();
                string type = isPhysical ? "physical" : "virtual";
                string title = (create ? "New " : "Edit ") + type + " configuration";
                bool showParent = create && !isPhysical;
                using (var dialog = new Form { Text = title, StartPosition = FormStartPosition.CenterParent,
                    FormBorderStyle = FormBorderStyle.FixedDialog, ShowInTaskbar = false, MaximizeBox = false,
                    MinimizeBox = false, ClientSize = new Size(460, showParent ? 252 : 192), Font = Font, BackColor = Surface,
                    AutoScaleMode = AutoScaleMode.Dpi })
                {
                    var stack = Table(1, 0);
                    stack.Padding = new Padding(16, 10, 16, 10);
                    dialog.Controls.Add(stack);
                    var name = new TextBox { Text = create ? "" : current.Name, Dock = DockStyle.Fill, AccessibleName = title + " name" };
                    AddRow(stack, Field("Name", name), 54);
                    var parent = Picker("Inherit monitor positions from");
                    if (showParent)
                    {
                        parent.Items.AddRange(document.Physical.ToArray());
                        parent.SelectedItem = document.ActivePhysical;
                        AddRow(stack, Field("Inherit monitor positions from", parent), 57);
                    }
                    var help = Caption("", 10f);
                    help.UseMnemonic = false;
                    if (isPhysical)
                        help.Text = create
                            ? "Copy the current monitor positions. The new configuration starts with each monitor showing its own desktop."
                            : String.Format("This setup supplies monitor positions to {0} virtual configuration{1}.",
                                children.Count, children.Count == 1 ? "" : "s");
                    else if (!create)
                        help.Text = "Uses the monitor positions from “" + document.ActivePhysical.Name + "”.";
                    else
                    {
                        Action describe = delegate {
                            help.Text = parent.SelectedItem == document.ActivePhysical
                                ? "Copy the saved desktop assignments. Moving a monitor later updates all virtual configurations for this physical layout."
                                : "Copy the first saved virtual configuration for the selected physical layout.";
                        };
                        parent.SelectedIndexChanged += delegate { describe(); };
                        describe();
                    }
                    AddRow(stack, help, 61);
                    var actions = Row();
                    var apply = ActionButton(create ? "Create and use" : "Rename", true);
                    apply.DialogResult = DialogResult.OK;
                    Action validate = delegate {
                        apply.Enabled = name.Text.Trim().Length > 0 && (create || name.Text.Trim() != current.Name);
                    };
                    name.TextChanged += delegate { validate(); };
                    validate();
                    var cancel = ActionButton("Cancel");
                    cancel.DialogResult = DialogResult.Cancel;
                    actions.Controls.Add(apply);
                    actions.Controls.Add(cancel);
                    if (!create)
                    {
                        var remove = ActionButton("Delete…");
                        remove.Enabled = isPhysical ? document.Physical.Count > 1 : children.Count > 1;
                        remove.ForeColor = Color.FromArgb(171, 36, 58);
                        remove.DialogResult = DialogResult.Yes;
                        actions.Controls.Add(remove);
                    }
                    AddRow(stack, actions, 43);
                    dialog.AcceptButton = apply;
                    dialog.CancelButton = cancel;
                    var answer = dialog.ShowDialog(this);
                    if (answer == DialogResult.Yes)
                    {
                        string message = "Delete “" + current.Name + "”";
                        if (isPhysical) message += " and all of these virtual configurations?\n\n" +
                            String.Join("\n", children.Select(v => "• " + v.Name));
                        else message += "?";
                        if (MessageBox.Show(this, message + "\n\nOKOM will switch to a remaining configuration.",
                            "Delete " + type + " configuration", MessageBoxButtons.YesNo, MessageBoxIcon.Warning,
                            MessageBoxDefaultButton.Button2) == DialogResult.Yes)
                            RunConfiguration("delete_" + type, current.Id);
                    }
                    else if (answer == DialogResult.OK)
                        RunConfiguration((create ? "create_" : "rename_") + type, create ? null : current.Id,
                            name.Text.Trim(), showParent ? ((LayoutDocument.Configuration)parent.SelectedItem).Id : null);
                }
            }
            finally { editingConfiguration = false; }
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
            monitorHeading = Heading("Physical monitors", 13f);
            heading.Controls.Add(monitorHeading, 0, 0);
            var fit = ActionButton("Fit view");
            fit.Click += delegate { canvas.Fit(); };
            heading.Controls.Add(fit, 1, 0);
            card.Controls.Add(heading, 0, 0);
            card.Controls.Add(canvas, 0, 1);
            card.Controls.Add(Caption("Drag to move a monitor. Hold Shift for precise placement.", 9f), 0, 2);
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

            AddRow(sidebar, Heading("Physical monitor", 13f), 31);
            AddRow(sidebar, displayPicker, 36);
            displayPicker.SelectedIndexChanged += delegate
            {
                var choice = displayPicker.SelectedItem as TileChoice;
                if (!updating) SelectDisplay(choice == null ? null : choice.Id);
            };
            if (document.Managed) {
                AddRow(sidebar, Field("Desktop shown here", desktopSource), 55);
                desktopSource.DropDownWidth = 435;
                mirrorHint.UseMnemonic = false;
                AddRow(sidebar, mirrorHint, 39);
                desktopSource.SelectionChangeCommitted += delegate {
                    var choice = desktopSource.SelectedItem as TileChoice;
                    if (choice == null || choice.Id == document.SourceOf(selected)) return;
                    document.Assign(selected, choice.Id);
                    SelectDisplay(selected);
                    Changed();
                };
                var resetActions = Row();
                resetActions.Controls.Add(swap);
                swap.Click += delegate {
                    if (!document.Configured) return;
                    if (document.SwapEnabled) RunConfiguration("restore");
                    else RunConfiguration("select_virtual", document.ActiveVirtual.Id);
                };
                AddRow(sidebar, resetActions, 39);
                AddRow(sidebar, swapStatus, 36);
                AddRow(sidebar, Heading("Position and size", 12f), 29);
            }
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

            if (document.Managed) AddManagedControls(sidebar);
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

        private void RefreshManaged()
        {
            if (editingConfiguration || canvas.Capture || physical.DroppedDown || virtuals.DroppedDown
                || displayPicker.DroppedDown || desktopSource.DroppedDown) return;
            try { document.RefreshSnapshot(); }
            catch (System.IO.IOException) { return; }
            if (document.ReloadChanges(dirty))
            {
                RefreshDisplays(selected);
                RefreshStatus();
            }
            ShowAssignmentStatus();
        }

        private void ShowAssignmentStatus()
        {
            if (!document.Managed) return;
            bool paused = document.Configured && !document.SwapEnabled && document.ActiveVirtual.HasMapping;
            swap.Text = paused ? "Reapply saved mapping" : "Restore original displays";
            swap.Enabled = document.Configured && (paused || document.SwapEnabled);
            string main = document.Snapshot["leader"] as string;
            swapStatus.Text = dirty ? "Preview · Save and apply to use this layout."
                : !document.Configured ? "Waiting for configuration support."
                : paused ? "Original desktops · Saved mapping paused"
                : document.SwapEnabled ? (Object.Equals(document.Snapshot["swap_active"], true)
                    ? "Mapping active · Hold Esc to restore" : "Waiting for the selected monitors")
                : "Original desktops · Main device " + (main ?? "unavailable");
        }

        private void DrawPriority(string selectedName)
        {
            foreach (string name in document.Devices.Keys)
                if (!document.Priority.Contains(name)) document.Priority.Add(name);
            document.Priority.RemoveAll(name => !document.Devices.ContainsKey(name));
            priority.Items.Clear();
            priority.Items.AddRange(document.Priority.Cast<object>().ToArray());
            if (selectedName != null) priority.SelectedItem = selectedName;
        }

        private void FillSources()
        {
            if (!document.Managed) return;
            desktopSource.Items.Clear();
            desktopSource.Enabled = false;
            mirrorHint.Text = "";
            if (selected == null) return;
            foreach (string id in document.OptionsFor(selected))
            {
                string label = document.DesktopLabel(selected, id);
                if (document.Displays.Keys.Any(k => k != selected && document.SourceOf(k) == id))
                    label += "  ·  Mirror";
                var choice = new TileChoice { Id = id, Label = label };
                desktopSource.Items.Add(choice);
                if (document.SourceOf(selected) == id) desktopSource.SelectedItem = choice;
            }
            desktopSource.Enabled = document.Configured && desktopSource.Items.Count > 1;
            string mirrors = String.Join(", ", document.Mirrors(selected).Select(document.LabelOf));
            mirrorHint.Text = mirrors.Length > 0 ? "Also shown on " + mirrors + "."
                : "Choose the same desktop on two monitors to mirror it.";
            mirrorHint.ForeColor = mirrors.Length > 0 ? Accent : Secondary;
            ShowAssignmentStatus();
        }

        private sealed class TileChoice
        {
            internal string Id, Label;
            public override string ToString() { return Label; }
        }

        private void RefreshDisplays(string desired)
        {
            monitorHeading.Text = !document.Managed ? "Physical monitors" :
                String.Format("Physical monitors  ·  {0} online", document.Displays.Count)
                + (document.OfflineCount > 0 ? "  ·  " + document.OfflineCount + " offline" : "");
            if (document.Managed)
            {
                RefreshConfigurations();
                DrawPriority(priority.SelectedItem as string);
            }
            updating = true;
            displayPicker.Items.Clear();
            displayPicker.Items.AddRange(document.Displays.Keys.Select(id => (object)new TileChoice { Id = id, Label = document.LabelOf(id) }).ToArray());
            updating = false;
            SelectDisplay(desired);
            canvas.Fit();
        }

        private void SelectDisplay(string name)
        {
            if (name == null || !document.Displays.ContainsKey(name)) name = document.Displays.Keys.FirstOrDefault();
            selected = name;
            updating = true;
            displayPicker.SelectedItem = displayPicker.Items.Cast<TileChoice>().FirstOrDefault(choice => choice.Id == name);
            updating = false;
            FillSources();
            canvas.SelectedName = name;
            canvas.Invalidate();
            removeDisplay.Enabled = name != null && name != document.Home && !document.IsMonitor(name);
            keyHelp.Text = name == null ? "Select a display to edit its mappings." : "Applied when controlling " + document.DeviceOf(document.SourceOf(name)) + ".";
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
                    if (!Regex.IsMatch(label, "^[A-Za-z0-9_-]+$") || document.Devices.ContainsKey(label))
                    {
                        MessageBox.Show(dialog, "Use an unused label containing letters, digits, hyphens, or underscores.", "Device label");
                        return;
                    }
                    Rectangle existing = document.Displays.Count == 0 ? new Rectangle(-1920, 0, 1920, 1080)
                        : document.Displays.Values.OrderByDescending(rect => rect.Right).First();
                    document.AddDevice(label, new Rectangle(existing.Right, existing.Y, 1920, 1080));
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
                        .Where(name => !document.Devices.ContainsKey(name)).OrderBy(name => name).ToArray();
            }
            catch (IOException) { }
            catch (ArgumentException) { }
            return Enumerable.Empty<string>();
        }

        private void RemoveDisplay()
        {
            if (selected == null || selected == document.Home || document.IsMonitor(selected)) return;
            if (document.Swap != null && (Object.Equals(document.Swap["windows"], selected)
                || Object.Equals(document.Swap["mac"], selected))) document.Swap = null;
            document.RemoveDevice(selected);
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
                foreach (var pair in document.ForDisplay(document.SourceOf(selected)))
                {
                    if (!choices.ContainsKey(pair.Key)) AddOptions(pair.Key, "HID " + pair.Key);
                    if (!choices.ContainsKey(pair.Value)) AddOptions(pair.Value, "HID " + pair.Value);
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
                to.SelectedItem = choices[document.ForDisplay(document.SourceOf(selected))[code]];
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
            document.ForDisplay(document.SourceOf(selected))[source] = destination;
            RefreshMappings(source);
            Changed();
        }

        private void RemoveMapping()
        {
            if (!removeMapping.Enabled) return;
            document.ForDisplay(document.SourceOf(selected)).Remove((int)keys.SelectedItems[0].Tag);
            RefreshMappings(null);
            Changed();
        }

        private void Changed() { dirty = true; ShowAssignmentStatus(); RefreshStatus(); }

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
            if (document.Managed) RefreshDisplays(selected);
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
