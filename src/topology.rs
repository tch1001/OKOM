use crate::{
    controller::Layout,
    input::{Position, Rect},
    shared::Device,
    swap::{CursorMode, Selection, SwapView},
};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize)]
pub struct Tile {
    pub device: String,
    pub monitor: Option<String>,
    pub label: String,
    pub rect: Rect,
    #[serde(skip_serializing)]
    pub native: Option<Rect>,
    #[serde(skip_serializing)]
    pub desktop: Option<Rect>,
}

pub struct Topology {
    pub tiles: BTreeMap<String, Tile>,
    routing: Layout,
    pub swap: Option<SwapTiles>,
    pub projection: Option<Projection>,
}

#[derive(Default)]
pub struct Projection {
    pub viewers: BTreeMap<String, SwapView>,
    pub cursor: BTreeMap<String, CursorMode>,
}

pub struct SwapTiles {
    pub local: Option<String>,
    pub peer: String,
    pub image: Rect,
}

#[derive(Serialize)]
pub struct Mapping {
    pub sources: BTreeMap<String, String>,
    pub selection: Option<Selection>,
}

impl SwapTiles {
    pub fn cursor(&self, id: Option<&str>, remote: bool) -> CursorMode {
        match id {
            Some(id) if Some(id) == self.local.as_deref() => CursorMode::Video,
            Some(id) if id == self.peer => CursorMode::Local,
            _ if remote => CursorMode::Away,
            _ => CursorMode::Local,
        }
    }
}

pub fn valid(rect: Rect) -> bool {
    (1..=32_768).contains(&rect.width)
        && (1..=32_768).contains(&rect.height)
        && rect.x.abs_diff(0) <= 1_000_000
        && rect.y.abs_diff(0) <= 1_000_000
}

impl Topology {
    pub fn resolve(layout: &Layout, devices: &BTreeMap<String, Device>) -> Self {
        let mut tiles = BTreeMap::new();
        let mut automatic = Vec::new();
        for (name, base) in &layout.displays {
            let Some(device) = devices.get(name) else {
                continue;
            };
            let Some(desktop) = device.bounds.filter(|rect| valid(*rect)) else {
                continue;
            };
            let displays = device
                .displays
                .iter()
                .filter(|d| d.id != crate::swap::VIRTUAL)
                .filter_map(|display| {
                    display
                        .bounds
                        .filter(|rect| valid(*rect))
                        .map(|bounds| (display, bounds))
                })
                .collect::<Vec<_>>();
            let overrides = layout.monitors.get(name).filter(|m| !m.is_empty());
            // Saved monitors are position memory, not input targets.
            // Never insert an absent panel into the live layout.
            if displays.is_empty() {
                continue;
            }
            if displays.len() > 1 || overrides.is_some() {
                // A virtual output above or left changes the desktop origin.
                // Never feed its position back into physical tile placement.
                let physical_x = displays.iter().map(|(_, r)| r.x).min().unwrap();
                let physical_y = displays.iter().map(|(_, r)| r.y).min().unwrap();
                for (display, native) in displays {
                    let id = format!("{name}/{}", display.id);
                    let saved = overrides.and_then(|entries| entries.get(&display.id));
                    let tile = Tile {
                        device: name.clone(),
                        monitor: Some(display.id.clone()),
                        label: format!(
                            "{name} · {}",
                            display.label.split(" · ").next().unwrap_or(&display.label)
                        ),
                        // Translate the OS desktop into layout space. Scaling
                        // its union into a former single screen distorts both
                        // the aspect ratio and the speed of pointer movement.
                        rect: saved.copied().unwrap_or_else(|| Rect {
                            x: base
                                .x
                                .saturating_add(native.x - physical_x)
                                .clamp(-1_000_000, 1_000_000),
                            y: base
                                .y
                                .saturating_add(native.y - physical_y)
                                .clamp(-1_000_000, 1_000_000),
                            ..native
                        }),
                        native: Some(native),
                        desktop: Some(desktop),
                    };
                    if saved.is_some() {
                        tiles.insert(id, tile);
                    } else {
                        automatic.push((id, tile));
                    }
                }
            } else {
                tiles.insert(
                    name.clone(),
                    Tile {
                        device: name.clone(),
                        monitor: None,
                        label: format!(
                            "{name} · {}",
                            displays[0].0.label.split(" · ").next().unwrap_or(name)
                        ),
                        rect: *base,
                        native: Some(displays[0].1),
                        desktop: Some(desktop),
                    },
                );
            }
        }
        // Only newly discovered screens can move automatically. A saved
        // position always wins, even when the peer connects in a different order.
        automatic.sort_by_key(|(_, tile)| {
            let native = tile.native.unwrap();
            (!native.contains(0, 0), native.y, native.x)
        });
        for (id, mut tile) in automatic {
            tile.rect = nearest_free(tile.rect, &tiles);
            tiles.insert(id, tile);
        }
        let routing = Layout {
            video_codec: layout.video_codec,
            configurations: None,
            displays: tiles
                .iter()
                .map(|(id, tile)| (id.clone(), tile.rect))
                .collect(),
            keymap: BTreeMap::new(),
            priority: Vec::new(),
            swap: None,
            monitors: BTreeMap::new(),
        };
        Self {
            tiles,
            routing,
            swap: None,
            projection: None,
        }
    }

    // Both native editors use physical tile IDs as keys and desktop IDs as
    // values. The identity mapping also works when another device is away.
    pub fn mappings(&self, devices: &BTreeMap<String, Device>) -> Vec<Mapping> {
        let original: BTreeMap<_, _> = self
            .tiles
            .keys()
            .map(|id| (id.clone(), id.clone()))
            .collect();
        let mut mappings = vec![Mapping {
            sources: original.clone(),
            selection: None,
        }];
        let screens = self
            .tiles
            .iter()
            .filter_map(|(id, tile)| {
                let device = devices.get(&tile.device)?;
                let display = device.displays.iter().find(|d| {
                    d.id != crate::swap::VIRTUAL && tile.monitor.as_ref().is_none_or(|m| *m == d.id)
                })?;
                Some((id, tile, &display.id, device.platform.as_str()))
            })
            .collect::<Vec<_>>();
        for &(win, pc, win_id, _) in screens.iter().filter(|s| s.3 == "windows") {
            for &(mac, apple, mac_id, _) in screens.iter().filter(|s| s.3 == "mac") {
                let mut sources = original.clone();
                sources.insert(win.clone(), mac.clone());
                sources.insert(mac.clone(), win.clone());
                let pair = Selection {
                    plan: None,
                    windows: pc.device.clone(),
                    windows_display: win_id.clone(),
                    mac: apple.device.clone(),
                    mac_display: mac_id.clone(),
                    mac_destination: None,
                    mac_only: false,
                    enabled: true,
                };
                mappings.push(Mapping {
                    sources,
                    selection: Some(pair.clone()),
                });
                for &(dest, _, dest_id, _) in screens
                    .iter()
                    .filter(|s| s.1.device == apple.device && s.0 != mac)
                {
                    let mut rotation = original.clone();
                    rotation.insert(win.clone(), mac.clone());
                    rotation.insert(mac.clone(), dest.clone());
                    rotation.insert(dest.clone(), win.clone());
                    let rotated = Selection {
                        mac_destination: Some(dest_id.clone()),
                        ..pair.clone()
                    };
                    mappings.push(Mapping {
                        sources: rotation,
                        selection: Some(rotated.clone()),
                    });
                    if mac < dest
                        && !mappings.iter().any(|m| {
                            m.selection.as_ref().is_some_and(|s| {
                                s.mac_only
                                    && s.mac == apple.device
                                    && s.mac_display == *mac_id
                                    && s.mac_destination.as_ref() == Some(dest_id)
                            })
                        })
                    {
                        let mut local = original.clone();
                        local.insert(mac.clone(), dest.clone());
                        local.insert(dest.clone(), mac.clone());
                        mappings.push(Mapping {
                            sources: local,
                            selection: Some(Selection {
                                mac_only: true,
                                ..rotated
                            }),
                        });
                    }
                }
            }
            for (name, device) in devices {
                if device.platform != "mac" || !self.tiles.values().any(|tile| tile.device == *name)
                {
                    continue;
                }
                let mut sources = original.clone();
                sources.insert(win.clone(), format!("{name}/{}", crate::swap::VIRTUAL));
                mappings.push(Mapping {
                    sources,
                    selection: Some(Selection {
                        plan: None,
                        windows: pc.device.clone(),
                        windows_display: win_id.clone(),
                        mac: name.clone(),
                        mac_display: crate::swap::VIRTUAL.into(),
                        mac_destination: None,
                        mac_only: false,
                        enabled: true,
                    }),
                });
            }
        }
        mappings
    }

    // A virtual desktop fills one physical slot without changing the canvas
    // or adding a fourth place for the pointer to travel to.
    pub fn apply_virtual(&mut self, selection: &Selection, mac: &Device, view: Option<&SwapView>) {
        let Some(native) = mac
            .displays
            .iter()
            .find(|d| d.id == crate::swap::VIRTUAL)
            .and_then(|d| d.bounds)
            .filter(|r| valid(*r))
        else {
            return;
        };
        let Some(desktop) = mac.bounds.filter(|r| valid(*r)) else {
            return;
        };
        let Some((id, tile)) = self.tiles.iter_mut().find(|(_, t)| {
            t.device == selection.windows
                && t.monitor
                    .as_ref()
                    .is_none_or(|m| *m == selection.windows_display)
        }) else {
            return;
        };
        tile.device = selection.mac.clone();
        tile.monitor = Some(crate::swap::VIRTUAL.into());
        tile.native = Some(native);
        tile.desktop = Some(desktop);
        if let Some(view) = view {
            self.swap = Some(SwapTiles {
                local: None,
                peer: id.clone(),
                image: view.image_rect(),
            });
        }
    }

    fn mac_target(&self, selection: &Selection) -> Option<String> {
        let dest = selection.mac_destination.as_ref()?;
        self.tiles
            .iter()
            .find(|(_, t)| {
                t.device == selection.mac && t.monitor.as_ref() == Some(dest) && t.native.is_some()
            })
            .map(|(id, _)| id.clone())
    }

    fn move_source(&mut self, id: &str, rect: Rect) {
        self.tiles.get_mut(id).unwrap().rect = rect;
        self.routing.displays.insert(id.to_owned(), rect);
    }

    pub fn apply_local_swap(&mut self, selection: &Selection) {
        let Some(target) = self.mac_target(selection) else {
            return;
        };
        let source = format!("{}/{}", selection.mac, selection.mac_display);
        let Some(rect) = self.tiles.get(&source).map(|t| t.rect) else {
            return;
        };
        self.move_source(&source, self.tiles[&target].rect);
        self.move_source(&target, rect);
    }

    // Exchange the visible positions only. Each tile still knows its
    // owning OS and its original coordinates on that OS's full desktop.
    pub fn apply_swap(&mut self, selection: &Selection, home: &str, view: &SwapView) {
        // Keep the same owner for pointer, clicks and keys when the last
        // non-swapped panel goes offline (e.g. closing a MacBook lid).
        if !view.integrated {
            return;
        }
        let selected = |name: &str| {
            let monitor = if name == selection.windows {
                &selection.windows_display
            } else if name == selection.mac {
                &selection.mac_display
            } else {
                return None;
            };
            self.tiles
                .iter()
                .find(|(_, t)| {
                    t.device == name
                        && t.native.is_some()
                        && t.monitor.as_ref().is_none_or(|id| id == monitor)
                })
                .map(|(id, t)| (id.clone(), t.rect))
        };
        let (Some((local, local_rect)), Some((peer, peer_rect))) =
            (selected(home), selected(&view.peer))
        else {
            return;
        };
        if let Some(dest) = self.mac_target(selection) {
            let (win, mac) = if home == selection.windows {
                (&local, &peer)
            } else {
                (&peer, &local)
            };
            let win_rect = self.tiles[win].rect;
            let mac_rect = self.tiles[mac].rect;
            let dest_rect = self.tiles[&dest].rect;
            self.move_source(mac, win_rect);
            self.move_source(&dest, mac_rect);
            self.move_source(win, dest_rect);
        } else {
            self.move_source(&local, peer_rect);
            self.move_source(&peer, local_rect);
        }
        self.swap = Some(SwapTiles {
            local: Some(local),
            peer,
            image: view.image_rect(),
        });
    }

    // Keep a separate input target for *every physical tile*. Multiple targets
    // may normalize to the same native rectangle, including the virtual Mac.
    pub fn project(
        &mut self,
        selection: &Selection,
        devices: &BTreeMap<String, Device>,
        home: &str,
        view: Option<&SwapView>,
    ) -> bool {
        let Some(plan) = &selection.plan else {
            return false;
        };
        let sources = crate::configurations::assigned(self, Some(selection));
        if !devices.contains_key(&selection.mac) {
            return false;
        }
        let mut updated = self.tiles.clone();
        let mut projection = Projection::default();
        for (id, source) in sources {
            let Some(dest) = updated.get_mut(&id) else {
                return false;
            };
            let host = dest.device.clone();
            let panel = dest.native;
            if let Some(owner) = source.strip_suffix("/@virtual") {
                let Some(device) = devices.get(owner) else {
                    return false;
                };
                let Some(screen) = device
                    .displays
                    .iter()
                    .find(|s| s.id == crate::swap::VIRTUAL)
                else {
                    return false;
                };
                dest.device = owner.to_owned();
                dest.monitor = Some(screen.id.clone());
                dest.native = screen.bounds.filter(|r| valid(*r));
                dest.desktop = device.bounds.filter(|r| valid(*r));
            } else if source != id {
                let Some(original) = self.tiles.get(&source) else {
                    return false;
                };
                dest.device = original.device.clone();
                dest.monitor = original.monitor.clone();
                dest.native = original.native;
                dest.desktop = original.desktop;
            }
            if source != id && (panel.is_none() || dest.native.is_none() || dest.desktop.is_none())
            {
                return false;
            }
            let mode = if host == home && dest.device != home {
                let (Some(view), Some(display)) = (view, panel) else {
                    return false;
                };
                if !view.integrated || view.peer != dest.device {
                    return false;
                }
                projection.viewers.insert(
                    id.clone(),
                    SwapView {
                        display,
                        ..view.clone()
                    },
                );
                CursorMode::Local
            } else if dest.device != home {
                CursorMode::Away
            } else if host != home
                && home == selection.windows
                && !plan.windows_virtual
                && plan.to_windows.is_none()
            {
                // A mirror leaves the real Windows pointer on its own monitor.
                CursorMode::Local
            } else if host != home {
                CursorMode::Video
            } else if source != id {
                CursorMode::Projected
            } else {
                CursorMode::Local
            };
            projection.cursor.insert(id, mode);
        }
        if let Some(view) = view {
            let Some((id, v)) = projection
                .viewers
                .iter()
                .find(|(_, v)| v.display == view.display)
            else {
                return false;
            };
            self.swap = Some(SwapTiles {
                peer: id.clone(),
                image: v.image_rect(),
                local: projection
                    .cursor
                    .iter()
                    .find(|(_, m)| **m == CursorMode::Video)
                    .map(|(id, _)| id.clone())
                    .or_else(|| {
                        updated
                            .iter()
                            .find(|(_, t)| t.device == home)
                            .map(|(id, _)| id.clone())
                    }),
            });
        }
        self.tiles = updated;
        self.projection = Some(projection);
        true
    }

    pub fn viewer(&self, id: &str) -> Option<Rect> {
        if let Some(p) = &self.projection {
            return p.viewers.get(id).map(SwapView::image_rect);
        }
        self.swap
            .as_ref()
            .filter(|pair| pair.peer == id)
            .map(|pair| pair.image)
    }

    pub fn at_native(&self, device: &str, point: (i32, i32)) -> Option<(&str, &Tile)> {
        self.tiles
            .iter()
            .find(|(_, tile)| {
                tile.device == device
                    && tile
                        .native
                        .is_some_and(|rect| rect.contains(point.0, point.1))
            })
            .map(|(id, tile)| (id.as_str(), tile))
    }

    pub fn drag_native(&self, device: &str, previous: Rect, point: (i32, i32)) -> (i32, i32) {
        if self.at_native(device, point).is_some() {
            point
        } else {
            previous.clamp(point.0, point.1)
        }
    }

    pub fn arrangement(&self, device: &str, monitor: &str) -> Option<Rect> {
        self.tiles
            .values()
            .find(|tile| tile.device == device && tile.monitor.as_deref() == Some(monitor))
            .map(|tile| tile.rect)
    }

    pub fn neighbor(
        &self,
        id: &str,
        point: (i32, i32),
        delta: (i32, i32),
        available: impl Fn(&str) -> bool,
    ) -> Option<(&str, i32, i32)> {
        self.routing
            .neighbor(id, point.0, point.1, delta.0, delta.1, |id| {
                let dest = &self.tiles[id];
                dest.native.is_some() && dest.desktop.is_some() && available(&dest.device)
            })
    }

    pub fn overlap(&self) -> Option<(&str, &str)> {
        let mut tiles = self.tiles.values();
        while let Some(a) = tiles.next() {
            if let Some(b) = tiles.clone().find(|b| a.rect.intersects(b.rect)) {
                return Some((&a.label, &b.label));
            }
        }
        None
    }
}

impl Tile {
    pub fn native_point(&self, point: (i32, i32)) -> Option<(i32, i32)> {
        self.native
            .map(|rect| rect.project(self.rect.normalize(point.0, point.1)))
    }

    pub fn normalized_desktop(&self, point: (i32, i32)) -> Position {
        match (self.desktop, self.native_point(point)) {
            (Some(bounds), Some((x, y))) => bounds.normalize(x, y),
            _ => self.rect.normalize(point.0, point.1),
        }
    }
}

fn nearest_free(rect: Rect, tiles: &BTreeMap<String, Tile>) -> Rect {
    let clear = |r: &Rect| valid(*r) && tiles.values().all(|t| !r.intersects(t.rect));
    if clear(&rect) {
        return rect;
    }
    // Search along both axes for the closest clear edge. For example, a
    // newly attached lower display can go just below an intervening PC.
    tiles
        .values()
        .flat_map(|tile| {
            let other = tile.rect;
            [
                Rect {
                    y: other.y.saturating_add(other.height),
                    ..rect
                },
                Rect {
                    y: other.y.saturating_sub(rect.height),
                    ..rect
                },
                Rect {
                    x: other.x.saturating_add(other.width),
                    ..rect
                },
                Rect {
                    x: other.x.saturating_sub(rect.width),
                    ..rect
                },
            ]
        })
        .filter(clear)
        .min_by_key(|r| r.x.abs_diff(rect.x) + r.y.abs_diff(rect.y))
        .unwrap_or(rect)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::Display;

    #[test]
    fn pointer_follows_saved_tiles_and_drag_follows_native_monitors() {
        let layout = Layout::parse(
            br#"{
          "displays": {
            "brick": {"x":1,"y":469,"width":1920,"height":1080},
            "mac": {"x":1,"y":-611,"width":1920,"height":1080}
          },
          "monitors": {"mac": {
            "dell":{"x":1,"y":-611,"width":1920,"height":1080},
            "laptop":{"x":1921,"y":-611,"width":1470,"height":956}
          }}
        }"#,
            "brick",
        )
        .unwrap();
        let dell = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let laptop = Rect {
            x: 212,
            y: 1080,
            width: 1470,
            height: 956,
        };
        let make = |id: &str, bounds| Display {
            id: id.into(),
            label: id.into(),
            bounds: Some(bounds),
            native_id: None,
        };
        let devices = BTreeMap::from([(
            "mac".into(),
            Device {
                region_capture: false,
                platform: "mac".into(),
                can_control: true,
                codec_v1: true,
                windows_virtual_available: false,
                local_swap_active: false,
                shortcut_request: None,
                shortcut_answer: None,
                displays: vec![make("dell", dell), make("laptop", laptop)],
                bounds: Some(Rect {
                    height: 2036,
                    ..dell
                }),
            },
        )]);
        let topology = Topology::resolve(&layout, &devices);
        assert_eq!(topology.overlap(), None);
        let (next, x, y) = topology
            .neighbor("mac/dell", (1920, 0), (1, 0), |_| true)
            .unwrap();
        assert_eq!(next, "mac/laptop");
        assert_eq!(topology.tiles[next].native_point((x, y)).unwrap().0, 212);
        assert!(topology.tiles[next].normalized_desktop((x, y)).y > 32767);
        assert_eq!(topology.drag_native("mac", dell, (700, 1100)), (700, 1100));
        assert_eq!(
            topology.drag_native("mac", dell, (1900, 1100)),
            (1900, 1079)
        );
        assert_eq!(
            topology.at_native("mac", (700, 1100)).unwrap().0,
            "mac/laptop"
        );
    }
}
