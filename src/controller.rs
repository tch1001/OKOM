use crate::{
    input::{Button, Event, F12, Physical, Position, Rect},
    network::Links,
    platform,
    swap::SwapView,
    wake::{Packets, Shake},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::watch;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Layout {
    pub displays: BTreeMap<String, Rect>,
    #[serde(default)]
    pub keymap: BTreeMap<String, BTreeMap<u16, u16>>,
    #[serde(default)]
    pub priority: Vec<String>,
    #[serde(default)]
    pub swap: Option<crate::swap::Selection>,
}

impl Layout {
    pub fn validate(&self, home: &str) -> Result<()> {
        let layout = self;
        if !home.is_empty() && !layout.displays.contains_key(home) {
            bail!("layout needs a display named {home}");
        }
        if layout.displays.len() > 32 || layout.keymap.values().any(|keys| keys.len() > 256) {
            bail!("too many displays or keyboard mappings");
        }
        let distinct: BTreeSet<_> = layout.priority.iter().collect();
        if distinct.len() != layout.priority.len()
            || distinct
                .iter()
                .any(|name| !layout.displays.contains_key(*name))
        {
            bail!("controller priority must list each selected device only once");
        }
        if let Some(swap) = &layout.swap {
            if swap.windows == swap.mac
                || !layout.displays.contains_key(&swap.windows)
                || !layout.displays.contains_key(&swap.mac)
                || swap.windows_display.len() > 128
                || swap.mac_display.len() > 128
            {
                bail!("choose two different devices and a display on each");
            }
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
        Ok(())
    }

    pub fn parse(contents: &[u8], home: &str) -> Result<Self> {
        let layout: Self = serde_json::from_slice(contents)?;
        layout.validate(home)?;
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
    swap_changes: watch::Receiver<Option<SwapView>>,
    swap: Option<SwapRouting>,
    election: Option<crate::shared::Shared>,
    cursor_on_video: watch::Sender<bool>,
    shortcut_modifiers: u8,
    eat_swap_shortcut: bool,
    escape_hold: Option<tokio::task::JoinHandle<()>>,
}

struct SwapRouting {
    view: SwapView,
    control_peer: bool,
    entered: bool,
}

impl SwapRouting {
    fn crossing(
        &self,
        layout: &Layout,
        home: &str,
        (x, y): (i32, i32),
        (dx, dy): (i32, i32),
    ) -> Option<(Position, (i32, i32))> {
        let display = self.view.display;
        // A hook can report a proposal beyond the last pixel. Check its origin
        // too, including when the local desktop is on video and entered is false.
        if !self.view.integrated
            || !(self.entered
                || display.contains(x, y)
                || display.contains(x.saturating_sub(dx), y.saturating_sub(dy)))
        {
            return None;
        }
        let peer = self.view.peer.as_str();
        let image = self.view.image_rect();
        let (from, to, source, destination) = if self.control_peer {
            (home, peer, image, display)
        } else {
            (peer, home, display, image)
        };
        let origin = layout.displays[from];
        let (px, py) = origin.project(source.normalize(x, y));
        // A physical push against a clipped Windows cursor can have zero
        // displacement, e.g. after releasing a modifier at the edge. Don't
        // infer a push from parallel motion or a key-triggered position sync.
        let clipped = (dx, dy) == (0, 0) && display.contains(x, y);
        let outward = |p: i32, d: i32, start: i32, size: i32| {
            if p <= start && (d < 0 || clipped) {
                -1
            } else if p >= start + size - 1 && (d > 0 || clipped) {
                1
            } else {
                0
            }
        };
        let ex = outward(x, dx, source.x, source.width);
        let ey = outward(y, dy, source.y, source.height);
        let (_, nx, ny) = layout.neighbor(from, px, py, ex, ey, |name| name == to)?;
        let target = layout.displays[to];
        let (mut lx, mut ly) = destination.project(target.normalize(nx, ny));
        // Land just inside the receiving edge so a repeated coordinate
        // immediately after the warp cannot send us straight back.
        if target.x >= origin.x + origin.width || target.x + target.width <= origin.x {
            lx += ex * 2.min((destination.width - 1) / 2);
        } else {
            ly += ey * 2.min((destination.height - 1) / 2);
        }
        Some((destination.normalize(lx, ly), (lx, ly)))
    }
}

impl Controller {
    pub fn new(
        layout_changes: watch::Receiver<Arc<Layout>>,
        home: String,
        native: Rect,
        links: Links,
        wake_packets: Packets,
        swap_changes: watch::Receiver<Option<SwapView>>,
        election: Option<crate::shared::Shared>,
        cursor_on_video: watch::Sender<bool>,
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
            swap_changes,
            swap: None,
            election,
            cursor_on_video,
            shortcut_modifiers: 0,
            eat_swap_shortcut: false,
            escape_hold: None,
        }
    }

    pub fn remote(&self) -> bool {
        self.current != self.home
    }

    pub fn reset(&mut self) {
        self.cancel_escape_hold();
        self.leave_swapped_peer();
        if self.remote() {
            self.links.send(&self.current, Event::Leave);
            self.current.clone_from(&self.home);
        }
    }

    pub fn handle(&mut self, physical: Physical) -> bool {
        let suppress = self.route_physical(physical);
        let on_video = self
            .swap
            .as_ref()
            .is_some_and(|swap| swap.view.integrated && !swap.control_peer);
        self.cursor_on_video.send_if_modified(|previous| {
            let changed = *previous != on_video;
            *previous = on_video;
            changed
        });
        suppress
    }

    #[cfg(windows)]
    pub fn quiet_window_switching(&self, injected: bool) -> bool {
        if injected {
            return self
                .swap_changes
                .borrow()
                .as_ref()
                .is_some_and(|view| view.integrated);
        }
        self.swap.as_ref().is_some_and(|swap| {
            swap.view.integrated
                && !swap.control_peer
                && platform::cursor_position()
                    .is_some_and(|(x, y)| swap.view.display.contains(x, y))
        })
    }

    fn swap_shortcut(&mut self, physical: &Physical) -> bool {
        if let Physical::CaptureLost = physical {
            self.shortcut_modifiers = 0;
            self.eat_swap_shortcut = false;
        }
        let (Some(shared), Physical::Key { code, down }) = (&self.election, physical) else {
            return false;
        };
        let (code, down) = (*code, *down);
        let bit = match code {
            224 => 1,
            228 => 2,
            226 => 4,
            230 => 8,
            _ => 0,
        };
        if down {
            self.shortcut_modifiers |= bit;
        } else {
            self.shortcut_modifiers &= !bit;
        }
        if code != 67 {
            return false;
        } // USB HID F10.
        if !down {
            return std::mem::take(&mut self.eat_swap_shortcut);
        }
        if self.eat_swap_shortcut {
            return true;
        }
        if self.shortcut_modifiers & 3 == 0 || self.shortcut_modifiers & 12 == 0 {
            return false;
        }
        let shared = shared.clone();
        tokio::spawn(async move {
            if let Err(error) = shared.set_swap(None) {
                eprintln!("toggling display swap: {error:#}");
            }
        });
        self.eat_swap_shortcut = true;
        true
    }

    fn route_physical(&mut self, physical: Physical) -> bool {
        if matches!(
            physical,
            Physical::Key {
                code: 41,
                down: false
            }
        ) {
            self.cancel_escape_hold();
        }
        if self.swap_shortcut(&physical) {
            return true;
        }
        if self
            .election
            .as_ref()
            .is_some_and(|shared| shared.leader(&self.links).as_deref() != Some(self.home.as_str()))
        {
            self.reset();
            if self.swap.take().is_some() {
                self.swap_changes.mark_changed();
            }
            self.keys.clear();
            self.buttons.clear();
            self.eat_f12_up = false;
            return false;
        }
        if self.swap_changes.has_changed().unwrap_or(false) {
            let previous_peer = self.swap.as_ref().map(|swap| swap.view.peer.clone());
            let previous_selection = self.swap.as_ref().map(|swap| swap.control_peer);
            let view = self.swap_changes.borrow_and_update().clone();
            self.reset();
            self.swap = view
                .filter(|view| {
                    view.peer != self.home && self.layout.displays.contains_key(&view.peer)
                })
                .map(|view| SwapRouting {
                    control_peer: if previous_peer.as_deref() == Some(view.peer.as_str()) {
                        previous_selection.unwrap_or(true)
                    } else {
                        true
                    },
                    view,
                    entered: false,
                });
        }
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
        if self.swap.is_some() {
            if let Physical::Key { code: 41, down } = physical {
                if self.swap.as_ref().is_some_and(|swap| !swap.view.integrated) {
                    // The standalone Windows viewer monitors the physical Escape key itself.
                    return false;
                }
                if down {
                    self.start_escape_hold();
                }
            }
            match physical {
                Physical::Motion { x, y, dx, dy } => {
                    self.track_wake(dx);
                    return self.swapped_motion(x, y, Some((dx, dy)));
                }
                Physical::Key { code: F12, down } => {
                    if down && !self.eat_f12_up {
                        self.leave_swapped_peer();
                        if let Some(swap) = &mut self.swap {
                            swap.control_peer = !swap.control_peer;
                        }
                    }
                    self.eat_f12_up = down;
                    return true;
                }
                _ => {
                    if self
                        .swap
                        .as_ref()
                        .is_some_and(|swap| swap.control_peer && !swap.entered)
                        && let Some((x, y)) = platform::cursor_position()
                    {
                        self.swapped_motion(x, y, None);
                    }
                }
            }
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
                    return self.remote() || self.swap.as_ref().is_some_and(|swap| swap.entered);
                }
                Event::Key { code: mapped, down }
            }
            Physical::UnmappedKey { down } => {
                if down {
                    self.keys.insert(0);
                } else {
                    self.keys.remove(&0);
                }
                return self.remote() || self.swap.as_ref().is_some_and(|swap| swap.entered);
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

    fn start_escape_hold(&mut self) {
        if self.escape_hold.is_some() {
            return;
        }
        let Some(shared) = self.election.clone() else {
            return;
        };
        let links = self.links.clone();
        let original_view = self.swap_changes.borrow().clone();
        let mut view = self.swap_changes.clone();
        view.borrow_and_update();
        let selection = shared.profile().layout.swap.clone();
        self.escape_hold = Some(tokio::spawn(async move {
            tokio::select! {
                _ = view.changed() => return,
                _ = tokio::time::sleep(Duration::from_millis(750)) => {}
            }
            if *view.borrow() == original_view
                && shared.leader(&links).as_deref() == Some(shared.home())
                && shared.profile().layout.swap == selection
                && let Err(error) = shared.set_swap(Some(false))
            {
                eprintln!("stopping display swap: {error:#}");
            }
        }));
    }

    fn cancel_escape_hold(&mut self) {
        if let Some(task) = self.escape_hold.take() {
            task.abort();
        }
    }

    fn map_key(&self, code: u16) -> u16 {
        let target = self
            .swap
            .as_ref()
            .filter(|swap| swap.entered)
            .map_or(self.current.as_str(), |swap| swap.view.peer.as_str());
        self.layout
            .keymap
            .get(target)
            .and_then(|map| map.get(&code))
            .copied()
            .unwrap_or(code)
    }

    fn forward(&mut self, event: Event) -> bool {
        if let Some(swap) = &mut self.swap {
            if !swap.entered {
                return false;
            }
            if self.links.send(&swap.view.peer, event) {
                return true;
            }
            swap.entered = false;
            return false;
        }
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
        self.track_wake(dx);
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

    fn track_wake(&mut self, dx: i32) {
        if self.shake.observe(dx, Instant::now()) {
            self.links.wake_all();
            self.wake_packets.send();
        }
    }

    fn leave_swapped_peer(&mut self) {
        if let Some(swap) = &mut self.swap {
            if std::mem::replace(&mut swap.entered, false) {
                self.links.send(&swap.view.peer, Event::Leave);
            }
        }
    }

    fn swapped_motion(&mut self, x: i32, y: i32, delta: Option<(i32, i32)>) -> bool {
        let Some(swap) = &self.swap else { return false };
        // Repeated proposals may both be outside the desktop after a drag or
        // modifier release. The real cursor remains at the last native pixel.
        let (x, y) = self.native.clamp(x, y);
        let view = &swap.view;
        if self.keys.is_empty()
            && self.buttons.is_empty()
            && let Some(delta) = delta
            && let Some((position, landing)) =
                swap.crossing(&self.layout, &self.home, (x, y), delta)
        {
            self.leave_swapped_peer();
            let swap = self.swap.as_mut().unwrap();
            swap.control_peer = !swap.control_peer;
            if swap.control_peer {
                swap.entered = self.links.send(&swap.view.peer, Event::Enter(position));
            }
            platform::warp(landing);
            return true;
        }
        if !swap.control_peer
            || (!view.display.contains(x, y) && (self.buttons.is_empty() || !swap.entered))
        {
            self.leave_swapped_peer();
            return false;
        }
        let position = view.image_rect().normalize(x, y);
        let swap = self.swap.as_mut().unwrap();
        let event = if swap.entered {
            Event::Move(position)
        } else {
            Event::Enter(position)
        };
        swap.entered = self.links.send(&swap.view.peer, event);
        false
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
    fn swapped_vertical_edges_accept_fast_and_clipped_moves_without_bouncing() {
        let layout = Layout::parse(
            br#"{"displays":{
                "BRICK":{"x":1013,"y":469,"width":1920,"height":1080},
                "mac":{"x":1013,"y":-611,"width":1920,"height":1080}
            }}"#,
            "BRICK",
        )
        .unwrap();
        let display = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let mut swap = SwapRouting {
            view: SwapView {
                peer: "mac".into(),
                display,
                image_width: 1920,
                image_height: 1080,
                integrated: true,
            },
            control_peer: false,
            entered: false,
        };

        // Windows is shown on the upper panel. Push down to reach the Mac.
        for (y, dy) in [(1088, 20), (1079, 1), (1079, 0)] {
            let (position, landing) = swap.crossing(&layout, "BRICK", (700, y), (0, dy)).unwrap();
            assert_eq!(landing, (700, 2));
            assert_eq!(display.project(position), landing);
        }
        for (point, delta) in [
            ((700, 1079), (1, 0)),  // sliding along the edge
            ((700, 1079), (0, -1)), // moving inward
            ((700, 1200), (0, 1)),  // motion on another monitor
            ((700, 1077), (0, 0)),  // just landed
        ] {
            assert!(swap.crossing(&layout, "BRICK", point, delta).is_none());
        }

        swap.control_peer = true;
        swap.entered = true;
        assert!(swap.crossing(&layout, "BRICK", (700, 2), (0, 0)).is_none());
        for (y, dy) in [(-8, -20), (0, -1), (0, 0)] {
            let (position, landing) = swap.crossing(&layout, "BRICK", (700, y), (0, dy)).unwrap();
            assert_eq!(landing, (700, 1077));
            assert_eq!(display.project(position), landing);
        }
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
            priority: Vec::new(),
            swap: None,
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
