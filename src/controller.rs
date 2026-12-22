#[cfg(not(test))]
use crate::platform::warp;
use crate::{
    input::{Button, Event, F12, Physical, Position, Rect},
    network::Links,
    platform,
    swap::{CursorMode, SwapView},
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
#[cfg(test)]
use tests::warp;
use tokio::sync::watch;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Layout {
    #[serde(default)]
    pub video_codec: crate::swap::VideoCodec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configurations: Option<crate::configurations::Catalog>,
    pub displays: BTreeMap<String, Rect>,
    #[serde(default)]
    pub keymap: BTreeMap<String, BTreeMap<u16, u16>>,
    #[serde(default)]
    pub priority: Vec<String>,
    #[serde(default)]
    pub swap: Option<crate::swap::Selection>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub monitors: BTreeMap<String, BTreeMap<String, Rect>>,
}

impl Layout {
    pub fn validate(&self, home: &str) -> Result<()> {
        let layout = self;
        if let Some(catalog) = &self.configurations {
            catalog.validate()?;
        }
        if !home.is_empty() && !layout.displays.contains_key(home) {
            bail!("layout needs a display named {home}");
        }
        if layout.displays.len() > 32 || layout.keymap.values().any(|keys| keys.len() > 256) {
            bail!("too many displays or keyboard mappings");
        }
        if !layout.monitors.iter().all(|(device, entries)| {
            layout.displays.contains_key(device)
                && entries.len() <= 32
                && entries.values().all(|rect| crate::topology::valid(*rect))
        }) {
            bail!("invalid monitor arrangement");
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
            if let Some(plan) = &swap.plan {
                plan.validate()?;
            }
            if swap.windows == swap.mac
                || !layout.displays.contains_key(&swap.windows)
                || !layout.displays.contains_key(&swap.mac)
                || swap.windows_display.len() > 128
                || swap.mac_display.len() > 128
                || (swap.mac_display == crate::swap::VIRTUAL && swap.mac_destination.is_some())
                || swap
                    .mac_destination
                    .as_ref()
                    .is_some_and(|id| id.len() > 128 || id == &swap.mac_display)
                || (swap.mac_only && swap.mac_destination.is_none() && swap.plan.is_none())
                || swap
                    .plan
                    .as_ref()
                    .is_some_and(|p| p.mac_only() != swap.mac_only)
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
        // A split device's old rectangle is an anchor, not an occupied screen.
        // The editor checks the active tiles (which can differ from the saved
        // set when a monitor is unplugged) before committing an arrangement.
        let mut singles = layout
            .displays
            .iter()
            .filter(|(name, _)| layout.monitors.get(*name).is_none_or(BTreeMap::is_empty));
        while let Some((a, ar)) = singles.next() {
            for (b, br) in singles.clone() {
                if ar.intersects(*br) {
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

    pub(crate) fn neighbor<'a>(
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
    cursor_mode: watch::Sender<CursorMode>,
    shortcut_modifiers: u8,
    function_down: u32,
    function_consumed: u32,
    escape_hold: Option<tokio::task::JoinHandle<()>>,
    topology: Option<crate::topology::Topology>,
    topology_at: Option<Instant>,
    swap_layout: Option<Layout>,
    active_tile: Option<String>,
    drag_point: Option<(i32, i32)>,
    #[cfg(windows)]
    region: Option<SelectionDrag>,
    #[cfg(windows)]
    region_keys: u8,
    #[cfg(windows)]
    region_button: bool,
}

#[cfg(windows)]
struct SelectionDrag {
    image: Rect,
    anchor: Option<(i32, i32)>,
    clipboard: bool,
}

#[cfg(windows)]
impl SelectionDrag {
    fn finish(&self, point: (i32, i32)) -> Option<Event> {
        let (x, y) = self.anchor?;
        let start = self.image.normalize(x, y);
        let end = self.image.normalize(point.0, point.1);
        (start.x != end.x && start.y != end.y).then_some(Event::Capture {
            start,
            end,
            clipboard: self.clipboard,
        })
    }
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
        cursor_mode: watch::Sender<CursorMode>,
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
            cursor_mode,
            shortcut_modifiers: 0,
            function_down: 0,
            function_consumed: 0,
            escape_hold: None,
            topology: None,
            topology_at: None,
            swap_layout: None,
            active_tile: None,
            drag_point: None,
            #[cfg(windows)]
            region: None,
            #[cfg(windows)]
            region_keys: 0,
            #[cfg(windows)]
            region_button: false,
        }
    }

    pub fn remote(&self) -> bool {
        self.current != self.home
    }

    fn swap_tiles(&self) -> Option<&crate::topology::SwapTiles> {
        self.swap.as_ref()?;
        self.topology.as_ref()?.swap.as_ref()
    }

    fn cursor(&self) -> CursorMode {
        if let Some(projected) = self.topology.as_ref().and_then(|t| t.projection.as_ref()) {
            return self
                .active_tile
                .as_ref()
                .and_then(|id| projected.cursor.get(id))
                .copied()
                .unwrap_or(if self.remote() {
                    CursorMode::Away
                } else {
                    CursorMode::Local
                });
        }
        if let Some(s) = self
            .layout
            .swap
            .as_ref()
            .filter(|s| s.enabled && s.mac == self.home)
        {
            if s.mac_only && self.remote() {
                return CursorMode::Away;
            }
            if !s.mac_only
                && !self.remote()
                && s.mac_destination.is_some()
                && let (Some(id), Some(pair)) = (self.active_tile.as_ref(), self.swap_tiles())
                && pair.local.as_ref() != Some(id)
            {
                return CursorMode::Projected;
            }
        }
        if let Some(pair) = self.swap_tiles() {
            pair.cursor(self.active_tile.as_deref(), self.remote())
        } else if self
            .swap
            .as_ref()
            .is_some_and(|swap| swap.view.integrated && !swap.control_peer)
        {
            CursorMode::Video
        } else if self.remote() {
            CursorMode::Away
        } else {
            CursorMode::Local
        }
    }

    #[cfg(windows)]
    pub fn park_cursor(&self) -> bool {
        // Remote input on a locally displayed stream still uses the real
        // cursor. Park it only when movement comes from relative deltas.
        self.remote()
            && self
                .swap_tiles()
                .is_none_or(|pair| self.active_tile.as_ref() != Some(&pair.peer))
    }

    #[cfg(windows)]
    pub fn hide_host_cursor(&self) -> bool {
        self.park_cursor() || self.cursor() == CursorMode::Video
    }

    #[cfg(windows)]
    pub fn stream_cursor(&self) -> bool {
        self.cursor() == CursorMode::Video
            || (!self.remote()
                && self.layout.swap.as_ref().is_some_and(|s| {
                    s.enabled
                        && s.windows == self.home
                        && s.plan.as_ref().is_some_and(|p| {
                            !p.windows_virtual
                                && p.to_windows.is_none()
                                && !p.from_windows.is_empty()
                        })
                }))
    }

    #[cfg(windows)]
    pub fn check_hidden_cursor(&mut self) -> bool {
        // No new mouse event is guaranteed on disconnect or viewer shutdown.
        self.refresh_topology();
        let disconnected = self.remote() && !self.links.online(&self.current);
        let viewer_gone = self.swap.as_ref().is_some_and(|s| {
            !self.links.online(&s.view.peer) || self.swap_changes.borrow().as_ref() != Some(&s.view)
        });
        let demoted = self
            .election
            .as_ref()
            .is_some_and(|s| s.leader(&self.links).as_deref() != Some(self.home.as_str()));
        if disconnected || viewer_gone || demoted {
            self.reset();
            if self.swap.take().is_some() {
                self.swap_changes.mark_changed();
            }
            self.topology_at = None;
            self.cursor_mode.send_replace(CursorMode::Local);
            return false;
        }
        self.hide_host_cursor()
    }

    pub fn reset(&mut self) {
        #[cfg(windows)]
        self.cancel_region();
        self.active_tile = None;
        self.drag_point = None;
        self.leave_swapped_peer();
        if self.remote() {
            self.links.send(&self.current, Event::Leave);
            self.current.clone_from(&self.home);
        }
    }

    pub fn handle(&mut self, physical: Physical) -> bool {
        let suppress = self.route_physical(physical);
        let mode = self.cursor();
        self.cursor_mode.send_if_modified(|previous| {
            let changed = *previous != mode;
            *previous = mode;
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
                && self.cursor() == CursorMode::Video
                && platform::cursor_position()
                    .is_some_and(|(x, y)| swap.view.display.contains(x, y))
        })
    }

    fn swap_shortcut(&mut self, physical: &Physical) -> bool {
        if let Physical::CaptureLost = physical {
            self.shortcut_modifiers = 0;
            self.function_down = 0;
            self.function_consumed = 0;
        }
        let (Some(shared), Physical::Key { code, down }) = (&self.election, physical) else {
            return false;
        };
        let (code, down) = (*code, *down);
        if (224..=231).contains(&code) {
            let bit = 1 << (code - 224);
            if down {
                self.shortcut_modifiers |= bit;
            } else {
                self.shortcut_modifiers &= !bit;
            }
            return false;
        }
        let number = match code {
            58..=68 => (code - 57) as u8,
            104..=115 => (code - 91) as u8,
            _ => return false, // F12 and Escape always retain their own handlers.
        };
        // Preserve the initial decision for repeats and release, even if the
        // preset or the keyboard's destination changes while the key is down.
        let bit = 1 << number;
        let consumed = self.function_consumed & bit != 0;
        if !down {
            self.function_down &= !bit;
            self.function_consumed &= !bit;
            return consumed;
        }
        if self.function_down & bit != 0 {
            return consumed;
        }
        self.function_down |= bit;
        if self.shortcut_modifiers == 0 {
            // Record on the local keyboard or the keyboard controlling the
            // editor over OKOM. Never trigger an existing binding while learning.
            let token = shared.device().shortcut_request.or_else(|| {
                if !self.remote() {
                    return None;
                }
                self.links
                    .devices()
                    .get(&self.current)?
                    .shortcut_request
                    .clone()
            });
            if let Some(token) = token.filter(|t| crate::editor::valid_token(t)) {
                shared.record_shortcut(token, number);
            } else if let Some(id) = shared
                .profile()
                .layout
                .configurations
                .as_ref()
                .and_then(|book| book.shortcut_target(number))
            {
                shared.request_preset(id);
            } else {
                return false;
            }
        } else if number == 10
            && self.shortcut_modifiers & 0x11 != 0
            && self.shortcut_modifiers & 0x44 != 0
        {
            let shared = shared.clone();
            tokio::spawn(async move {
                if let Err(error) = shared.set_swap(None) {
                    eprintln!("toggling display swap: {error:#}");
                }
            });
        } else {
            return false;
        }
        self.function_consumed |= bit;
        true
    }

    #[cfg(windows)]
    fn cancel_region(&mut self) {
        if self.region.take().is_some() {
            platform::selection_overlay(None, None);
        }
    }

    // The underlying screen on the Mac may be covered by our Windows
    // viewer. Select on the visible picture and crop the clean Mac frame.
    // A drag here must never click an app or cross to another monitor.
    #[cfg(windows)]
    fn select_region(&mut self, physical: &Physical) -> Option<bool> {
        if let Physical::Key {
            code: code @ (33 | 41),
            down,
        } = *physical
        {
            let bit = if code == 33 { 1 } else { 2 };
            if self.region_keys & bit != 0 {
                if !down {
                    self.region_keys &= !bit;
                }
                return Some(true);
            }
            if down && code == 41 && self.region.is_some() {
                self.cancel_region();
                self.region_keys |= bit;
                return Some(true);
            }
            if down
                && code == 33
                && self.buttons.is_empty()
                && self.remote()
                && let Some(swap) = &self.swap
                && swap.view.integrated
                && swap.view.peer == self.current
                && let Some(image) = self.topology.as_ref()?.viewer(self.active_tile.as_deref()?)
            {
                let held = |left| {
                    self.keys.iter().any(|&k| {
                        let mapped = self.map_key(k);
                        mapped == left || mapped == left + 4
                    })
                };
                if held(227) && held(225) && !held(226) && self.links.region_capture(&self.current)
                {
                    self.region = Some(SelectionDrag {
                        image,
                        anchor: None,
                        clipboard: held(224),
                    });
                    self.region_keys |= bit;
                    platform::selection_overlay(Some(image), None);
                    return Some(true);
                }
            }
        }
        if matches!(physical, Physical::CaptureLost) {
            self.region_keys = 0;
            self.region_button = false;
        }
        if matches!(
            physical,
            Physical::Button {
                button: Button::Left,
                down: false
            }
        ) && std::mem::take(&mut self.region_button)
        {
            if let Some(region) = &self.region
                && let Some(point) = platform::cursor_position()
                && let Some(event) = region.finish(point)
            {
                self.links.send(&self.current, event);
            }
            self.cancel_region();
            return Some(true);
        }
        let region = self.region.as_mut()?;
        match *physical {
            Physical::Motion { x, y, .. } => {
                if !region.image.contains(x, y) {
                    warp(region.image.clamp(x, y));
                    return Some(true);
                }
                Some(false)
            }
            Physical::Button {
                button: Button::Left,
                down: true,
            } => {
                self.region_button = true;
                if let Some((x, y)) = platform::cursor_position() {
                    region.anchor = Some(region.image.clamp(x, y));
                    platform::selection_overlay(Some(region.image), region.anchor);
                }
                Some(true)
            }
            Physical::Button { .. } | Physical::Scroll { .. } => Some(true),
            Physical::Key {
                code: 224..=231, ..
            } => None,
            _ => {
                self.cancel_region();
                None
            }
        }
    }

    fn route_physical(&mut self, physical: Physical) -> bool {
        // A local emergency stop must work on either keyboard, during
        // startup, and across focus, display and input-owner changes.
        match physical {
            Physical::Key { code: 41, down } => self.escape_button(down),
            Physical::CaptureLost => self.cancel_escape_hold(),
            _ => {}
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
                self.topology_at = None;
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
            self.topology_at = None;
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
            self.topology_at = None;
        }
        if self.remote() && !self.links.online(&self.current) {
            self.reset();
        }
        // A click or a key can be the first event after a hot unplug.
        self.refresh_topology();
        if self.swap.is_some() {
            if let Physical::Key { code: 41, .. } = physical
                && self.swap.as_ref().is_some_and(|swap| !swap.view.integrated)
            {
                return false;
            }
            if self.swap_tiles().is_some() {
                if let Physical::Key { code: F12, down } = physical {
                    if down && !self.eat_f12_up {
                        let pair = self.swap_tiles().unwrap();
                        let target = if self.current == self.home {
                            pair.peer.clone()
                        } else {
                            pair.local.clone().unwrap_or_else(|| pair.peer.clone())
                        };
                        let rect = self.topology.as_ref().unwrap().tiles[&target].rect;
                        self.enter_tile(
                            target,
                            (rect.x + rect.width / 2, rect.y + rect.height / 2),
                            true,
                        );
                    }
                    self.eat_f12_up = down;
                    return true;
                }
                if self.active_tile.is_none() && !matches!(physical, Physical::CaptureLost) {
                    let position = match physical {
                        Physical::Motion { x, y, .. } => Some(self.native.clamp(x, y)),
                        _ => platform::cursor_position(),
                    };
                    if let Some(position) = position {
                        self.start_swap_tile(position);
                    }
                }
                // Continue through normal per-monitor routing for motion,
                // keys, scrolling and native drags on the current desktop.
            } else {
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
        }
        #[cfg(windows)]
        if let Some(suppress) = self.select_region(&physical) {
            return suppress;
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

    pub fn escape_button(&mut self, down: bool) {
        if !down {
            self.cancel_escape_hold();
            return;
        }
        if self.escape_hold.is_some() {
            return;
        }
        let Some(shared) = self.election.clone() else {
            return;
        };
        // Check at expiry, including a preset still starting on the peer.
        self.escape_hold = Some(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(750)).await;
            shared.take_preset();
            if let Err(error) = shared.stop_local_swap() {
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
        if self.swap_tiles().is_none()
            && let Some(swap) = &mut self.swap
        {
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

    fn refresh_topology(&mut self) {
        if let Some(shared) = &self.election
            && self
                .topology_at
                .is_none_or(|at| at.elapsed() >= Duration::from_millis(100))
        {
            let mut devices = self.links.devices();
            let device = shared.device();
            if let Some(native) = device.bounds {
                self.native = native;
            }
            devices.insert(self.home.clone(), device);
            let mut topology = crate::topology::Topology::resolve(&self.layout, &devices);
            // The helper lease may outlive an unplug by a few seconds. Do
            // not keep sending clicks to a stale viewer in that interval.
            if self.swap.as_ref().is_some_and(|s| s.view.integrated)
                && self
                    .layout
                    .swap
                    .as_ref()
                    .is_some_and(|s| !s.enabled || !s.available(&devices))
            {
                self.reset();
                self.swap = None;
                // A display enumeration during a Space change may be
                // incomplete for one poll. Retry even if the lease and
                // viewer dimensions are unchanged when it returns.
                self.swap_changes.mark_changed();
                self.cursor_mode.send_replace(CursorMode::Local);
            }
            self.swap_layout = self.layout.swap.as_ref().map(|swap| {
                let mut arrangement = (*self.layout).clone();
                for (device, monitor) in [
                    (&swap.windows, &swap.windows_display),
                    (&swap.mac, &swap.mac_display),
                ] {
                    if let Some(rect) = topology.arrangement(device, monitor) {
                        arrangement.displays.insert(device.clone(), rect);
                    }
                }
                arrangement
            });
            if let Some(s) = self
                .layout
                .swap
                .as_ref()
                .filter(|s| s.enabled && s.plan.is_some() && s.available(&devices))
            {
                let view = self.swap.as_ref().map(|s| &s.view).filter(|v| v.integrated);
                let ready = devices.get(&s.mac).is_some_and(|mac| mac.local_swap_active);
                if (view.is_some() || ready) && (self.home == s.mac || self.home == s.windows) {
                    topology.project(s, &devices, &self.home, view);
                }
            } else if let Some(s) = self.layout.swap.as_ref().filter(|s| {
                s.enabled
                    && s.plan.is_none()
                    && s.mac_display == crate::swap::VIRTUAL
                    && s.available(&devices)
            }) {
                if let Some(mac) = devices.get(&s.mac) {
                    let view = self
                        .swap
                        .as_ref()
                        .map(|swap| &swap.view)
                        .filter(|v| v.integrated && v.peer == s.mac);
                    if self.home == s.mac || (self.home == s.windows && view.is_some()) {
                        topology.apply_virtual(s, mac, view);
                    }
                }
            } else if let Some(selection) =
                self.layout.swap.as_ref().filter(|s| {
                    s.enabled && s.plan.is_none() && s.mac_only && s.available(&devices)
                })
            {
                if devices
                    .get(&selection.mac)
                    .is_some_and(|d| d.local_swap_active)
                {
                    topology.apply_local_swap(selection);
                }
            } else if let (Some(selection), Some(swap)) = (&self.layout.swap, &self.swap) {
                topology.apply_swap(selection, &self.home, &swap.view);
            }
            if self.swap_tiles().is_some() != topology.swap.is_some()
                || self
                    .topology
                    .as_ref()
                    .is_some_and(|t| t.projection.is_some())
                    != topology.projection.is_some()
                || self.active_tile.as_ref().is_some_and(|id| {
                    !topology
                        .tiles
                        .get(id)
                        .is_some_and(|t| t.device == self.current && t.native.is_some())
                })
            {
                self.reset();
                self.cursor_mode.send_replace(CursorMode::Local);
            }
            // Even an empty or one-panel live topology is authoritative.
            // Falling back to the saved device anchors would revive an
            // unplugged screen as soon as the last extra monitor disappears.
            self.topology = Some(topology);
            self.topology_at = Some(Instant::now());
        }
    }

    fn motion(&mut self, x: i32, y: i32, dx: i32, dy: i32) -> bool {
        self.track_wake(dx);
        if self.topology.is_some() {
            return self.monitor_motion((x, y), (dx, dy));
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
                    warp(self.native.project(position));
                    return true;
                }
                if self.links.send(&next, Event::enter(position)) {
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

    fn start_swap_tile(&mut self, actual: (i32, i32)) {
        let topology = self.topology.as_ref().unwrap();
        if let Some(projected) = &topology.projection
            && let Some((id, view)) = projected
                .viewers
                .iter()
                .find(|(_, v)| v.display.contains(actual.0, actual.1))
        {
            let point = topology.tiles[id]
                .rect
                .project(view.image_rect().normalize(actual.0, actual.1));
            self.enter_tile(id.clone(), point, false);
            return;
        }
        let pair = topology.swap.as_ref().unwrap();
        if self
            .swap
            .as_ref()
            .unwrap()
            .view
            .display
            .contains(actual.0, actual.1)
        {
            let point = topology.tiles[&pair.peer]
                .rect
                .project(pair.image.normalize(actual.0, actual.1));
            self.enter_tile(pair.peer.clone(), point, false);
        } else if let Some((id, _)) = topology.at_native(&self.home, actual) {
            self.active_tile = Some(id.to_owned());
        }
    }

    fn enter_tile(&mut self, next: String, point: (i32, i32), reposition: bool) -> bool {
        let topology = self.topology.as_ref().unwrap();
        let tile = &topology.tiles[&next];
        let device = tile.device.clone();
        let position = tile.normalized_desktop(point);
        let landing = if device == self.home {
            Some(
                tile.native_point(point)
                    .unwrap_or_else(|| self.native.project(position)),
            )
        } else {
            // Enter is reliable and advances the motion epoch, even between
            // two monitors on one peer. Late samples cannot undo the crossing.
            if !self.links.send(&device, Event::enter_desktop(position)) {
                return false;
            }
            topology
                .viewer(&next)
                .map(|image| image.project(tile.rect.normalize(point.0, point.1)))
        };
        if device != self.current {
            self.reset();
            self.current = device;
        }
        self.active_tile = Some(next);
        self.point = point;
        self.drag_point = None;
        if reposition && let Some(landing) = landing {
            warp(landing);
        }
        true
    }

    fn monitor_motion(&mut self, actual: (i32, i32), delta: (i32, i32)) -> bool {
        let topology = self.topology.as_ref().unwrap();
        let local = self.current == self.home;
        let held = !self.buttons.is_empty();
        let previously = (
            actual.0.saturating_sub(delta.0),
            actual.1.saturating_sub(delta.1),
        );
        let active = self.active_tile.as_deref().and_then(|id| {
            let (id, tile) = topology.tiles.get_key_value(id)?;
            (tile.device == self.current).then_some((id.as_str(), tile))
        });
        let from = if local && held {
            topology.at_native(&self.home, actual).or(active)
        } else if local {
            active
                .filter(|(_, tile)| {
                    tile.native.is_some_and(|rect| {
                        rect.contains(previously.0, previously.1)
                            || rect.contains(actual.0, actual.1)
                    })
                })
                .or_else(|| topology.at_native(&self.home, previously))
                .or_else(|| topology.at_native(&self.home, actual))
        } else {
            active.or_else(|| {
                topology
                    .tiles
                    .iter()
                    .find(|(_, tile)| {
                        tile.device == self.current
                            && tile.rect.contains(self.point.0, self.point.1)
                    })
                    .or_else(|| {
                        topology
                            .tiles
                            .iter()
                            .find(|(_, tile)| tile.device == self.current)
                    })
                    .map(|(id, tile)| (id.as_str(), tile))
            })
        };
        let Some((id, tile)) = from else {
            self.reset();
            return false;
        };
        if self.active_tile.as_deref() != Some(id) {
            self.active_tile = Some(id.to_owned());
        }
        let viewer = topology.viewer(id);

        if held {
            if local {
                return false;
            }
            if let (Some(native), Some(desktop)) = (tile.native, tile.desktop) {
                let previous = self
                    .drag_point
                    .or_else(|| tile.native_point(self.point))
                    .unwrap();
                let desired = (
                    previous.0.saturating_add(delta.0),
                    previous.1.saturating_add(delta.1),
                );
                let physical = actual;
                let actual = topology.drag_native(&self.current, native, desired);
                let (to, screen) = if native.contains(actual.0, actual.1) {
                    (id, tile)
                } else {
                    topology
                        .at_native(&self.current, actual)
                        .unwrap_or((id, tile))
                };
                self.drag_point = Some(actual);
                self.active_tile = Some(to.to_owned());
                self.point = screen.rect.project(
                    screen
                        .native
                        .unwrap_or(native)
                        .normalize(actual.0, actual.1),
                );
                let landing = topology
                    .viewer(to)
                    .map(|image| image.project(screen.rect.normalize(self.point.0, self.point.1)));
                let sent = self.forward(Event::Move(desktop.normalize(actual.0, actual.1)));
                if let Some(landing) = landing {
                    if landing == physical && viewer.is_some() {
                        return false;
                    }
                    warp(landing);
                }
                return sent;
            }
        }
        self.drag_point = None;
        let (point, delta) = if local || viewer.is_some() {
            let native = viewer.or(tile.native).unwrap_or(self.native);
            let point = tile.rect.project(native.normalize(actual.0, actual.1));
            (point, edge_motion(native, actual, delta))
        } else {
            (tile.rect.clamp(self.point.0, self.point.1), delta)
        };
        if !held
            && self.keys.is_empty()
            && let Some((next, x, y)) = topology.neighbor(id, point, delta, |name| {
                name == self.home || self.links.online(name)
            })
        {
            let target = &topology.tiles[next];
            let inset = |value, start, length, step| {
                if length <= 2 {
                    value
                } else if step > 0 && value == start {
                    value + 1
                } else if step < 0 && value == start + length - 1 {
                    value - 1
                } else {
                    value
                }
            };
            let x = inset(x, target.rect.x, target.rect.width, delta.0);
            let y = inset(y, target.rect.y, target.rect.height, delta.1);
            return self.enter_tile(next.to_owned(), (x, y), true);
        }
        if viewer.is_some() {
            // The pointer rendered over the local video tracks the OS cursor;
            // only the peer needs the full-desktop translated coordinates.
            self.point = point;
            let display = topology
                .projection
                .as_ref()
                .and_then(|p| p.viewers.get(id))
                .unwrap_or(&self.swap.as_ref().unwrap().view)
                .display;
            self.forward(Event::Move(tile.normalized_desktop(point)));
            if !display.contains(actual.0, actual.1) {
                warp(display.clamp(actual.0, actual.1));
                return true;
            }
            return false;
        }
        if local {
            let native = tile.native.unwrap_or(self.native);
            if !native.contains(actual.0, actual.1) {
                warp(native.clamp(actual.0, actual.1));
                return true;
            }
            return false;
        }
        self.point = tile.rect.clamp(
            point.0.saturating_add(delta.0),
            point.1.saturating_add(delta.1),
        );
        self.forward(Event::Move(tile.normalized_desktop(self.point)))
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
            && let Some((position, landing)) = swap.crossing(
                self.swap_layout.as_ref().unwrap_or(&self.layout),
                &self.home,
                (x, y),
                delta,
            )
        {
            self.leave_swapped_peer();
            let swap = self.swap.as_mut().unwrap();
            swap.control_peer = !swap.control_peer;
            if swap.control_peer {
                swap.entered = self.links.send(&swap.view.peer, Event::enter(position));
            }
            warp(landing);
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
            Event::enter(position)
        };
        swap.entered = self.links.send(&swap.view.peer, event);
        false
    }
}

fn edge_motion(native: Rect, (x, y): (i32, i32), (dx, dy): (i32, i32)) -> (i32, i32) {
    let outward = |value: i32, start: i32, length: i32, delta: i32, across: i32| {
        if value <= start && (delta < 0 || delta == 0 && across == 0) {
            -1
        } else if value >= start + length - 1 && (delta > 0 || delta == 0 && across == 0) {
            1
        } else {
            0
        }
    };
    (
        outward(x, native.x, native.width, dx, dy),
        outward(y, native.y, native.height, dy, dx),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    thread_local! {
        static WARP: std::cell::Cell<Option<(i32,i32)>> = const { std::cell::Cell::new(None) };
    }
    pub(super) fn warp(point: (i32, i32)) {
        WARP.set(Some(point));
    }

    #[test]
    #[cfg(windows)]
    fn normal_remote_cursor_hides_and_returns_on_disconnect_or_f12() {
        let layout = Layout::parse(
            br#"{"displays":{
            "brick":{"x":0,"y":0,"width":500,"height":500},
            "mac":{"x":500,"y":0,"width":500,"height":500}
        }}"#,
            "brick",
        )
        .unwrap();
        let native = layout.displays["brick"];
        let (links, _rx) = Links::test_peer("mac");
        let (cursor, mode) = watch::channel(CursorMode::Local);
        let mut c = Controller::new(
            watch::channel(Arc::new(layout)).1,
            "brick".into(),
            native,
            links,
            Packets::load(std::path::Path::new("target/unused-wake-test")).unwrap(),
            watch::channel(None).1,
            None,
            cursor,
        );
        assert!(!c.hide_host_cursor());
        let enter = || Physical::Motion {
            x: 499,
            y: 180,
            dx: 1,
            dy: 0,
        };
        assert!(c.handle(enter()));
        assert_eq!(*mode.borrow(), CursorMode::Away);
        assert!(c.check_hidden_cursor());
        c.handle(Physical::Key {
            code: F12,
            down: true,
        });
        c.handle(Physical::Key {
            code: F12,
            down: false,
        });
        assert!(!c.hide_host_cursor());
        assert_eq!(*mode.borrow(), CursorMode::Local);
        assert!(c.handle(enter()));
        assert!(c.hide_host_cursor());
        c.links = Links::default();
        assert!(!c.check_hidden_cursor());
        assert_eq!(*mode.borrow(), CursorMode::Local);
        assert!(!c.remote());
    }

    #[test]
    fn swapped_stack_routes_viewer_laptop_and_projected_windows() {
        exercise_stacked_swap(false, false);
        exercise_stacked_swap(true, false);
    }

    #[test]
    fn swapped_pair_keeps_keys_and_pointer_together_with_lid_closed() {
        exercise_stacked_swap(false, true);
        exercise_stacked_swap(true, true);
    }

    #[cfg(windows)]
    #[test]
    fn region_normalizes_reverse_drag_and_clips_to_letterbox() {
        let image = Rect {
            x: -1920,
            y: 120,
            width: 1920,
            height: 840,
        };
        let mut drag = SelectionDrag {
            image,
            anchor: None,
            clipboard: true,
        };
        assert!(drag.finish((0, 0)).is_none());
        drag.anchor = Some((-1, 959));
        assert!(drag.finish((-1, 400)).is_none());
        let capture = drag.finish((-2000, 0)).unwrap();
        let wire = serde_json::to_vec(&capture).unwrap();
        assert!(wire.len() < 512);
        let Event::Capture {
            start,
            end,
            clipboard,
        } = serde_json::from_slice(&wire).unwrap()
        else {
            panic!("expected a region capture");
        };
        assert_eq!((start.x, start.y), (65535, 65535));
        assert_eq!((end.x, end.y), (0, 0));
        assert!(clipboard);
    }

    fn exercise_stacked_swap(named: bool, closed: bool) {
        let mut layout = Layout::parse(
            br#"{
            "displays": {
                "brick": {"x":1,"y":-39,"width":1920,"height":1080},
                "mac": {"x":1,"y":-611,"width":1920,"height":1080}
            },
            "monitors": {"mac":{
                "dell": {"x":1,"y":-1119,"width":1920,"height":1080},
                "laptop": {"x":230,"y":1041,"width":1470,"height":956}
            }},
            "swap":{"windows":"brick","mac":"mac","windows_display":"win","mac_display":"dell"}
        }"#,
            "brick",
        )
        .unwrap();
        let devices:BTreeMap<String,crate::shared::Device> = serde_json::from_str(r#"{
            "brick":{"platform":"windows","can_control":true,
                "bounds":{"x":0,"y":0,"width":1920,"height":1080},
                "displays":[{"id":"win","label":"Windows","bounds":{"x":0,"y":0,"width":1920,"height":1080}}]},
            "mac":{"platform":"mac","can_control":true,
                "bounds":{"x":0,"y":0,"width":1920,"height":2036},
                "displays":[
                    {"id":"laptop","label":"Built-in","bounds":{"x":212,"y":1080,"width":1470,"height":956}},
                    {"id":"dell","label":"Dell","bounds":{"x":0,"y":0,"width":1920,"height":1080}}
                ]}
        }"#).unwrap();
        let display = devices["brick"].bounds.unwrap();
        let desktop = if closed {
            display
        } else {
            devices["mac"].bounds.unwrap()
        };
        let view = SwapView {
            peer: "mac".into(),
            display,
            image_width: 1920,
            image_height: 1080,
            integrated: true,
        };
        let mut topology = crate::topology::Topology::resolve(&layout, &devices);
        let mappings = topology.mappings(&devices);
        assert_eq!(mappings.len(), 7);
        let extension = mappings
            .iter()
            .find(|m| m.sources["brick"] == "mac/@virtual")
            .unwrap();
        let mut extended = devices.clone();
        let mac = extended.get_mut("mac").unwrap();
        let mut extra = mac.displays[1].clone();
        extra.id = crate::swap::VIRTUAL.into();
        extra.bounds.as_mut().unwrap().x = 1920;
        mac.displays.push(extra);
        mac.bounds.as_mut().unwrap().width = 3840;
        let mut three = crate::topology::Topology::resolve(&layout, &extended);
        assert_eq!(three.tiles.len(), 3);
        three.apply_virtual(
            extension.selection.as_ref().unwrap(),
            &extended["mac"],
            Some(&view),
        );
        assert_eq!(three.tiles["brick"].device, "mac");
        assert_eq!(three.tiles["brick"].native_point((1, -39)), Some((1920, 0)));
        assert_eq!(three.viewer("brick"), Some(display));
        assert_eq!(
            three
                .neighbor("brick", (700, 1040), (0, 2), |_| true)
                .unwrap()
                .0,
            "mac/laptop"
        );
        for option in mappings
            .iter()
            .filter(|m| m.sources["brick"] != "mac/@virtual")
        {
            let mut routed = crate::topology::Topology::resolve(&layout, &devices);
            if let Some(selection) = &option.selection {
                if selection.mac_only {
                    routed.apply_local_swap(selection);
                } else {
                    routed.apply_swap(selection, "brick", &view);
                }
            }
            for (monitor, source) in &option.sources {
                assert_eq!(routed.tiles[source].rect, topology.tiles[monitor].rect);
            }
        }
        let mut four = devices.clone();
        let pc = four.get_mut("brick").unwrap();
        let mut extra = pc.displays[0].clone();
        extra.id = "win2".into();
        extra.bounds.as_mut().unwrap().x = 1920;
        pc.displays.push(extra);
        pc.bounds.as_mut().unwrap().width = 3840;
        let four_tiles = crate::topology::Topology::resolve(&layout, &four);
        assert_eq!(four_tiles.tiles.len(), 4);
        assert!(
            four_tiles
                .mappings(&four)
                .iter()
                .any(|m| m.sources["mac/laptop"] == "brick/win2")
        );
        let mut devices = devices;
        if closed {
            let mac = devices.get_mut("mac").unwrap();
            mac.displays.retain(|d| d.id == "dell");
            mac.bounds = Some(desktop);
            topology = crate::topology::Topology::resolve(&layout, &devices);
            assert_eq!(topology.tiles.len(), 2);
        }
        if named {
            let swap = layout.swap.as_mut().unwrap();
            swap.plan = Some(crate::swap::Plan {
                windows_virtual: false,
                from_windows: vec!["dell".into()],
                to_windows: Some("dell".into()),
                local: BTreeMap::new(),
            });
            assert!(topology.project(swap, &devices, "brick", Some(&view)));
        } else {
            topology.apply_swap(layout.swap.as_ref().unwrap(), "brick", &view);
        }
        let (links, recv) = Links::test_peer("mac");
        let (_, layout_rx) = watch::channel(Arc::new(layout));
        let (_, view_rx) = watch::channel(Some(view.clone()));
        let (cursor_tx, cursor) = watch::channel(CursorMode::Local);
        let mut c = Controller::new(
            layout_rx,
            "brick".into(),
            display,
            links,
            Packets::load(std::path::Path::new("target/unused-wake-test")).unwrap(),
            view_rx,
            None,
            cursor_tx,
        );
        c.topology = Some(topology);
        c.swap = Some(SwapRouting {
            view,
            control_peer: true,
            entered: false,
        });
        let motion = |x, y, dy| Physical::Motion { x, y, dx: 0, dy };
        let entered = || match recv.try_recv().unwrap() {
            Event::Enter {
                position,
                desktop: true,
            } => desktop.project(position),
            event => panic!("expected full-desktop entry, got {event:?}"),
        };
        // The initial position is on the Mac desktop displayed on Windows.
        assert!(!c.handle(motion(700, 900, 4)));
        assert_eq!(entered(), (700, 900));
        assert!(matches!(recv.try_recv(), Ok(Event::Move(_))));
        // Cursor ownership must not switch back to the projected desktop
        // when a key, scroll or click arrives between motion samples.
        for physical in [
            Physical::Button {
                button: crate::input::Button::Left,
                down: true,
            },
            Physical::Button {
                button: crate::input::Button::Left,
                down: false,
            },
            Physical::Scroll { x: 0, y: -1 },
            Physical::Key {
                code: 4,
                down: true,
            },
            Physical::Key {
                code: 4,
                down: false,
            },
        ] {
            assert!(c.handle(physical));
            assert!(recv.try_recv().is_ok());
            assert_eq!(*cursor.borrow(), CursorMode::Local);
            #[cfg(windows)]
            assert!(!c.stream_cursor() && !c.hide_host_cursor());
        }
        if closed {
            assert!(!c.handle(motion(700, 1079, 20)));
            assert!(matches!(recv.try_recv(), Ok(Event::Move(_))));
            for (code, down) in [(227, true), (43, true), (43, false), (227, false)] {
                assert!(c.handle(Physical::Key { code, down }));
                assert!(
                    matches!(recv.try_recv(),Ok(Event::Key{code:k,down:d}) if (k,d)==(code,down))
                );
            }
            #[cfg(windows)]
            {
                for (code, down) in [
                    (227, true),
                    (225, true),
                    (33, true),
                    (33, true),
                    (33, false),
                    (225, false),
                    (227, false),
                ] {
                    assert!(c.handle(Physical::Key { code, down }));
                    if code == 33 {
                        assert!(recv.try_recv().is_err());
                    } else {
                        assert!(matches!(recv.try_recv(), Ok(Event::Key { .. })));
                    }
                }
                assert!(c.region.is_some());
                assert!(c.handle(motion(700, -2, -20)));
                assert_eq!(WARP.take(), Some((700, 0)));
                assert!(c.remote());
                for down in [true, false] {
                    assert!(c.handle(Physical::Key { code: 41, down }));
                }
                assert!(c.region.is_none());
                assert!(recv.try_recv().is_err());
            }
            assert!(c.handle(motion(700, 0, -4)));
            assert!(matches!(recv.try_recv(), Ok(Event::Leave)));
            assert_eq!(*cursor.borrow(), CursorMode::Video);
            assert!(c.handle(motion(700, 1079, 1)));
            assert_eq!(entered(), (700, 1));
            return;
        }
        // Exit through the lower edge into the unmodified MacBook tile.
        assert!(c.handle(motion(700, 1085, 20)));
        assert_eq!(c.active_tile.as_deref(), Some("mac/laptop"));
        assert_eq!(entered(), (683, 1081));
        assert_eq!(*cursor.borrow(), CursorMode::Away);
        #[cfg(windows)]
        assert!(!c.stream_cursor());
        #[cfg(windows)]
        assert!(c.park_cursor());
        assert!(c.handle(motion(960, 560, 20)));
        assert!(matches!(recv.try_recv(),Ok(Event::Move(p)) if desktop.project(p)==(683,1101)));
        for down in [true, false] {
            assert!(c.handle(Physical::Key { code: 4, down }));
            assert!(matches!(recv.try_recv(),Ok(Event::Key{code:4,down:d}) if d==down));
        }
        // Relative motion over the parked cursor must restore absolute tracking.
        assert!(c.handle(motion(960, 510, -30)));
        assert_eq!(entered(), (700, 1078));
        assert_eq!(WARP.take(), Some((700, 1078)));
        assert_eq!(*cursor.borrow(), CursorMode::Local);
        #[cfg(windows)]
        assert!(!c.park_cursor());
        assert!(c.handle(motion(700, 0, -4)));
        assert_eq!(WARP.take(), Some((700, 1078)));
        assert_eq!(*cursor.borrow(), CursorMode::Video);
        #[cfg(windows)]
        assert!(c.stream_cursor());
        assert!(matches!(recv.try_recv(), Ok(Event::Leave)));
        assert!(!c.remote());
        assert!(c.handle(motion(700, 1079, 0)));
        assert_eq!(entered(), (700, 1));
        assert_eq!(WARP.take(), Some((700, 1)));
        assert_eq!(*cursor.borrow(), CursorMode::Local);
        // Outside the width of the laptop there is no lower neighbor.
        assert!(!c.handle(motion(12, 1079, 1)));
        assert_eq!(
            c.active_tile.as_deref(),
            Some(if named { "brick" } else { "mac/dell" })
        );
        #[cfg(windows)]
        assert!(!c.stream_cursor() && !c.hide_host_cursor());
    }

    fn shortcut_fixture() -> (PathBuf, crate::shared::Shared, Controller) {
        let id = iroh::SecretKey::generate().public();
        let dir = std::env::temp_dir().join(format!("okom-escape-{id}"));
        std::fs::create_dir_all(&dir).unwrap();
        let seed = dir.join("layout.json");
        std::fs::write(&seed,br#"{
            "displays":{"brick":{"x":0,"y":0,"width":100,"height":100},"mac":{"x":0,"y":100,"width":100,"height":100}},
            "swap":{"mac":"mac","windows":"brick","mac_display":"built-in","windows_display":"win"}
        }"#).unwrap();
        let bounds = Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        };
        let shared = crate::shared::Shared::open(
            &dir,
            &seed,
            "mac".into(),
            id,
            crate::shared::Device {
                region_capture: false,
                platform: "mac".into(),
                can_control: false,
                codec_v1: true,
                windows_virtual_available: false,
                local_swap_active: false,
                shortcut_request: None,
                shortcut_answer: None,
                displays: vec![],
                bounds: Some(bounds),
            },
            false,
        )
        .unwrap();
        let controller = Controller::new(
            shared.layouts(),
            "mac".into(),
            bounds,
            Links::default(),
            Packets::load(&dir).unwrap(),
            watch::channel(None).1,
            Some(shared.clone()),
            watch::channel(CursorMode::Local).0,
        );
        (dir, shared, controller)
    }

    #[tokio::test]
    async fn preset_keys_work_on_a_follower_without_repeating_or_leaking() {
        let (dir, shared, mut controller) = shortcut_fixture();
        let p = shared.profile();
        let op = serde_json::from_value(
            serde_json::json!({"kind":"set_shortcuts","shortcuts":{"native":13,"saved":14}}),
        )
        .unwrap();
        let layout =
            crate::configurations::apply(&p.layout, (*p.layout).clone(), &BTreeMap::new(), op)
                .unwrap();
        shared.save(p.version, layout).unwrap().unwrap();
        let key = |code, down| Physical::Key { code, down };
        assert!(!controller.handle(key(225, true)));
        assert!(!controller.handle(key(104, true)));
        assert!(!controller.handle(key(225, false)));
        assert!(!controller.handle(key(104, true)));
        assert!(!controller.handle(key(104, false)));
        assert!(shared.take_preset().is_none());
        assert!(controller.handle(key(104, true)));
        assert_eq!(shared.take_preset().as_deref(), Some("native"));
        assert!(controller.handle(key(104, true)));
        assert!(controller.handle(key(104, false)));
        assert!(shared.take_preset().is_none());
        let token = "a".repeat(32);
        shared.refresh_shortcut_request(Some(token.clone()), &BTreeMap::new());
        assert!(controller.handle(key(105, true)));
        assert!(controller.handle(key(105, false)));
        assert_eq!(shared.device().shortcut_answer, Some((token, 14)));
        assert!(shared.take_preset().is_none());
        shared.refresh_shortcut_request(None, &BTreeMap::new());
        assert!(shared.device().shortcut_answer.is_none());
        crate::editor::start(&dir, shared.clone(), Links::default());
        for (keycode, active) in [(104, false), (105, true)] {
            assert!(controller.handle(key(keycode, true)));
            assert!(controller.handle(key(keycode, false)));
            tokio::time::timeout(Duration::from_secs(2), async {
                while shared.local_swap_enabled() != active {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn escape_requires_a_hold_and_survives_reset_without_a_viewer() {
        let (dir, shared, mut controller) = shortcut_fixture();
        let esc = |down| Physical::Key { code: 41, down };
        controller.handle(esc(true));
        controller.handle(esc(false));
        tokio::time::sleep(Duration::from_millis(810)).await;
        assert!(shared.local_swap_enabled());
        controller.handle(esc(true));
        controller.reset();
        tokio::time::sleep(Duration::from_millis(810)).await;
        assert!(!shared.local_swap_enabled());
        controller.handle(esc(false));
        std::fs::remove_dir_all(dir).unwrap();
    }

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
            video_codec: Default::default(),
            configurations: None,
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
            monitors: BTreeMap::new(),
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
