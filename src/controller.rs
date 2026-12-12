use crate::{
    input::{Button, Event, F12, Physical, Rect},
    network::Links,
    platform,
    wake::{Packets, Shake},
};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::watch;

#[derive(Deserialize)]
pub struct Layout {
    pub displays: BTreeMap<String, Rect>,
    #[serde(default)]
    pub keymap: BTreeMap<String, BTreeMap<u16, u16>>,
}

impl Layout {
    fn parse(contents: &[u8], home: &str) -> Result<Self> {
        let layout: Self = serde_json::from_slice(contents)?;
        if !layout.displays.contains_key(home) {
            bail!("layout needs a display named {home}");
        }
        for (name, rect) in &layout.displays {
            if !(1..=32_768).contains(&rect.width)
                || !(1..=32_768).contains(&rect.height)
                || !(-1_000_000..=1_000_000).contains(&rect.x)
                || !(-1_000_000..=1_000_000).contains(&rect.y)
            {
                bail!("invalid display dimensions or coordinates for {name}");
            }
        }
        for (a, ar) in &layout.displays {
            for (b, br) in layout.displays.range(a.clone()..) {
                if a != b
                    && ar.x < br.x + br.width
                    && br.x < ar.x + ar.width
                    && ar.y < br.y + br.height
                    && br.y < ar.y + ar.height
                {
                    bail!("displays {a} and {b} overlap");
                }
            }
        }
        Ok(layout)
    }

    pub fn watch(path: &Path, home: &str) -> Result<watch::Receiver<Arc<Self>>> {
        let mut last_contents =
            std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let layout = Arc::new(Self::parse(&last_contents, home)?);
        let (sender, receiver) = watch::channel(layout);
        let path = PathBuf::from(path);
        let home = home.to_owned();
        tokio::spawn(async move {
            let mut refresh = tokio::time::interval(Duration::from_millis(500));
            loop {
                tokio::select! {
                    _ = sender.closed() => break,
                    _ = refresh.tick() => {}
                }
                let Ok(contents) = std::fs::read(&path) else {
                    continue;
                };
                if contents == last_contents {
                    continue;
                }
                last_contents = contents;
                match Self::parse(&last_contents, &home) {
                    Ok(layout) => {
                        if sender.send(Arc::new(layout)).is_err() {
                            break;
                        }
                        eprintln!("reloaded layout from {}", path.display());
                    }
                    Err(error) => eprintln!("keeping previous layout: {error:#}"),
                }
            }
        });
        Ok(receiver)
    }

    fn neighbor<'a>(
        &'a self,
        current: &str,
        x: i32,
        y: i32,
        dx: i32,
        dy: i32,
        available: impl Fn(&str) -> bool,
    ) -> Option<(&'a str, i32, i32)> {
        let rect = self.displays[current];
        let next_x = x.saturating_add(dx);
        let next_y = y.saturating_add(dy);
        let (edge_x, edge_y) = rect.clamp(next_x, next_y);
        let horizontal = next_x != edge_x;
        let vertical = next_y != edge_y;
        if !horizontal && !vertical {
            return None;
        }
        self.displays
            .iter()
            .filter(|(name, _)| name.as_str() != current)
            .filter_map(|(name, target)| {
                let (gap, entry_x, entry_y) =
                    if horizontal && edge_y >= target.y && edge_y < target.y + target.height {
                        if dx > 0 && target.x >= rect.x + rect.width {
                            (target.x - rect.x - rect.width, target.x, edge_y)
                        } else if dx < 0 && target.x + target.width <= rect.x {
                            (
                                rect.x - target.x - target.width,
                                target.x + target.width - 1,
                                edge_y,
                            )
                        } else {
                            return None;
                        }
                    } else if vertical && edge_x >= target.x && edge_x < target.x + target.width {
                        if dy > 0 && target.y >= rect.y + rect.height {
                            (target.y - rect.y - rect.height, edge_x, target.y)
                        } else if dy < 0 && target.y + target.height <= rect.y {
                            (
                                rect.y - target.y - target.height,
                                edge_x,
                                target.y + target.height - 1,
                            )
                        } else {
                            return None;
                        }
                    } else {
                        return None;
                    };
                available(name).then_some((gap, name.as_str(), entry_x, entry_y))
            })
            .min_by_key(|(gap, name, _, _)| (*gap, *name))
            .map(|(_, name, x, y)| (name, x, y))
    }
}

pub struct Controller {
    layout: Arc<Layout>,
    layout_changes: watch::Receiver<Arc<Layout>>,
    home: String,
    current: String,
    point: (i32, i32),
    native: Rect,
    links: Links,
    keys: BTreeSet<u16>,
    buttons: BTreeSet<Button>,
    eat_f12_up: bool,
    shake: Shake,
    wake_packets: Packets,
}

impl Controller {
    pub fn new(
        layout_changes: watch::Receiver<Arc<Layout>>,
        home: String,
        native: Rect,
        links: Links,
        wake_packets: Packets,
    ) -> Self {
        let layout = layout_changes.borrow().clone();
        Self {
            layout,
            layout_changes,
            current: home.clone(),
            home,
            point: (0, 0),
            native,
            links,
            keys: BTreeSet::new(),
            buttons: BTreeSet::new(),
            eat_f12_up: false,
            shake: Shake::default(),
            wake_packets,
        }
    }

    pub fn remote(&self) -> bool {
        self.current != self.home
    }

    pub fn reset(&mut self) {
        if self.remote() {
            self.links.send(&self.current, Event::Leave);
            self.current.clone_from(&self.home);
        }
    }

    pub fn handle(&mut self, physical: Physical) -> bool {
        if self.keys.is_empty()
            && self.buttons.is_empty()
            && self.layout_changes.has_changed().unwrap_or(false)
        {
            self.reset();
            self.layout = self.layout_changes.borrow_and_update().clone();
        }
        if self.remote() && !self.links.online(&self.current) {
            self.reset();
        }
        let event = match physical {
            Physical::CaptureLost => {
                self.reset();
                self.keys.clear();
                self.buttons.clear();
                self.eat_f12_up = false;
                return false;
            }
            Physical::Motion { x, y, dx, dy } => return self.motion(x, y, dx, dy),
            Physical::Key { code: F12, down } if self.remote() || self.eat_f12_up => {
                self.eat_f12_up = down;
                if down {
                    self.reset();
                }
                return true;
            }
            Physical::Key { code, down } => {
                let mapped = self.map_key(code);
                let shared = self
                    .keys
                    .iter()
                    .any(|&held| held != code && self.map_key(held) == mapped);
                if down {
                    self.keys.insert(code);
                } else {
                    self.keys.remove(&code);
                }
                if shared {
                    return self.remote();
                }
                Event::Key { code: mapped, down }
            }
            Physical::UnmappedKey { down } => {
                if down {
                    self.keys.insert(0);
                } else {
                    self.keys.remove(&0);
                }
                return self.remote();
            }
            Physical::Button { button, down } => {
                if down {
                    self.buttons.insert(button);
                } else {
                    self.buttons.remove(&button);
                }
                Event::Button { button, down }
            }
            Physical::Scroll { x, y } => Event::Scroll { x, y },
        };
        self.forward(event)
    }

    fn map_key(&self, code: u16) -> u16 {
        self.layout
            .keymap
            .get(&self.current)
            .and_then(|map| map.get(&code))
            .copied()
            .unwrap_or(code)
    }

    fn forward(&mut self, event: Event) -> bool {
        if !self.remote() {
            return false;
        }
        if self.links.send(&self.current, event) {
            return true;
        }
        self.reset();
        false
    }

    fn motion(&mut self, x: i32, y: i32, dx: i32, dy: i32) -> bool {
        if self.shake.observe(dx, Instant::now()) {
            self.links.wake_all();
            self.wake_packets.send();
        }
        let rect = self.layout.displays[&self.current];
        let (px, py, dx, dy) = if self.remote() {
            (self.point.0, self.point.1, dx, dy)
        } else {
            let (world_x, world_y) = rect.project(self.native.normalize(x, y));
            let edge_dx = if (world_x == rect.x && dx < 0)
                || (world_x == rect.x + rect.width - 1 && dx > 0)
            {
                dx
            } else {
                0
            };
            let edge_dy = if (world_y == rect.y && dy < 0)
                || (world_y == rect.y + rect.height - 1 && dy > 0)
            {
                dy
            } else {
                0
            };
            (world_x, world_y, edge_dx, edge_dy)
        };
        if self.keys.is_empty() && self.buttons.is_empty() {
            let candidate = self.layout.neighbor(&self.current, px, py, dx, dy, |name| {
                name == self.home || self.links.online(name)
            });
            if let Some((next, nx, ny)) = candidate {
                let next = next.to_owned();
                let position = self.layout.displays[&next].normalize(nx, ny);
                if next == self.home {
                    self.reset();
                    platform::warp(self.native.project(position));
                    return true;
                }
                if self.links.send(&next, Event::Enter(position)) {
                    self.reset();
                    self.current = next;
                    self.point = (nx, ny);
                    return true;
                }
            }
        }
        self.point = rect.clamp(px.saturating_add(dx), py.saturating_add(dy));
        self.forward(Event::Move(rect.normalize(self.point.0, self.point.1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn saved_layout_is_delivered_without_recreating_the_controller() {
        let path = std::env::temp_dir().join(format!(
            "okom-layout-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(
            &path,
            r#"{"displays":{"brick":{"x":0,"y":0,"width":100,"height":100}}}"#,
        )
        .unwrap();
        let mut reload = Layout::watch(&path, "brick").unwrap();
        std::fs::write(
            &path,
            r#"{"displays":{"brick":{"x":50,"y":0,"width":100,"height":100}}}"#,
        )
        .unwrap();
        let changed = tokio::time::timeout(Duration::from_secs(2), reload.changed()).await;
        std::fs::remove_file(path).unwrap();
        changed.unwrap().unwrap();
        assert_eq!(reload.borrow().displays["brick"].x, 50);
    }

    #[test]
    fn crossing_uses_shared_edge_and_skips_offline_neighbors() {
        let layout = Layout {
            displays: BTreeMap::from([
                (
                    "home".into(),
                    Rect {
                        x: 0,
                        y: 0,
                        width: 100,
                        height: 100,
                    },
                ),
                (
                    "near".into(),
                    Rect {
                        x: 100,
                        y: 30,
                        width: 30,
                        height: 60,
                    },
                ),
                (
                    "far".into(),
                    Rect {
                        x: 160,
                        y: 30,
                        width: 90,
                        height: 60,
                    },
                ),
            ]),
            keymap: BTreeMap::new(),
        };
        assert_eq!(
            layout.neighbor("home", 99, 55, 2, 0, |_| true),
            Some(("near", 100, 55))
        );
        assert_eq!(
            layout.neighbor("home", 99, 55, 2, 0, |name| name != "near"),
            Some(("far", 160, 55))
        );
        assert_eq!(layout.neighbor("home", 99, 15, 2, 0, |_| true), None);
    }
}
