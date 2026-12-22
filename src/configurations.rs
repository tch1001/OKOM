use crate::{
    controller::Layout,
    input::Rect,
    shared::Device,
    swap::{Plan, Selection, VIRTUAL},
    topology::{Tile, Topology},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{SystemTime, UNIX_EPOCH},
};

type Devices = BTreeMap<String, Device>;
type Sources = BTreeMap<String, String>;

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
struct Physical {
    id: String,
    name: String,
    displays: BTreeMap<String, Rect>,
    monitors: BTreeMap<String, BTreeMap<String, Rect>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
struct Virtual {
    id: String,
    name: String,
    // A function key follows the preset across renames and monitor changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shortcut: Option<u8>,
    physical_id: String,
    sources: Sources,
    // Keep OS identifiers with each mapping, even while a peer is offline.
    selection: Option<Selection>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub struct Catalog {
    physical: Vec<Physical>,
    virtuals: Vec<Virtual>,
    active_id: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Operation {
    kind: String,
    id: Option<String>,
    name: Option<String>,
    physical_id: Option<String>,
    sources: Option<Sources>,
    shortcuts: Option<BTreeMap<String, u8>>,
}

pub fn shortcut_allowed(n: u8) -> bool {
    matches!(n, 1..=11 | 13..=24)
}

fn name_ok(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && s.chars().count() <= 80 && !s.chars().any(char::is_control)
}

impl Physical {
    fn new(id: String, name: String, layout: &Layout) -> Self {
        Self {
            id,
            name,
            displays: layout.displays.clone(),
            monitors: layout.monitors.clone(),
        }
    }
}

fn id(prefix: &str) -> String {
    format!(
        "{prefix}-{:x}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    )
}

fn hardware_id<'a>(tile: &'a Tile, devices: &'a Devices) -> Option<&'a str> {
    let d = devices.get(&tile.device)?;
    d.displays
        .iter()
        .find(|m| m.id != VIRTUAL && tile.monitor.as_ref().is_none_or(|id| *id == m.id))
        .map(|m| m.id.as_str())
}

pub fn options(topology: &Topology, devices: &Devices) -> BTreeMap<String, Sources> {
    let mut out = BTreeMap::new();
    for (dest, tile) in &topology.tiles {
        let mut choices = Sources::new();
        for (source, input) in &topology.tiles {
            let platform = devices
                .get(&input.device)
                .map(|d| d.platform.as_str())
                .unwrap_or("");
            if dest != source
                && (input.native.is_none()
                    || tile.native.is_none()
                    || (tile.device == input.device && platform != "mac"))
            {
                continue;
            }
            let label = input
                .label
                .split_once(" · ")
                .map(|(_, n)| n)
                .unwrap_or(&input.label);
            let os = match platform {
                "mac" => "macOS",
                "windows" => "Windows",
                _ => &input.device,
            };
            choices.insert(source.clone(), format!("{os} · {label}"));
        }
        for (name, d) in devices.iter().filter(|(_, d)| d.platform == "mac") {
            if tile.native.is_some()
                && topology.tiles.values().any(|t| t.device == *name)
                && !d.displays.is_empty()
            {
                choices.insert(
                    format!("{name}/{VIRTUAL}"),
                    format!("Mac virtual desktop · {name}"),
                );
            }
        }
        if tile.native.is_some()
            && devices
                .get(&tile.device)
                .is_some_and(|d| d.platform == "mac" && d.codec_v1)
        {
            for (name, pc) in devices {
                if pc.platform == "windows"
                    && pc.windows_virtual_available
                    && pc.codec_v1
                    && topology
                        .tiles
                        .values()
                        .any(|t| t.device == *name && t.native.is_some())
                {
                    choices.insert(
                        format!("{name}/{VIRTUAL}"),
                        format!("Windows virtual desktop · {name}"),
                    );
                }
            }
        }
        out.insert(dest.clone(), choices);
    }
    out
}

pub fn native(topology: &Topology) -> Sources {
    topology
        .tiles
        .keys()
        .map(|id| (id.clone(), id.clone()))
        .collect()
}

// Resolve stable display IDs back to the current physical tile names. A
// single-monitor machine may have gained a second display since the save.
pub fn assigned(topology: &Topology, s: Option<&Selection>) -> Sources {
    let mut sources = native(topology);
    let Some(s) = s else { return sources };
    let key = |device: &str, id: &str| {
        if id != VIRTUAL && topology.tiles.contains_key(device) {
            device.to_owned()
        } else {
            format!("{device}/{id}")
        }
    };
    let win = key(&s.windows, &s.windows_display);
    let mac = |id: &str| key(&s.mac, id);
    if let Some(plan) = &s.plan {
        for dest in &plan.from_windows {
            let source = if plan.windows_virtual {
                key(&s.windows, VIRTUAL)
            } else {
                win.clone()
            };
            sources.insert(mac(dest), source);
        }
        if let Some(from) = &plan.to_windows {
            sources.insert(win, mac(from));
        }
        for (dest, from) in &plan.local {
            sources.insert(mac(dest), mac(from));
        }
    } else {
        let a = mac(&s.mac_display);
        let b = s
            .mac_destination
            .as_deref()
            .map(mac)
            .unwrap_or_else(|| a.clone());
        if !s.mac_only {
            sources.insert(win.clone(), a.clone());
        }
        if a != b {
            sources.insert(a.clone(), b.clone());
        }
        if s.mac_display != VIRTUAL {
            sources.insert(b, if s.mac_only { a } else { win });
        }
    }
    sources
}

fn compile(topology: &Topology, devices: &Devices, sources: &Sources) -> Result<Option<Selection>> {
    let choices = options(topology, devices);
    let mut plan = Plan::default();
    let mut windows = BTreeSet::new();
    let mut virtual_pc = None;
    let mut macs = BTreeSet::new();
    for (dest, source) in sources {
        if source == dest {
            continue;
        }
        ensure!(
            choices.get(dest).is_some_and(|m| m.contains_key(source)),
            "This assignment needs a connected source and destination. Reconnect the missing display or choose another desktop."
        );
        let target = &topology.tiles[dest];
        let to = hardware_id(target, devices).context("Destination display unavailable")?;
        let (owner, from) = if let Some(name) = source.strip_suffix("/@virtual") {
            (name, VIRTUAL)
        } else {
            let tile = &topology.tiles[source];
            (
                tile.device.as_str(),
                hardware_id(tile, devices).context("Source display unavailable")?,
            )
        };
        match (
            devices[&target.device].platform.as_str(),
            devices[owner].platform.as_str(),
        ) {
            ("windows", "mac") => {
                windows.insert((target.device.clone(), to.to_owned()));
                macs.insert(owner.to_owned());
                plan.to_windows = Some(from.to_owned());
            }
            ("mac", "windows") => {
                ensure!(
                    plan.from_windows.is_empty()
                        || (plan.windows_virtual == (from == VIRTUAL)
                            && virtual_pc.is_none_or(|pc| pc == owner)),
                    "Choose one Windows desktop to stream. You can mirror it on both Mac screens."
                );
                if from == VIRTUAL {
                    virtual_pc = Some(owner);
                    plan.windows_virtual = true;
                } else {
                    windows.insert((owner.to_owned(), from.to_owned()));
                }
                macs.insert(target.device.clone());
                plan.from_windows.push(to.to_owned());
            }
            ("mac", "mac") if owner == target.device => {
                macs.insert(target.device.clone());
                plan.local.insert(to.to_owned(), from.to_owned());
            }
            _ => bail!("Choose a Windows and a Mac display, or two screens on the same Mac."),
        }
    }
    if plan.mac_only() && plan.local.is_empty() {
        return Ok(None);
    }
    ensure!(
        macs.len() == 1 && windows.len() <= 1,
        "One Windows monitor can stream at a time. Use the same Windows monitor for both directions."
    );
    let mac = macs.into_iter().next().unwrap();
    let (windows, windows_display) = windows
        .into_iter()
        .next()
        .or_else(|| {
            topology.tiles.values().find_map(|t| {
                if devices.get(&t.device)?.platform != "windows"
                    || virtual_pc.is_some_and(|pc| pc != t.device)
                {
                    return None;
                }
                Some((t.device.clone(), hardware_id(t, devices)?.to_owned()))
            })
        })
        .context("Connect the Windows computer to set up the first mapping.")?;
    ensure!(
        virtual_pc.is_none_or(|pc| pc == windows),
        "Choose desktops on the same Windows computer."
    );
    plan.validate()?;
    let mac_display = plan
        .to_windows
        .as_ref()
        .or_else(|| plan.from_windows.first())
        .or_else(|| plan.local.keys().next())
        .unwrap()
        .clone();
    Ok(Some(Selection {
        windows,
        windows_display,
        mac,
        mac_display,
        mac_destination: None,
        mac_only: plan.mac_only(),
        enabled: true,
        plan: Some(plan),
    }))
}

impl Catalog {
    pub fn shortcut_target(&self, number: u8) -> Option<&str> {
        self.virtuals
            .iter()
            .find(|v| v.shortcut == Some(number))
            .map(|v| v.id.as_str())
    }

    pub fn for_layout(layout: &Layout, topology: &Topology) -> Self {
        if let Some(book) = &layout.configurations {
            return book.clone();
        }
        let mut book = Self {
            physical: vec![Physical::new("desk".into(), "Desk".into(), layout)],
            virtuals: vec![Virtual {
                id: "native".into(),
                shortcut: None,
                name: "Original desktops".into(),
                physical_id: "desk".into(),
                sources: native(topology),
                selection: None,
            }],
            active_id: "native".into(),
        };
        if let Some(s) = &layout.swap {
            let mut selection = s.clone();
            selection.enabled = true;
            book.virtuals.push(Virtual {
                id: "saved".into(),
                shortcut: None,
                name: "Saved swap".into(),
                physical_id: "desk".into(),
                sources: assigned(topology, Some(s)),
                selection: Some(selection),
            });
            book.active_id = "saved".into();
        }
        book
    }
    pub fn validate(&self) -> Result<()> {
        let mut ids = BTreeSet::new();
        let mut parents = BTreeSet::new();
        ensure!(
            self.virtuals.iter().any(|v| v.id == self.active_id),
            "Choose an existing virtual configuration."
        );
        for p in &self.physical {
            ensure!(
                name_ok(&p.name)
                    && name_ok(&p.id)
                    && ids.insert(&p.id)
                    && parents.insert(p.name.to_lowercase()),
                "Physical configuration names must be unique."
            );
            ensure!(
                self.virtuals.iter().any(|v| v.physical_id == p.id),
                "Each physical configuration needs at least one virtual configuration."
            );
            ensure!(
                p.displays.len() <= 32
                    && p.monitors.len() <= 32
                    && p.monitors.values().all(|m| m.len() <= 32)
                    && p.displays
                        .values()
                        .chain(p.monitors.values().flat_map(|m| m.values()))
                        .all(|r| crate::topology::valid(*r)),
                "Invalid saved monitor positions."
            );
        }
        let mut names = BTreeSet::new();
        let mut shortcuts = BTreeSet::new();
        for v in &self.virtuals {
            if let Some(key) = v.shortcut {
                ensure!(
                    shortcut_allowed(key),
                    "Use F1–F11 or F13–F24. F12 switches control."
                );
                ensure!(
                    shortcuts.insert(key),
                    "F{key} is already assigned to another configuration."
                );
            }
            ensure!(
                self.physical.iter().any(|p| p.id == v.physical_id),
                "Choose an existing physical configuration."
            );
            ensure!(
                name_ok(&v.id)
                    && ids.insert(&v.id)
                    && name_ok(&v.name)
                    && names.insert((&v.physical_id, v.name.to_lowercase())),
                "Use a unique virtual configuration name within this physical layout."
            );
            if let Some(plan) = v.selection.as_ref().and_then(|s| s.plan.as_ref()) {
                plan.validate()?;
            }
        }
        Ok(())
    }
    fn active(&self) -> &Virtual {
        self.virtuals
            .iter()
            .find(|v| v.id == self.active_id)
            .unwrap()
    }
    fn activate(&mut self, layout: &mut Layout, which: &str) -> Result<()> {
        let v = self
            .virtuals
            .iter()
            .find(|v| v.id == which)
            .context("Virtual configuration no longer exists.")?;
        let p = self
            .physical
            .iter()
            .find(|p| p.id == v.physical_id)
            .context("Physical configuration no longer exists.")?;
        layout.displays = p.displays.clone();
        layout.monitors = p.monitors.clone();
        layout
            .priority
            .retain(|name| layout.displays.contains_key(name));
        layout.swap = v.selection.clone();
        self.active_id = v.id.clone();
        Ok(())
    }
}

pub fn select(current: &Layout, devices: &Devices, which: &str) -> Result<Layout> {
    let op = Operation {
        kind: "select_virtual".into(),
        id: Some(which.into()),
        ..Default::default()
    };
    apply(current, current.clone(), devices, op)
}

pub fn apply(
    current: &Layout,
    mut edit: Layout,
    devices: &Devices,
    op: Operation,
) -> Result<Layout> {
    let topology = Topology::resolve(current, devices);
    let mut book = Catalog::for_layout(current, &topology);
    book.validate()?;
    let mut layout = current.clone();
    let parent = book.active().physical_id.clone();
    let new_name = || -> Result<String> {
        let name = op.name.as_deref().unwrap_or_default().trim();
        ensure!(
            name_ok(name),
            "Enter a configuration name with 1 to 80 characters."
        );
        Ok(name.to_owned())
    };
    let which = op.id.as_deref().unwrap_or("");
    match op.kind.as_str() {
        "set_shortcuts" => {
            let mut keys = op.shortcuts.context("Missing display shortcuts.")?;
            for v in &mut book.virtuals {
                v.shortcut = keys.remove(&v.id);
            }
            ensure!(
                keys.is_empty(),
                "A configuration no longer exists. Reopen the shortcuts."
            );
        }
        "create_physical" => {
            let physical = id("p");
            book.physical
                .push(Physical::new(physical.clone(), new_name()?, current));
            let v = id("v");
            book.virtuals.push(Virtual {
                id: v.clone(),
                name: "Original desktops".into(),
                shortcut: None,
                physical_id: physical,
                sources: native(&topology),
                selection: None,
            });
            book.activate(&mut layout, &v)?;
        }
        "create_virtual" => {
            let physical = op.physical_id.clone().unwrap_or(parent);
            let mut source = if physical == book.active().physical_id {
                book.active().clone()
            } else {
                book.virtuals
                    .iter()
                    .find(|v| v.physical_id == physical)
                    .context("Choose a physical layout.")?
                    .clone()
            };
            let v = id("v");
            source.id = v.clone();
            source.shortcut = None;
            source.name = new_name()?;
            book.virtuals.push(source);
            book.activate(&mut layout, &v)?;
        }
        "rename_physical" => {
            book.physical
                .iter_mut()
                .find(|p| p.id == which)
                .context("Unknown physical layout.")?
                .name = new_name()?
        }
        "rename_virtual" => {
            book.virtuals
                .iter_mut()
                .find(|v| v.id == which)
                .context("Unknown virtual configuration.")?
                .name = new_name()?
        }
        "select_virtual" => book.activate(&mut layout, which)?,
        "delete_physical" => {
            ensure!(
                book.physical.len() > 1,
                "Keep at least one physical configuration."
            );
            ensure!(
                book.physical.iter().any(|p| p.id == which),
                "Unknown physical configuration."
            );
            book.physical.retain(|p| p.id != which);
            book.virtuals.retain(|v| v.physical_id != which);
            if parent == which {
                let first = book.virtuals[0].id.clone();
                book.activate(&mut layout, &first)?;
            }
        }
        "delete_virtual" => {
            let p = &book
                .virtuals
                .iter()
                .find(|v| v.id == which)
                .context("Unknown virtual configuration.")?
                .physical_id;
            let next = book
                .virtuals
                .iter()
                .find(|v| v.id != which && v.physical_id == *p)
                .context("Keep at least one virtual configuration for this physical layout.")?
                .id
                .clone();
            book.virtuals.retain(|v| v.id != which);
            if book.active_id == which {
                book.activate(&mut layout, &next)?;
            }
        }
        "restore" => {
            if let Some(s) = &mut layout.swap {
                s.enabled = false
            }
        }
        "save" => {
            edit.configurations = None;
            edit.swap = current.swap.clone();
            let proposed = Topology::resolve(&edit, devices);
            let active = book
                .virtuals
                .iter_mut()
                .find(|v| v.id == book.active_id)
                .unwrap();
            if let Some(sources) = op.sources {
                let mut full = native(&proposed);
                full.extend(sources);
                let selection = compile(&proposed, devices, &full)?;
                active.sources = full;
                active.selection = selection.clone();
                edit.swap = selection;
            }
            let physical = book.physical.iter_mut().find(|p| p.id == parent).unwrap();
            physical.displays = edit.displays.clone();
            physical.monitors = edit.monitors.clone();
            layout = edit;
        }
        _ => bail!("Unknown configuration operation."),
    }
    book.validate()?;
    layout.configurations = Some(book);
    Ok(layout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swap::{CursorMode, SwapView};
    use serde_json::json;
    fn fixture() -> (Layout, Devices) {
        let layout = Layout::parse(br#"{"displays":{
          "brick":{"x":0,"y":0,"width":1920,"height":1080},
          "mac":{"x":0,"y":-1080,"width":1920,"height":1080}},
          "monitors":{"mac":{"dell":{"x":0,"y":-1080,"width":1920,"height":1080},"air":{"x":200,"y":1080,"width":1470,"height":956}}},
          "swap":{"windows":"brick","windows_display":"win","mac":"mac","mac_display":"dell"}
        }"#,"brick").unwrap();
        let pc = json!({"x":0,"y":0,"width":1920,"height":1080});
        let devices=serde_json::from_value(json!({
          "brick":{"platform":"windows","can_control":true,"bounds":pc,"displays":[{"id":"win","label":"Screen","bounds":pc}]},
          "mac":{"platform":"mac","can_control":true,"bounds":{"x":0,"y":0,"width":3840,"height":2036},
             "displays":[{"id":"dell","native_id":"3","label":"Dell","bounds":pc},
               {"id":"air","native_id":"1","label":"Air","bounds":{"x":212,"y":1080,"width":1470,"height":956}},
               {"id":"@virtual","native_id":"9","label":"Virtual","bounds":{"x":1920,"y":0,"width":1920,"height":1080}}]}
        })).unwrap();
        (layout, devices)
    }
    fn op(layout: &Layout, devices: &Devices, op: serde_json::Value) -> Result<Layout> {
        apply(layout, layout.clone(), devices, serde_json::from_value(op)?)
    }

    #[test]
    fn shortcut_edits_preserve_routes_and_follow_the_preset() {
        let (mut layout, devices) = fixture();
        layout.swap.as_mut().unwrap().enabled = false;
        let bound = op(
            &layout,
            &devices,
            json!({"kind":"set_shortcuts","shortcuts":{"native":13,"saved":14}}),
        )
        .unwrap();
        assert_eq!(bound.swap, layout.swap);
        let edited = op(
            &bound,
            &devices,
            json!({"kind":"rename_virtual","id":"saved","name":"Bed"}),
        )
        .unwrap();
        let copied = op(
            &edited,
            &devices,
            json!({"kind":"create_virtual","name":"Copy"}),
        )
        .unwrap();
        let reloaded = Layout::parse(&serde_json::to_vec(&copied).unwrap(), "mac").unwrap();
        let book = reloaded.configurations.as_ref().unwrap();
        assert_eq!(book.shortcut_target(14), Some("saved"));
        assert_eq!(book.active().shortcut, None);
        assert!(
            select(&reloaded, &devices, "saved")
                .unwrap()
                .swap
                .unwrap()
                .enabled
        );
        assert!(
            select(&reloaded, &devices, "native")
                .unwrap()
                .swap
                .is_none()
        );
        let deleted = op(
            &reloaded,
            &devices,
            json!({"kind":"delete_virtual","id":"saved"}),
        )
        .unwrap();
        assert_eq!(deleted.configurations.unwrap().shortcut_target(14), None);
        let cleared = op(
            &bound,
            &devices,
            json!({"kind":"set_shortcuts","shortcuts":{}}),
        )
        .unwrap();
        assert_eq!(cleared.configurations.unwrap().shortcut_target(13), None);
    }

    #[test]
    fn shortcut_conflicts_and_reserved_keys_are_rejected() {
        let (layout, devices) = fixture();
        for keys in [
            json!({"native":13,"saved":13}),
            json!({"native":12}),
            json!({"saved":0}),
            json!({"saved":25}),
            json!({"gone":18}),
        ] {
            assert!(
                op(
                    &layout,
                    &devices,
                    json!({"kind":"set_shortcuts","shortcuts":keys})
                )
                .is_err()
            );
        }
    }

    #[test]
    fn all_64_assignments_route_to_the_right_native_rectangles() {
        let (layout, devices) = fixture();
        let original = Topology::resolve(&layout, &devices);
        let keys = ["brick", "mac/dell", "mac/air", "mac/@virtual"];
        for i in 0..64 {
            let sources: Sources = keys[..3]
                .iter()
                .enumerate()
                .map(|(j, id)| (id.to_string(), keys[(i >> (j * 2)) & 3].to_string()))
                .collect();
            let selection = compile(&original, &devices, &sources).unwrap();
            let mut candidate = layout.clone();
            candidate.swap = selection.clone();
            candidate.validate("brick").unwrap();
            candidate.validate("mac").unwrap();
            assert_eq!(assigned(&original, selection.as_ref()), sources);
            let Some(s) = selection else {
                assert_eq!(sources, native(&original));
                continue;
            };
            let plan = s.plan.as_ref().unwrap();
            assert_eq!(
                plan.uses_virtual(),
                sources.values().any(|v| v == "mac/@virtual")
            );
            for (home, peer) in [("brick", "mac"), ("mac", "brick")] {
                let display = if home == "brick" {
                    plan.to_windows.as_ref().map(|_| "brick".to_owned())
                } else {
                    plan.from_windows.first().map(|d| format!("mac/{d}"))
                };
                let view = display.as_ref().map(|d| SwapView {
                    display: original.tiles[d].native.unwrap(),
                    image_width: 1920,
                    image_height: 1080,
                    integrated: true,
                    peer: peer.to_owned(),
                });
                let mut routed = Topology::resolve(&layout, &devices);
                assert!(
                    routed.project(&s, &devices, home, view.as_ref()),
                    "{home}: {sources:?}"
                );
                for (id, from) in &sources {
                    let t = &routed.tiles[id];
                    let bounds = if from == "mac/@virtual" {
                        devices["mac"].displays[2].bounds
                    } else {
                        original.tiles[from].native
                    };
                    assert_eq!(t.rect, original.tiles[id].rect);
                    assert_eq!(t.native, bounds);
                    assert_eq!(t.device, if from == "brick" { "brick" } else { "mac" });
                    let incoming = original.tiles[id].device == home && t.device != home;
                    assert_eq!(routed.viewer(id).is_some(), incoming);
                    if incoming {
                        assert_eq!(
                            routed.projection.as_ref().unwrap().cursor[id],
                            CursorMode::Local
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn windows_extension_is_a_source_only_and_routes_both_directions() {
        let (mut layout, mut devices) = fixture();
        let t = Topology::resolve(&layout, &devices);
        assert!(!options(&t, &devices)["mac/air"].contains_key("brick/@virtual"));
        for d in devices.values_mut() {
            d.codec_v1 = true;
        }
        devices.get_mut("brick").unwrap().windows_virtual_available = true;
        let opts = options(&t, &devices);
        assert!(opts["mac/air"].contains_key("brick/@virtual"));
        assert!(!opts["brick"].contains_key("brick/@virtual"));
        let mut src = native(&t);
        src.insert("mac/air".into(), "brick/@virtual".into());
        src.insert("mac/dell".into(), "brick".into());
        assert!(compile(&t, &devices, &src).is_err());
        src.insert("mac/dell".into(), "brick/@virtual".into());
        let mut extra = devices["brick"].displays[0].clone();
        extra.native_id = Some("win2".into());
        extra.id = VIRTUAL.into();
        extra.bounds.as_mut().unwrap().x = 1920;
        let extra_bounds = extra.bounds;
        let pc = devices.get_mut("brick").unwrap();
        pc.displays.insert(0, extra);
        pc.bounds.as_mut().unwrap().width = 3840;
        for source in ["brick", "mac/dell", "mac/@virtual"] {
            src.insert("brick".into(), source.into());
            let selection = compile(&t, &devices, &src).unwrap().unwrap();
            layout.swap = Some(selection.clone());
            let plan = selection.plan.as_ref().unwrap();
            assert!(plan.windows_virtual);
            assert_eq!(selection.windows_display, "win");
            assert_eq!(assigned(&t, Some(&selection)), src);
            let bytes = serde_json::to_vec(&layout).unwrap();
            assert_eq!(Layout::parse(&bytes, "brick").unwrap(), layout);
            for (home, peer) in [("brick", "mac"), ("mac", "brick")] {
                let mut routed = Topology::resolve(&layout, &devices);
                assert_eq!(routed.tiles.len(), 3);
                assert_eq!(routed.tiles["brick"].native, t.tiles["brick"].native);
                let view = (home == "mac" || source != "brick").then(|| SwapView {
                    display: t.tiles[if home == "mac" { "mac/dell" } else { "brick" }]
                        .native
                        .unwrap(),
                    image_width: 1920,
                    image_height: 1080,
                    integrated: true,
                    peer: peer.into(),
                });
                assert!(routed.project(&selection, &devices, home, view.as_ref()));
                for tile in ["mac/dell", "mac/air"] {
                    let mapped = &routed.tiles[tile];
                    assert_eq!(mapped.device, "brick");
                    assert_eq!(mapped.native, extra_bounds);
                    assert_eq!(mapped.desktop, devices["brick"].bounds);
                    assert_eq!(routed.viewer(tile).is_some(), home == "mac");
                    assert_eq!(
                        routed.projection.as_ref().unwrap().cursor[tile],
                        if home == "mac" {
                            CursorMode::Local
                        } else {
                            CursorMode::Video
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn inherited_positions_survive_save_restore_and_restart() {
        let (base, devices) = fixture();
        let edited = op(
            &base,
            &devices,
            json!({"kind":"create_virtual","name":"Share the Mac","physical_id":"desk"}),
        )
        .unwrap();
        let id = edited.configurations.as_ref().unwrap().active_id.clone();
        let mut draft = edited.clone();
        draft.displays.get_mut("brick").unwrap().x = 15;
        let saved = apply(
            &edited,
            draft,
            &devices,
            serde_json::from_value(json!({"kind":"save","sources":{
            "brick":"mac/@virtual","mac/dell":"mac/@virtual","mac/air":"mac/air"}}))
            .unwrap(),
        )
        .unwrap();
        let paused = op(&saved, &devices, json!({"kind":"restore"})).unwrap();
        assert!(!paused.swap.as_ref().unwrap().enabled);
        let original = select(&paused, &devices, "native").unwrap();
        assert!(original.swap.is_none());
        assert_eq!(original.displays["brick"].x, 15);
        let laptop = op(
            &original,
            &devices,
            json!({"kind":"create_physical","name":"Portable"}),
        )
        .unwrap();
        let mut other = laptop.clone();
        other.displays.get_mut("brick").unwrap().x = 99;
        let other = apply(
            &laptop,
            other,
            &devices,
            Operation {
                kind: "save".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let reloaded = Layout::parse(&serde_json::to_vec(&other).unwrap(), "mac").unwrap();
        let restored = select(&reloaded, &devices, &id).unwrap();
        assert_eq!(restored.displays["brick"].x, 15);
        assert_eq!(restored.swap, saved.swap);
        assert_eq!(
            select(&restored, &devices, "saved").unwrap().swap,
            base.swap
        );
    }

    #[test]
    fn mirroring_a_virtual_mac_desktop_syncs_and_stays_paused_across_restarts() {
        use crate::shared::{Profile, Shared};
        let (base, devices) = fixture();
        let dir = std::env::temp_dir().join(format!("okom-config-{}", id("sync")));
        let seed = dir.join("layout.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&seed, serde_json::to_vec(&base).unwrap()).unwrap();
        let open = |home: &str| {
            let state = dir.join(home);
            std::fs::create_dir_all(&state).unwrap();
            Shared::open(
                &state,
                &seed,
                home.to_string(),
                iroh::SecretKey::generate().public(),
                devices[home].clone(),
                home == "brick",
            )
            .unwrap()
        };
        let win = open("brick");
        let mac = open("mac");
        let deliver = |from: &Shared, to: &Shared| {
            let bytes = serde_json::to_vec(from.profile().as_ref()).unwrap();
            to.receive(serde_json::from_slice::<Profile>(&bytes).unwrap())
                .unwrap();
        };
        let mirror = op(
            &base,
            &devices,
            json!({"kind":"create_virtual","name":"Shared workspace"}),
        )
        .unwrap();
        let saved = op(
            &mirror,
            &devices,
            json!({"kind":"save","sources":{"brick":"mac/@virtual","mac/dell":"mac/@virtual"}}),
        )
        .unwrap();
        win.save(win.profile().version, saved.clone())
            .unwrap()
            .unwrap();
        deliver(&win, &mac);
        assert_eq!(*mac.profile().layout, saved);
        mac.stop_local_swap().unwrap();
        deliver(&mac, &win);
        let reopened = open("brick");
        let paused = reopened.profile();
        assert!(!paused.layout.swap.as_ref().unwrap().enabled);
        let resumed = select(
            &paused.layout,
            &devices,
            &paused.layout.configurations.as_ref().unwrap().active_id,
        )
        .unwrap();
        assert_eq!(resumed, saved);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_and_last_configurations_are_protected() {
        let (l, d) = fixture();
        for operation in [
            json!({"kind":"delete_physical","id":"desk"}),
            json!({"kind":"rename_virtual","id":"saved","name":"ORIGINAL desktops"}),
            json!({"kind":"create_physical","name":"  "}),
            json!({"kind":"select_virtual","id":"missing"}),
            json!({"kind":"save","sources":{"brick":"mac/missing"}}),
        ] {
            assert!(op(&l, &d, operation).is_err());
        }
        let solo = op(&l, &d, json!({"kind":"delete_virtual","id":"saved"})).unwrap();
        assert!(op(&solo, &d, json!({"kind":"delete_virtual","id":"native"})).is_err());
    }
}
