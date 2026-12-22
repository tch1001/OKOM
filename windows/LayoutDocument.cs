using System;
using System.Collections.Generic;
using System.Drawing;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading;
using System.Web.Script.Serialization;

namespace OneKeyboardOneMouse
{
    internal sealed class LayoutDocument
    {
        private readonly string path;
        private string original;
        private readonly JavaScriptSerializer json = new JavaScriptSerializer();
        private Dictionary<string, object> root;
        public Dictionary<string, object> Snapshot { get; private set; }
        private object version;
        public readonly List<string> Priority = new List<string>();
        public Dictionary<string, object> Swap { get; set; }
        internal sealed class Configuration
        {
            public string Id, Name, PhysicalId;
            public int Shortcut;
            public bool HasMapping;
            public override string ToString() { return Name; }
        }

        public readonly List<Configuration> Physical = new List<Configuration>();
        public readonly List<Configuration> Virtuals = new List<Configuration>();
        public Configuration ActiveVirtual { get; private set; }
        public Configuration ActivePhysical { get; private set; }
        public bool Configured { get { return ActiveVirtual != null && ActivePhysical != null; } }
        public bool SwapEnabled { get { return Swap != null && (!Swap.ContainsKey("enabled") || !System.Object.Equals(Swap["enabled"], false)); } }
        private readonly Dictionary<string, Dictionary<string, string>> options = new Dictionary<string, Dictionary<string, string>>();
        private readonly Dictionary<string, string> sources = new Dictionary<string, string>();
        private readonly Dictionary<string, string> initialSources = new Dictionary<string, string>();
        private readonly Dictionary<string, Rectangle> draftRects = new Dictionary<string, Rectangle>();
        private readonly Dictionary<string, string> draftSources = new Dictionary<string, string>();
        public int OfflineCount
        {
            get { object n; return Snapshot.TryGetValue("offline_count", out n) && n is int ? (int)n : 0; }
        }

        // A desktop may appear on several monitors. Only change the selected
        // destination, and leave the saved arrangement untouched until Save.
        public string SourceOf(string tile)
        {
            string source;
            return tile != null && sources.TryGetValue(tile, out source) ? source : tile;
        }

        public IEnumerable<string> OptionsFor(string tile)
        {
            Dictionary<string, string> choices;
            string source = SourceOf(tile);
            if (!options.TryGetValue(tile, out choices) || !choices.ContainsKey(source)) yield return source;
            if (choices != null)
                foreach (string id in choices.Keys.OrderBy(id => id != tile).ThenBy(id => choices[id])) yield return id;
        }

        public string DesktopLabel(string tile, string source)
        {
            Dictionary<string, string> choices;
            string label;
            if (options.TryGetValue(tile, out choices) && choices.TryGetValue(source, out label)) return label;
            if (source.EndsWith("/@virtual", StringComparison.Ordinal))
                return "Virtual desktop · " + source.Substring(0, source.Length - "/@virtual".Length);
            return LabelOf(source);
        }

        public void Assign(string tile, string source)
        {
            if (!Displays.ContainsKey(tile) || !OptionsFor(tile).Contains(source))
                throw new InvalidOperationException("This desktop is unavailable on the selected monitor.");
            sources[tile] = source;
        }

        public IEnumerable<string> Mirrors(string tile)
        {
            string source = SourceOf(tile);
            return Displays.Keys.Where(other => other != tile && SourceOf(other) == source);
        }

        private void LoadConfigurations()
        {
            options.Clear();
            initialSources.Clear();
            sources.Clear();
            Physical.Clear();
            Virtuals.Clear();
            ActivePhysical = ActiveVirtual = null;
            object raw;
            if (!Snapshot.TryGetValue("configurations", out raw) || raw == null) return;
            var catalog = Object(raw, "configurations");
            foreach (var item in (object[])catalog["physical"])
            {
                var entry = Object(item, "physical configuration");
                Physical.Add(new Configuration { Id = (string)entry["id"], Name = (string)entry["name"] });
            }
            foreach (var item in (object[])catalog["virtuals"])
            {
                var entry = Object(item, "virtual configuration");
                var config = new Configuration { Id = (string)entry["id"], Name = (string)entry["name"],
                    PhysicalId = (string)entry["physical_id"] };
                if (entry.TryGetValue("sources", out raw) && raw != null)
                    config.HasMapping = Object(raw, "saved sources").Any(pair => pair.Key != (string)pair.Value);
                if (entry.ContainsKey("shortcut")) config.Shortcut = Integer(entry, "shortcut");
                Virtuals.Add(config);
            }
            ActiveVirtual = Virtuals.FirstOrDefault(v => v.Id == (string)catalog["active_id"]);
            if (ActiveVirtual != null) ActivePhysical = Physical.FirstOrDefault(p => p.Id == ActiveVirtual.PhysicalId);
            if (Snapshot.TryGetValue("source_options", out raw))
                foreach (var tile in Object(raw, "source options"))
                    options[tile.Key] = Object(tile.Value, "desktop choices").ToDictionary(k => k.Key, k => (string)k.Value);
            if (Snapshot.TryGetValue("active_sources", out raw))
                foreach (var tile in Object(raw, "active sources"))
                    sources[tile.Key] = (string)tile.Value;
            foreach (string tile in Displays.Keys) initialSources[tile] = SourceOf(tile);
        }
        public bool Managed { get { return version != null; } }
        public string Home { get { return Managed ? (string)Snapshot["home"] : "brick"; } }

        public readonly SortedDictionary<string, Rectangle> Displays = new SortedDictionary<string, Rectangle>(StringComparer.Ordinal);
        public readonly SortedDictionary<string, Rectangle> Devices = new SortedDictionary<string, Rectangle>(StringComparer.Ordinal);
        private sealed class Tile
        {
            public string Device, Monitor, Label;
            public Rectangle Original;
        }
        private readonly Dictionary<string, Tile> tiles = new Dictionary<string, Tile>(StringComparer.Ordinal);
        private string tileSnapshot;
        public readonly Dictionary<string, SortedDictionary<int, int>> Mappings = new Dictionary<string, SortedDictionary<int, int>>(StringComparer.Ordinal);

        // The controller publishes files by atomically renaming over the old
        // version. A normal File.ReadAllText would briefly block that rename.
        private static string ReadPublished(string path)
        {
            using (var file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
            using (var reader = new StreamReader(file))
                return reader.ReadToEnd();
        }

        public LayoutDocument(string path)
        {
            this.path = Path.GetFullPath(path);
            original = ReadPublished(this.path);
            Snapshot = Object(json.DeserializeObject(original), "layout");
            LoadSnapshot();
        }

        private void LoadSnapshot()
        {
            draftRects.Clear();
            draftSources.Clear();
            Displays.Clear();
            Devices.Clear();
            tiles.Clear();
            Mappings.Clear();
            Priority.Clear();
            Swap = null;
            object profile;
            if (Snapshot.TryGetValue("profile", out profile))
            {
                var managed = Object(profile, "profile");
                version = managed["version"];
                root = Object(managed["layout"], "layout");
            }
            else root = Snapshot;
            object rawDisplays;
            if (!root.TryGetValue("displays", out rawDisplays)) throw new InvalidDataException("The file has no displays section.");
            foreach (var display in Object(rawDisplays, "displays"))
            {
                var rect = Object(display.Value, display.Key);
                Devices.Add(display.Key, ReadRect(rect));
            }
            ReadTiles();
            object rawPriority;
            if (root.TryGetValue("priority", out rawPriority) && rawPriority is object[])
                Priority.AddRange(((object[])rawPriority).OfType<string>());
            object rawSwap;
            if (root.TryGetValue("swap", out rawSwap)) Swap = rawSwap as Dictionary<string, object>;
            LoadConfigurations();

            object rawMappings;
            if (root.TryGetValue("keymap", out rawMappings))
            {
                foreach (var destination in Object(rawMappings, "keymap"))
                {
                    var map = ForDisplay(destination.Key);
                    foreach (var key in Object(destination.Value, destination.Key))
                    {
                        ushort from;
                        if (!UInt16.TryParse(key.Key, NumberStyles.None, CultureInfo.InvariantCulture, out from)
                            || !(key.Value is int) || (int)key.Value < 0 || (int)key.Value > UInt16.MaxValue)
                            throw new InvalidDataException("Invalid hardware key mapping for " + destination.Key + ".");
                        map.Add(from, (int)key.Value);
                    }
                }
            }
        }

        public bool IsControllerLayout
        {
            get
            {
                string project = Path.GetFullPath(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, ".."));
                return String.Equals(path, Path.Combine(project, "layout.json"), StringComparison.OrdinalIgnoreCase);
            }
        }

        public SortedDictionary<int, int> ForDisplay(string name)
        {
            name = DeviceOf(name);
            SortedDictionary<int, int> keys;
            if (!Mappings.TryGetValue(name, out keys))
            {
                keys = new SortedDictionary<int, int>();
                Mappings.Add(name, keys);
            }
            return keys;
        }

        public string DeviceOf(string name)
        {
            Tile tile;
            if (tiles.TryGetValue(name, out tile)) return tile.Device;
            int separator = name.IndexOf('/');
            return separator < 0 ? name : name.Substring(0, separator);
        }
        public string LabelOf(string name) { Tile tile; return tiles.TryGetValue(name, out tile) ? tile.Label : name; }
        public bool IsMonitor(string name) { Tile tile; return tiles.TryGetValue(name, out tile) && tile.Monitor != null; }
        public void AddDevice(string name, Rectangle rect) { Devices.Add(name, rect); Displays.Add(name, rect); }
        public void RemoveDevice(string name)
        {
            Devices.Remove(name);
            Displays.Remove(name);
            Mappings.Remove(name);
            foreach (string tile in Displays.Keys.Where(t => DeviceOf(SourceOf(t)) == name)) sources[tile] = tile;
        }

        private static Rectangle ReadRect(Dictionary<string, object> rect)
        {
            return new Rectangle(Integer(rect, "x"), Integer(rect, "y"), Integer(rect, "width"), Integer(rect, "height"));
        }

        private static Dictionary<string, int> WriteRect(Rectangle rect)
        {
            return new Dictionary<string, int> { { "x", rect.X }, { "y", rect.Y }, { "width", rect.Width }, { "height", rect.Height } };
        }

        public string Validate()
        {
            if (!Managed && !Displays.ContainsKey("brick")) return "The layout needs a display named brick for this controller.";
            if (Displays.Count == 0) return "Add a display to the layout.";
            foreach (var display in Displays)
            {
                Rectangle r = display.Value;
                if (r.Width < 1 || r.Width > 32768 || r.Height < 1 || r.Height > 32768
                    || r.X < -1000000 || r.X > 1000000 || r.Y < -1000000 || r.Y > 1000000)
                    return "Check the size and position of " + display.Key + ".";
                foreach (var other in Displays)
                    if (StringComparer.Ordinal.Compare(display.Key, other.Key) < 0 && r.IntersectsWith(other.Value))
                        return LabelOf(display.Key) + " and " + LabelOf(other.Key) + " overlap. Move one display before saving.";
            }
            return null;
        }

        public void Save()
        {
            string error = Validate();
            if (error != null) throw new InvalidOperationException(error);
            if (!Managed && !String.Equals(File.ReadAllText(path), original, StringComparison.Ordinal))
                throw new IOException("The layout changed on disk. Reopen the editor to load those changes.");

            object rawMonitors;
            root.TryGetValue("monitors", out rawMonitors);
            var monitors = rawMonitors as Dictionary<string, object> ?? new Dictionary<string, object>();
            foreach (var display in Displays)
            {
                Tile tile;
                if (tiles.TryGetValue(display.Key, out tile) && tile.Monitor != null)
                {
                    object group;
                    if (!monitors.TryGetValue(tile.Device, out group))
                        monitors[tile.Device] = group = new Dictionary<string, object>();
                    Object(group, "monitor arrangement")[tile.Monitor] = WriteRect(display.Value);
                }
                else Devices[display.Key] = display.Value;
            }
            foreach (string name in monitors.Keys.Where(name => !Devices.ContainsKey(name)).ToArray()) monitors.Remove(name);
            var mappings = new Dictionary<string, object>();
            foreach (var destination in Mappings)
            {
                if (destination.Value.Count == 0) continue;
                var keys = new Dictionary<string, int>();
                foreach (var key in destination.Value) keys.Add(key.Key.ToString(CultureInfo.InvariantCulture), key.Value);
                mappings.Add(destination.Key, keys);
            }
            root["displays"] = Devices.ToDictionary(entry => entry.Key, entry => WriteRect(entry.Value));
            root["keymap"] = mappings;
            if (Managed)
            {
                root["priority"] = Priority.Where(Devices.ContainsKey).Distinct().ToArray();
                root["swap"] = Swap;
                root["monitors"] = monitors;
                var operation = new Dictionary<string, object> { { "kind", "save" } };
                // Geometry edits on a restored desktop must not overwrite the
                // paused virtual configuration with the temporary native map.
                if (Displays.Keys.Any(k => SourceOf(k) != (initialSources.ContainsKey(k) ? initialSources[k] : k)))
                    operation["sources"] = Displays.Keys.ToDictionary(k => k, k => SourceOf(k));
                SaveShared(operation);
                return;
            }

            string contents = Pretty(json.Serialize(root));
            string temp = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
            try
            {
                File.WriteAllText(temp, contents, new UTF8Encoding(false));
                File.Replace(temp, path, null);
                original = contents;
            }
            finally { if (File.Exists(temp)) File.Delete(temp); }
        }

        public void RefreshSnapshot()
        {
            if (Managed) Snapshot = Object(json.DeserializeObject(ReadPublished(path)), "editor state");
        }

        private void ReadTiles()
        {
            tileSnapshot = MonitorSnapshot();
            object raw;
            if (!Snapshot.TryGetValue("tiles", out raw) || !(raw is Dictionary<string, object>))
            {
                foreach (var entry in Devices) Displays.Add(entry.Key, entry.Value);
                return;
            }
            foreach (var entry in Object(raw, "monitor tiles"))
            {
                var value = Object(entry.Value, "monitor tile");
                var tile = new Tile { Device = (string)value["device"], Monitor = value["monitor"] as string,
                    Label = (string)value["label"], Original = ReadRect(Object(value["rect"], "monitor rectangle")) };
                if (!Devices.ContainsKey(tile.Device)) continue;
                tiles.Add(entry.Key, tile);
                Displays.Add(entry.Key, tile.Original);
            }
        }

        private string MonitorSnapshot()
        {
            return json.Serialize(new[] { "tiles", "source_options", "active_sources", "configurations", "offline_count" }
                .Select(key => Snapshot.ContainsKey(key) ? Snapshot[key] : null).ToArray());
        }

        public bool ReloadChanges(bool preserveEdits = false)
        {
            if (!Managed) return false;
            var latest = Object(Snapshot["profile"], "profile")["version"];
            bool sameVersion = String.Equals(json.Serialize(latest), json.Serialize(version), StringComparison.Ordinal);
            if (sameVersion && String.Equals(MonitorSnapshot(), tileSnapshot, StringComparison.Ordinal)) return false;
            if (preserveEdits)
            {
                // Never rebase edits across a remotely saved revision. A hot
                // plug only changes the inventory, leaving the revision alone.
                if (!sameVersion) return false;
                foreach (var pair in tiles)
                {
                    string key = pair.Key;
                    if (!Displays.ContainsKey(key)) continue;
                    if (Displays[key] != pair.Value.Original) draftRects[key] = Displays[key];
                    else draftRects.Remove(key);
                    if (SourceOf(key) != initialSources[key]) draftSources[key] = SourceOf(key);
                    else if (draftSources.ContainsKey(key) && OptionsFor(key).Contains(draftSources[key]))
                        draftSources.Remove(key);
                    Displays.Remove(key);
                }
                tiles.Clear();
                ReadTiles();
                LoadConfigurations();
                foreach (var entry in draftRects)
                    if (tiles.ContainsKey(entry.Key)) Displays[entry.Key] = entry.Value;
                foreach (var entry in draftSources)
                    if (tiles.ContainsKey(entry.Key) && OptionsFor(entry.Key).Contains(entry.Value))
                        sources[entry.Key] = entry.Value;
                return true;
            }
            LoadSnapshot();
            return true;
        }

        public bool DiscardChanges()
        {
            string previous = json.Serialize(version);
            RefreshSnapshot();
            LoadSnapshot();
            return previous != json.Serialize(version);
        }

        public void ChangeConfiguration(string kind, string id = null, string name = null, string physicalId = null)
        {
            if (!Configured) throw new InvalidOperationException("Wait for the controller to load the configurations.");
            var operation = new Dictionary<string, object> { { "kind", kind } };
            if (id != null) operation["id"] = id;
            if (name != null) operation["name"] = name;
            if (physicalId != null) operation["physical_id"] = physicalId;
            SaveShared(operation);
        }

        internal void SaveShortcuts(Dictionary<string, int> shortcuts)
        {
            SaveShared(new Dictionary<string, object> { { "kind", "set_shortcuts" }, { "shortcuts", shortcuts } });
        }

        internal string ListenerPath { get { return Path.Combine(Path.GetDirectoryName(path), "native-shortcut-listen"); } }

        internal int? ReadShortcut(string token)
        {
            object value;
            var latest = Object(json.DeserializeObject(ReadPublished(path)), "editor state");
            if (!latest.TryGetValue("shortcut_capture", out value) || value == null) return null;
            var capture = Object(value, "shortcut capture");
            if (!String.Equals(capture["token"] as string, token, StringComparison.Ordinal)) return null;
            return capture["key"] == null ? 0 : Integer(capture, "key");
        }

        private void SaveShared(Dictionary<string, object> operation)
        {
            string directory = Path.GetDirectoryName(path);
            string request = Path.Combine(directory, "native-layout-edit.json");
            string response = Path.Combine(directory, "native-layout-result.json");
            string id = Guid.NewGuid().ToString("N");
            string temporary = request + "." + id + ".tmp";
            // The controller owns the configuration catalog. Do not send
            // inactive profiles back with every small editor operation.
            var layout = new Dictionary<string, object>(root);
            layout.Remove("configurations");
            try
            {
                File.WriteAllText(temporary, json.Serialize(new { id, version, layout, operation }), new UTF8Encoding(false));
                File.Move(temporary, request);
            }
            finally { if (File.Exists(temporary)) File.Delete(temporary); }
            var deadline = DateTime.UtcNow.AddSeconds(3);
            while (DateTime.UtcNow < deadline)
            {
                try
                {
                    var reply = Object(json.DeserializeObject(ReadPublished(response)), "save result");
                    if (String.Equals(reply["id"] as string, id, StringComparison.Ordinal))
                    {
                        if (reply["error"] is string) throw new InvalidOperationException((string)reply["error"]);
                        RefreshSnapshot();
                        LoadSnapshot();
                        return;
                    }
                }
                catch (IOException) {}
                Thread.Sleep(30);
            }
            throw new IOException("OKOM did not respond. Check that the controller is running.");
        }

        private static Dictionary<string, object> Object(object value, string name)
        {
            var result = value as Dictionary<string, object>;
            if (result == null) throw new InvalidDataException(name + " must be a JSON object.");
            return result;
        }

        private static int Integer(Dictionary<string, object> values, string name)
        {
            object value;
            if (!values.TryGetValue(name, out value) || !(value is int))
                throw new InvalidDataException(name + " must be an integer.");
            return (int)value;
        }

        private static string Pretty(string source)
        {
            var text = new StringBuilder();
            int depth = 0;
            bool quoted = false, escaped = false;
            for (int i = 0; i < source.Length; i++)
            {
                char ch = source[i];
                if (quoted)
                {
                    text.Append(ch);
                    if (escaped) escaped = false;
                    else if (ch == '\\') escaped = true;
                    else if (ch == '"') quoted = false;
                }
                else if (ch == '{' || ch == '[')
                {
                    text.Append(ch);
                    if (i + 1 < source.Length && (source[i + 1] == '}' || source[i + 1] == ']'))
                        text.Append(source[++i]);
                    else text.AppendLine().Append(' ', ++depth * 2);
                }
                else if (ch == '}' || ch == ']') text.AppendLine().Append(' ', --depth * 2).Append(ch);
                else if (ch == ',') text.Append(',').AppendLine().Append(' ', depth * 2);
                else if (ch == ':') text.Append(": ");
                else
                {
                    text.Append(ch);
                    quoted = ch == '"';
                }
            }
            return text.AppendLine().ToString();
        }
    }
}
