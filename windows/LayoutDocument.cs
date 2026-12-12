using System;
using System.Collections.Generic;
using System.Drawing;
using System.Globalization;
using System.IO;
using System.Text;
using System.Web.Script.Serialization;

namespace OneKeyboardOneMouse
{
    internal sealed class LayoutDocument
    {
        private readonly string path;
        private string original;
        private readonly JavaScriptSerializer json = new JavaScriptSerializer();
        private readonly Dictionary<string, object> root;

        public readonly SortedDictionary<string, Rectangle> Displays = new SortedDictionary<string, Rectangle>(StringComparer.Ordinal);
        public readonly Dictionary<string, SortedDictionary<int, int>> Mappings = new Dictionary<string, SortedDictionary<int, int>>(StringComparer.Ordinal);

        public LayoutDocument(string path)
        {
            this.path = Path.GetFullPath(path);
            original = File.ReadAllText(this.path);
            root = Object(json.DeserializeObject(original), "layout");
            object rawDisplays;
            if (!root.TryGetValue("displays", out rawDisplays)) throw new InvalidDataException("The file has no displays section.");
            foreach (var display in Object(rawDisplays, "displays"))
            {
                var rect = Object(display.Value, display.Key);
                Displays.Add(display.Key, new Rectangle(Integer(rect, "x"), Integer(rect, "y"), Integer(rect, "width"), Integer(rect, "height")));
            }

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
            SortedDictionary<int, int> keys;
            if (!Mappings.TryGetValue(name, out keys))
            {
                keys = new SortedDictionary<int, int>();
                Mappings.Add(name, keys);
            }
            return keys;
        }

        public string Validate()
        {
            if (!Displays.ContainsKey("brick")) return "The layout needs a display named brick for this controller.";
            foreach (var display in Displays)
            {
                Rectangle r = display.Value;
                if (r.Width < 1 || r.Width > 32768 || r.Height < 1 || r.Height > 32768
                    || r.X < -1000000 || r.X > 1000000 || r.Y < -1000000 || r.Y > 1000000)
                    return "Check the size and position of " + display.Key + ".";
                foreach (var other in Displays)
                    if (StringComparer.Ordinal.Compare(display.Key, other.Key) < 0 && r.IntersectsWith(other.Value))
                        return display.Key + " and " + other.Key + " overlap. Move one display before saving.";
            }
            return null;
        }

        public void Save()
        {
            string error = Validate();
            if (error != null) throw new InvalidOperationException(error);
            if (!String.Equals(File.ReadAllText(path), original, StringComparison.Ordinal))
                throw new IOException("The layout changed on disk. Reopen the editor to load those changes.");

            var displays = new Dictionary<string, object>();
            foreach (var display in Displays)
            {
                Rectangle r = display.Value;
                displays.Add(display.Key, new Dictionary<string, int> {
                    { "x", r.X }, { "y", r.Y }, { "width", r.Width }, { "height", r.Height }
                });
            }
            var mappings = new Dictionary<string, object>();
            foreach (var destination in Mappings)
            {
                if (destination.Value.Count == 0) continue;
                var keys = new Dictionary<string, int>();
                foreach (var key in destination.Value) keys.Add(key.Key.ToString(CultureInfo.InvariantCulture), key.Value);
                mappings.Add(destination.Key, keys);
            }
            root["displays"] = displays;
            root["keymap"] = mappings;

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
