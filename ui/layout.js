"use strict";

const byId = id => document.getElementById(id);
const element = (tag, content) => {
  const node = document.createElement(tag);
  if (content !== undefined) node.textContent = content;
  return node;
};
const canvas = byId("canvas");
const coordinateNames = [["x", "X"], ["y", "Y"], ["width", "Width"], ["height", "Height"]];
const keys = [
  [224, "Left Ctrl"], [225, "Left Shift"], [226, "Left Alt / Option"], [227, "Left Windows / Command"],
  [228, "Right Ctrl"], [229, "Right Shift"], [230, "Right Alt / Option"], [231, "Right Windows / Command"],
  [40, "Enter"], [41, "Escape"], [42, "Backspace"], [43, "Tab"], [44, "Space"], [57, "Caps Lock"],
  [73, "Insert"], [74, "Home"], [75, "Page Up"], [76, "Delete"], [77, "End"], [78, "Page Down"],
  [79, "Right arrow"], [80, "Left arrow"], [81, "Down arrow"], [82, "Up arrow"],
  [127, "Mute"], [128, "Volume up"], [129, "Volume down"],
  ...Array.from({length: 12}, (_, i) => [58 + i, "F" + (i + 1)]),
  ...Array.from({length: 26}, (_, i) => [4 + i, String.fromCharCode(65 + i)])
];

let data, layout, selected, changed = false, drag, scale;

function markChanged() {
  changed = true;
  byId("save").disabled = false;
  byId("message").textContent = "Unsaved changes";
}

async function refresh(reload = false) {
  try {
    const response = await fetch("state");
    if (!response.ok) throw new Error("The editor connection closed. Reopen it from OKOM.");
    const next = await response.json();
    const versionChanged = !data || JSON.stringify(next.profile.version) !== JSON.stringify(data.profile.version);
    if (reload || (!changed && versionChanged)) return load(next);
    if (changed && versionChanged) byId("reload").hidden = false;
    if (JSON.stringify(next.devices) !== JSON.stringify(data.devices)) {
      data.devices = next.devices;
      drawSwap();
      drawAddDevice();
    }
    data.leader = next.leader;
    data.swap_active = next.swap_active;
    drawStatus();
  } catch (error) {
    byId("connection").textContent = error.message;
  }
}

function load(value) {
  data = value;
  layout = structuredClone(value.profile.layout);
  const names = Object.keys(layout.displays);
  layout.priority = [...new Set([...layout.priority, ...names])];
  selected = names.includes(selected) ? selected : (names.includes(value.home) ? value.home : names[0]);
  changed = false;
  byId("save").disabled = true;
  byId("reload").hidden = true;
  byId("message").textContent = "";
  const destination = byId("destination");
  const previousDestination = destination.value;
  destination.replaceChildren(...names.map(name => new Option(name, name)));
  if (names.includes(previousDestination)) destination.value = previousDestination;
  drawCanvas();
  drawCoordinates();
  drawPriority();
  drawAddDevice();
  drawSwap();
  drawMappings();
  drawStatus();
}

function drawAddDevice() {
  const options = Object.keys(data.devices).filter(name => !Object.hasOwn(layout.displays, name));
  byId("device-to-add").replaceChildren(...options.map(name => new Option(name, name)));
  byId("new-device").hidden = !options.length;
}

function drawStatus() {
  byId("connection").textContent = data.leader ? `Main device: ${data.leader} · Editing on ${data.home}`
    : `No controller available · Editing on ${data.home}`;
  for (const row of byId("priority").querySelectorAll(".priority-row")) {
    const name = row.dataset.name;
    const device = data.devices[name];
    row.firstChild.textContent = name + (name === data.leader ? " · Main"
      : !device ? " · Offline" : device.can_control ? "" : " · Receive only");
  }
  const state = byId("swap-state");
  if (layout.swap?.enabled) {
    if (data.swap_active) state.textContent = "Swap running · Press Esc on the main device to stop.";
    else if (data.devices[layout.swap.windows] && data.devices[layout.swap.mac])
      state.textContent = "Waiting for the video connection. Check for a screen recording prompt on the Mac.";
    else state.textContent = "Swap will resume when both devices are online.";
  } else {
    state.textContent = "";
  }
}

function drawCanvas() {
  if (!layout || drag) return;
  const rects = Object.values(layout.displays);
  const left = Math.min(...rects.map(rect => rect.x));
  const top = Math.min(...rects.map(rect => rect.y));
  const width = Math.max(...rects.map(rect => rect.x + rect.width)) - left;
  const height = Math.max(...rects.map(rect => rect.y + rect.height)) - top;
  scale = Math.min((canvas.clientWidth - 32) / width, (canvas.clientHeight - 32) / height);
  const x = (canvas.clientWidth - width * scale) / 2;
  const y = (canvas.clientHeight - height * scale) / 2;
  canvas.replaceChildren();
  for (const [name, rect] of Object.entries(layout.displays)) {
    const tile = element("button", name);
    tile.type = "button";
    tile.className = "tile" + (name === selected ? " selected" : "");
    tile.append(element("small", `${rect.width} × ${rect.height}`));
    Object.assign(tile.style, {left: `${x + (rect.x - left) * scale}px`,
      top: `${y + (rect.y - top) * scale}px`, width: `${rect.width * scale}px`, height: `${rect.height * scale}px`});
    tile.addEventListener("click", () => selectDisplay(name));
    tile.addEventListener("pointerdown", event => {
      if (event.button !== 0) return;
      canvas.querySelector(".selected")?.classList.remove("selected");
      selected = name;
      tile.classList.add("selected");
      drawCoordinates();
      drag = {name, rect: {...rect}, x: event.clientX, y: event.clientY, tile};
      tile.setPointerCapture(event.pointerId);
    });
    tile.addEventListener("pointermove", event => {
      if (!drag || drag.tile !== tile) return;
      const dx = (event.clientX - drag.x) / scale;
      const dy = (event.clientY - drag.y) / scale;
      if (Math.abs(dx * scale) + Math.abs(dy * scale) < 3) return;
      rect.x = snap(Math.round(drag.rect.x + dx), rect.width, "x", "width");
      rect.y = snap(Math.round(drag.rect.y + dy), rect.height, "y", "height");
      tile.style.transform = `translate(${(rect.x - drag.rect.x) * scale}px, ${(rect.y - drag.rect.y) * scale}px)`;
      drawCoordinates();
      markChanged();
    });
    const finish = () => { if (drag?.tile === tile) { drag = null; drawCanvas(); } };
    tile.addEventListener("pointerup", finish);
    tile.addEventListener("lostpointercapture", finish);
    canvas.append(tile);
  }
}

function snap(value, size, axis, dimension) {
  let best = 10 / scale;
  let result = value;
  for (const [name, rect] of Object.entries(layout.displays)) {
    if (name === selected) continue;
    const start = rect[axis], end = start + rect[dimension];
    for (const target of [start, end, start - size, end - size]) {
      if (Math.abs(target - value) < best) {
        best = Math.abs(target - value);
        result = target;
      }
    }
  }
  return result;
}

function selectDisplay(name) {
  selected = name;
  drawCanvas();
  drawCoordinates();
}

function drawCoordinates() {
  const output = byId("coordinates");
  output.hidden = !selected;
  output.replaceChildren();
  if (!selected) return;
  for (const [field, title] of coordinateNames) {
    const label = element("label", title);
    const input = element("input");
    input.type = "number";
    input.value = layout.displays[selected][field];
    input.addEventListener("change", () => {
      if (!Number.isInteger(input.valueAsNumber)) return;
      layout.displays[selected][field] = input.valueAsNumber;
      markChanged();
      drawCanvas();
    });
    label.append(input);
    output.append(label);
  }
}

function drawPriority() {
  byId("priority").replaceChildren(...layout.priority.map((name, index) => {
    const item = element("li"), row = element("div");
    row.className = "priority-row";
    row.dataset.name = name;
    row.append(element("span", name));
    for (const [direction, glyph, description] of [[-1, "↑", "Move up"], [1, "↓", "Move down"]]) {
      const button = element("button", glyph), next = index + direction;
      button.type = "button";
      button.setAttribute("aria-label", description + " " + name);
      button.disabled = next < 0 || next >= layout.priority.length;
      button.addEventListener("click", () => {
        [layout.priority[index], layout.priority[next]] = [layout.priority[next], layout.priority[index]];
        markChanged();
        drawPriority();
        drawStatus();
      });
      row.append(button);
    }
    item.append(row);
    return item;
  }));
}

function drawSwap() {
  const fill = (platform, field) => {
    const picker = byId(platform + "-display");
    const previous = picker.value;
    const current = layout.swap ? JSON.stringify([layout.swap[platform], layout.swap[field]]) : null;
    const options = Object.entries(data.devices).flatMap(([name, device]) => device.platform === platform && Object.hasOwn(layout.displays, name)
      ? device.displays.map(display => new Option(`${name} · ${display.label}`, JSON.stringify([name, display.id]))) : []);
    if (current && !options.some(option => option.value === current)) {
      options.push(new Option(layout.swap[platform] + " · Selected display", current));
    }
    picker.replaceChildren(...options);
    const value = layout.swap?.enabled ? current : (previous || current);
    if (options.some(option => option.value === value)) picker.value = value;
    picker.disabled = Boolean(layout.swap?.enabled) || !options.length;
    return options.length;
  };
  const windows = fill("windows", "windows_display");
  const mac = fill("mac", "mac_display");
  const hasBoth = Object.values(data.devices).some(device => device.platform === "windows")
    && Object.values(data.devices).some(device => device.platform === "mac");
  byId("swap").disabled = !layout.swap?.enabled && (!windows || !mac || !hasBoth);
  byId("swap").textContent = layout.swap?.enabled ? "Stop swap" : "Swap displays";
  drawStatus();
}

function drawMappings() {
  const destination = byId("destination").value;
  const mappings = layout.keymap[destination] || {};
  const output = byId("mappings");
  output.replaceChildren();
  for (const [from, to] of Object.entries(mappings)) output.append(mapping(destination, Number(from), to));
}

function mapping(destination, from, to) {
  const row = element("div");
  row.className = "mapping";
  const picker = (title, code) => {
    const label = element("label", title), select = element("select");
    select.add(new Option("Choose a key", ""));
    for (const [usage, name] of keys) select.add(new Option(name, usage));
    if (code && !keys.some(([usage]) => usage === code)) select.add(new Option("HID " + code, code));
    select.value = code || "";
    label.append(select);
    row.append(label);
    return select;
  };
  const source = picker("From", from), target = picker("To", to);
  let old = from;
  const update = () => {
    const nextSource = Number(source.value), nextTarget = Number(target.value);
    if (!nextSource || !nextTarget) return;
    const map = layout.keymap[destination] ||= {};
    if (nextSource !== old && Object.hasOwn(map, nextSource)) {
      byId("message").textContent = "That key already has a mapping.";
      source.value = old || "";
      return;
    }
    if (old) delete map[old];
    map[nextSource] = nextTarget;
    old = nextSource;
    markChanged();
  };
  source.addEventListener("change", update);
  target.addEventListener("change", update);
  const remove = element("button", "Remove");
  remove.type = "button";
  remove.addEventListener("click", () => {
    if (old) { delete layout.keymap[destination][old]; markChanged(); }
    row.remove();
  });
  row.append(remove);
  return row;
}

async function save() {
  byId("save").disabled = true;
  try {
    const response = await fetch("state", {method: "PUT", headers: {"Content-Type": "application/json"},
      body: JSON.stringify({version: data.profile.version, layout})});
    const value = await response.json();
    if (!response.ok) throw new Error(value.error);
    load(value);
    byId("message").textContent = "Saved to this device and shared with connected devices.";
  } catch (error) {
    byId("message").textContent = error.message;
    byId("save").disabled = false;
  }
}

byId("save").addEventListener("click", save);
byId("reload").addEventListener("click", () => refresh(true));
byId("destination").addEventListener("change", drawMappings);
byId("add-key").addEventListener("click", () => {
  if (layout) byId("mappings").append(mapping(byId("destination").value, 0, 0));
});
byId("add-device").addEventListener("click", () => {
  const name = byId("device-to-add").value;
  const device = data.devices[name];
  if (!device || Object.hasOwn(layout.displays, name)) return;
  const displays = Object.values(layout.displays);
  const x = Math.max(0, ...displays.map(rect => rect.x + rect.width));
  const y = displays[0]?.y ?? 0;
  layout.displays[name] = {x, y, width: device.bounds?.width || 1920, height: device.bounds?.height || 1080};
  layout.priority.push(name);
  byId("destination").add(new Option(name, name));
  selectDisplay(name);
  drawAddDevice();
  drawPriority();
  drawSwap();
  markChanged();
});
byId("swap").addEventListener("click", () => {
  if (layout.swap?.enabled) layout.swap.enabled = false;
  else {
    const [windows, windows_display] = JSON.parse(byId("windows-display").value);
    const [mac, mac_display] = JSON.parse(byId("mac-display").value);
    layout.swap = {windows, mac, windows_display, mac_display, enabled: true};
  }
  markChanged();
  drawSwap();
  void save();
});
new ResizeObserver(drawCanvas).observe(canvas);
void refresh();
setInterval(refresh, 1500);
