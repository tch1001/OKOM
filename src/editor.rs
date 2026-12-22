use crate::{
    controller::Layout,
    network::Links,
    shared::{MAX_PROFILE, Shared, Version},
};
use serde::Deserialize;
use std::{fs, path::Path, time::Duration};

#[derive(Deserialize)]
struct Edit {
    id: String,
    version: Version,
    layout: Layout,
    operation: Option<crate::configurations::Operation>,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Select {
    Configuration { id: String },
    Codec { codec: crate::swap::VideoCodec },
}

pub fn valid_token(t: &str) -> bool {
    t.len() == 32 && t.bytes().all(|c| c.is_ascii_hexdigit())
}

fn capture_token(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if meta.len() != 32 || meta.modified().ok()?.elapsed().ok()? > Duration::from_secs(15) {
        return None;
    }
    fs::read_to_string(path).ok().filter(|t| valid_token(t))
}

pub fn start(state: &Path, shared: Shared, links: Links) {
    let state = state.to_owned();
    tokio::spawn(async move {
        let published = state.join("native-layout.json");
        let request = state.join("native-layout-edit.json");
        let select = state.join("native-layout-select.json");
        let listen = state.join("native-shortcut-listen");
        let toggle = state.join("native-layout-toggle-swap");
        let stop = state.join("native-layout-stop-swap");
        let processing = state.join("native-layout-processing.json");
        let result = state.join("native-layout-result.json");
        let mut previous = Vec::new();
        let mut tick = tokio::time::interval(Duration::from_millis(125));
        loop {
            tick.tick().await;
            let stopping = stop.exists();
            if fs::remove_file(&toggle).is_ok()
                && !stopping
                && let Err(error) = shared.set_swap(None)
            {
                eprintln!("toggling display swap: {error:#}");
            }
            let preset = shared.take_preset();
            let action = if fs::rename(&select, &processing).is_ok() {
                let selected = fs::read(&processing)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Select>(&b).ok());
                let _ = fs::remove_file(&processing);
                selected
            } else {
                preset.map(|id| Select::Configuration { id })
            };
            if !stopping && let Some(action) = action {
                let current = shared.profile();
                let mut devices = links.devices();
                devices.insert(shared.home().to_owned(), shared.device());
                let selection = match action {
                    Select::Configuration { id } => {
                        crate::configurations::select(&current.layout, &devices, &id)
                            .and_then(|draft| prepare_layout(draft, &devices))
                            .and_then(|draft| shared.save(current.version, draft))
                    }
                    Select::Codec { codec } if current.layout.video_codec == codec => {
                        Ok(Some(current.clone()))
                    }
                    Select::Codec { codec } => {
                        let mut draft = (*current.layout).clone();
                        draft.video_codec = codec;
                        shared.save(current.version, draft)
                    }
                };
                if let Err(error) = selection {
                    eprintln!("applying display preferences: {error:#}");
                }
            }
            let reply = if fs::rename(&request, &processing).is_ok() {
                let edit = fs::metadata(&processing)
                    .ok()
                    .filter(|info| info.len() <= MAX_PROFILE as u64)
                    .and_then(|_| fs::read(&processing).ok())
                    .and_then(|bytes| serde_json::from_slice::<Edit>(&bytes).ok());
                let _ = fs::remove_file(&processing);
                edit.map(|edit| {
                    let mut devices = links.devices();
                    devices.insert(shared.home().to_owned(), shared.device());
                    let current=shared.profile();
                    let result = prepare_layout(edit.layout, &devices)
                        .and_then(|draft| match edit.operation {
                            Some(op)=>crate::configurations::apply(&current.layout,draft,&devices,op),
                            None if current.layout.configurations.is_some()=>anyhow::bail!("Reopen the updated layout editor to edit configurations."),
                            None=>Ok(draft)
                        })
                        .and_then(|draft|prepare_layout(draft,&devices))
                        .and_then(|layout| shared.save(edit.version, layout));
                    let error = match result {
                        Ok(Some(_)) => None,
                        Ok(None) => Some("The layout changed on another device. Reopen the editor and try again.".into()),
                        Err(error) => Some(error.to_string()),
                    };
                    serde_json::json!({"id": edit.id, "error": error})
                })
            } else {
                None
            };
            if stopping {
                if let Err(error) = shared.stop_local_swap() {
                    eprintln!("restoring displays: {error:#}");
                } else {
                    let _ = fs::remove_file(state.join("screen-swap-command.json"));
                    #[cfg(windows)]
                    let shutdown = fs::read(&stop).is_ok_and(|v| v == b"shutdown");
                    let _ = fs::remove_file(&stop);
                    #[cfg(windows)]
                    if shutdown {
                        tokio::time::sleep(Duration::from_millis(120)).await;
                        crate::platform::request_capture_stop();
                    }
                }
            }
            let mut devices = links.devices();
            let token = capture_token(&listen);
            shared.refresh_shortcut_request(token.clone(), &devices);
            devices.insert(shared.home().to_owned(), shared.device());
            let shortcut_capture = token.map(|token| {
                let key = devices
                    .values()
                    .filter_map(|d| d.shortcut_answer.as_ref())
                    .find(|(t, n)| *t == token && crate::configurations::shortcut_allowed(*n))
                    .map(|(_, n)| *n);
                serde_json::json!({"token": token, "key": key})
            });
            let profile = shared.profile();
            let topology = crate::topology::Topology::resolve(&profile.layout, &devices);
            let mappings = topology.mappings(&devices);
            let configurations =
                crate::configurations::Catalog::for_layout(&profile.layout, &topology);
            let selected = profile
                .layout
                .swap
                .as_ref()
                .filter(|s| s.enabled && s.available(&devices));
            let active_sources = crate::configurations::assigned(&topology, selected);
            let offline_count: usize = profile
                .layout
                .displays
                .keys()
                .map(
                    |name| match profile.layout.monitors.get(name).filter(|m| !m.is_empty()) {
                        Some(saved) => saved
                            .keys()
                            .filter(|id| !topology.tiles.contains_key(&format!("{name}/{id}")))
                            .count(),
                        None => usize::from(!topology.tiles.values().any(|t| &t.device == name)),
                    },
                )
                .sum();
            let source_options = crate::configurations::options(&topology, &devices);
            let local_active = selected.is_some_and(|s| {
                (s.mac_only || s.plan.as_ref().is_some_and(|p| p.to_windows.is_none()))
                    && s.enabled
                    && devices.get(&s.mac).is_some_and(|d| d.local_swap_active)
            });
            let contents = serde_json::to_vec(&serde_json::json!({
                "shortcut_capture": shortcut_capture,
                "active_codec":crate::swap::active_codec(&state),
                "offline_count":offline_count,
                "profile": profile, "home": shared.home(), "devices": devices, "tiles": topology.tiles,
                "mappings": mappings,
                "configurations":configurations,"source_options":source_options,"active_sources":active_sources,
                "leader": shared.leader(&links), "swap_active": local_active || (selected.is_some() && crate::swap::view_active(&state)),
            }))
            .expect("layout data is serializable");
            if contents != previous && atomic_write(&published, &contents).is_ok() {
                previous = contents;
            }
            if let Some(reply) = reply {
                let _ = atomic_write(
                    &result,
                    &serde_json::to_vec(&reply).expect("reply is serializable"),
                );
            }
        }
    });
}

fn prepare_layout(
    mut layout: Layout,
    devices: &std::collections::BTreeMap<String, crate::shared::Device>,
) -> anyhow::Result<Layout> {
    let topology = crate::topology::Topology::resolve(&layout, devices);
    if let Some((a, b)) = topology.overlap() {
        anyhow::bail!("{a} and {b} overlap. Move one display before saving.");
    }
    // Older editors only sent positions for the screens the user moved.
    // Persist every resolved monitor so the layout survives disconnection.
    for tile in topology.tiles.into_values() {
        if let Some(monitor) = tile.monitor {
            layout
                .monitors
                .entry(tile.device)
                .or_default()
                .insert(monitor, tile.rect);
        }
    }
    layout.validate("")?;
    Ok(layout)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, bytes)?;
    fs::rename(temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{input::Rect, shared::Device, topology::Topology};
    use std::collections::BTreeMap;

    fn setup() -> (Layout, BTreeMap<String, Device>) {
        let layout = Layout::parse(
            br#"{
            "displays": {
                "brick": {"x":1,"y":469,"width":1920,"height":1080},
                "mac": {"x":1,"y":-611,"width":1920,"height":1080}
            }
        }"#,
            "brick",
        )
        .unwrap();
        let mac = serde_json::from_str(r#"{
            "platform":"mac","can_control":true,
            "bounds":{"x":0,"y":0,"width":1920,"height":2036},
            "displays":[
                {"id":"laptop","label":"Built-in","bounds":{"x":212,"y":1080,"width":1470,"height":956}},
                {"id":"dell","label":"Dell","bounds":{"x":0,"y":0,"width":1920,"height":1080}}
            ]
        }"#).unwrap();
        let brick = serde_json::from_str(r#"{
            "platform":"windows","can_control":true,
            "bounds":{"x":0,"y":0,"width":1920,"height":1080},
            "displays":[{"id":"pc","label":"Windows","bounds":{"x":0,"y":0,"width":1920,"height":1080}}]
        }"#).unwrap();
        (
            layout,
            BTreeMap::from([("mac".into(), mac), ("brick".into(), brick)]),
        )
    }

    #[test]
    fn closing_the_lid_removes_only_the_lower_edge_and_reopening_restores_it() {
        let (mut layout, mut devices) = setup();
        layout.displays.get_mut("brick").unwrap().y = -39;
        layout.monitors.insert(
            "mac".into(),
            BTreeMap::from([
                (
                    "dell".into(),
                    Rect {
                        x: 1,
                        y: -1119,
                        width: 1920,
                        height: 1080,
                    },
                ),
                (
                    "laptop".into(),
                    Rect {
                        x: 230,
                        y: 1041,
                        width: 1470,
                        height: 956,
                    },
                ),
            ]),
        );
        let before = Topology::resolve(&layout, &devices);
        assert_eq!(
            before
                .neighbor("brick", (700, 1040), (0, 1), |_| true)
                .unwrap()
                .0,
            "mac/laptop"
        );
        let full = devices["mac"].clone();
        let mac = devices.get_mut("mac").unwrap();
        mac.displays.retain(|d| d.id == "dell");
        mac.displays[0].native_id = Some("2".into());
        mac.displays[0].label = "Mirrored displays (2)".into();
        mac.bounds = mac.displays[0].bounds;
        let closed = Topology::resolve(&layout, &devices);
        assert_eq!(closed.tiles.len(), 2);
        assert!(closed.tiles["mac/dell"].label.contains("Mirrored"));
        for x in [1, 230, 700, 1699, 1920] {
            assert_eq!(closed.neighbor("brick", (x, 1040), (0, 12), |_| true), None);
        }
        assert_eq!(
            closed
                .neighbor("brick", (700, -39), (0, -1), |_| true)
                .unwrap()
                .0,
            "mac/dell"
        );
        let saved = prepare_layout(layout.clone(), &devices).unwrap();
        assert_eq!(saved.monitors, layout.monitors);
        devices.get_mut("mac").unwrap().displays.clear();
        let none = Topology::resolve(&saved, &devices);
        assert_eq!(none.tiles.len(), 1);
        assert_eq!(none.neighbor("brick", (700, -39), (0, -1), |_| true), None);
        assert_eq!(none.neighbor("brick", (700, 1040), (0, 1), |_| true), None);
        devices.insert("mac".into(), full);
        let open = Topology::resolve(&saved, &devices);
        assert_eq!(
            open.tiles["mac/laptop"].rect,
            before.tiles["mac/laptop"].rect
        );
        assert_eq!(
            open.neighbor("brick", (700, 1040), (0, 1), |_| true)
                .unwrap()
                .0,
            "mac/laptop"
        );
    }

    #[test]
    fn a_new_monitor_appears_without_stealing_an_unplugged_swap() {
        let (layout, mut devices) = setup();
        let saved = prepare_layout(layout, &devices).unwrap();
        let swap: crate::swap::Selection = serde_json::from_str(
            r#"{"mac":"mac","windows":"brick","mac_display":"dell","windows_display":"pc"}"#,
        )
        .unwrap();
        assert!(swap.available(&devices));
        let original = devices["mac"].clone();
        let mac = devices.get_mut("mac").unwrap();
        mac.displays[1].id = "new".into();
        assert!(!swap.available(&devices));
        let t = Topology::resolve(&saved, &devices);
        assert!(!t.tiles.contains_key("mac/dell"));
        assert!(t.tiles.contains_key("mac/new"));
        assert!(t.overlap().is_none());
        devices.insert("mac".into(), original);
        assert!(swap.available(&devices));
        assert!(
            !Topology::resolve(&saved, &devices)
                .tiles
                .contains_key("mac/new")
        );
    }

    #[test]
    fn new_monitors_keep_logical_size_and_clear_occupied_space() {
        let (layout, devices) = setup();
        let resolved = Topology::resolve(&layout, &devices);
        assert_eq!(resolved.overlap(), None);
        assert_eq!(resolved.tiles["mac/dell"].rect, layout.displays["mac"]);
        assert_eq!(
            resolved.tiles["mac/laptop"].rect,
            Rect {
                x: 213,
                y: 1549,
                width: 1470,
                height: 956
            }
        );
        let mut free = layout;
        free.displays.remove("brick");
        let native = Topology::resolve(&free, &devices);
        assert_eq!(native.tiles["mac/laptop"].rect.y, 469);
    }

    #[test]
    fn windows_between_mac_monitors_saves_reopens_and_routes_both_ways() {
        let (mut draft, devices) = setup();
        // The Windows rectangle now overlaps the old Mac anchor. Only
        // the two physical Mac screens occupy space in the editor.
        draft.displays.get_mut("brick").unwrap().y = -39;
        draft.monitors.insert(
            "mac".into(),
            BTreeMap::from([(
                "laptop".into(),
                Rect {
                    x: 230,
                    y: 1041,
                    width: 1470,
                    height: 956,
                },
            )]),
        );
        let saved = prepare_layout(draft, &devices).unwrap();
        assert_eq!(saved.monitors["mac"]["dell"].y, -1119);
        let reloaded = Layout::parse(&serde_json::to_vec(&saved).unwrap(), "mac").unwrap();
        let online = Topology::resolve(&reloaded, &devices);
        let offline = Topology::resolve(&reloaded, &BTreeMap::new());
        assert_eq!(offline.overlap(), None);
        assert!(offline.tiles.is_empty());
        let reconnected = Topology::resolve(&reloaded, &devices);
        for (id, tile) in &online.tiles {
            assert_eq!(reconnected.tiles[id].rect, tile.rect);
        }
        for (from, y, dy, to) in [
            ("brick", -39, -1, "mac/dell"),
            ("mac/dell", -40, 1, "brick"),
            ("brick", 1040, 1, "mac/laptop"),
            ("mac/laptop", 1041, -1, "brick"),
        ] {
            assert_eq!(
                online.neighbor(from, (700, y), (0, dy), |_| true),
                Some((to, 700, y + dy))
            );
        }
        assert_eq!(online.neighbor("brick", (1, 1040), (0, 1), |_| true), None);
        let mut overlap = reloaded;
        overlap.displays.get_mut("brick").unwrap().y -= 1;
        let error = prepare_layout(overlap, &devices).unwrap_err().to_string();
        assert!(error.contains("brick") && error.contains("Dell"));
    }

    #[test]
    fn horizontal_insertion_and_real_overlaps_are_distinct() {
        let (mut draft, devices) = setup();
        draft.displays.get_mut("brick").unwrap().y = -611;
        assert!(draft.validate("").is_err());
        draft.monitors.insert(
            "mac".into(),
            BTreeMap::from([
                (
                    "dell".into(),
                    Rect {
                        x: -1919,
                        y: -611,
                        width: 1920,
                        height: 1080,
                    },
                ),
                (
                    "laptop".into(),
                    Rect {
                        x: 1921,
                        y: -611,
                        width: 1470,
                        height: 956,
                    },
                ),
            ]),
        );
        let mut saved = prepare_layout(draft, &devices).unwrap();
        assert_eq!(
            Topology::resolve(&saved, &devices).neighbor("brick", (1, 0), (-1, 0), |_| true),
            Some(("mac/dell", 0, 0))
        );
        saved
            .monitors
            .get_mut("mac")
            .unwrap()
            .get_mut("laptop")
            .unwrap()
            .x = -500;
        assert!(prepare_layout(saved, &devices).is_err());
    }
}
