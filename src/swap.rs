use crate::input::Rect;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};
use tokio::sync::watch;

pub const VIRTUAL: &str = "@virtual";

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    #[default]
    Auto,
    H264,
    Hevc,
    Jpeg,
}

impl VideoCodec {
    fn negotiate(self, local: bool, peer: bool) -> Option<Self> {
        (local && peer).then_some(self)
    }
}

pub fn active_codec(state: &Path) -> Option<VideoCodec> {
    #[derive(Deserialize)]
    struct Status {
        codec: VideoCodec,
    }
    let bytes = read_recent(&state.join("screen-swap-codec.json"))?;
    let status: Status = serde_json::from_slice(&bytes).ok()?;
    Some(status.codec)
}

// The saved plan uses persistent Mac display UUIDs. Only a helper request
// translates them into this login session's numeric CoreGraphics IDs.
#[derive(Clone, Debug, Default, Deserialize, Serialize, Eq, PartialEq)]
pub struct Plan {
    #[serde(default)]
    pub windows_virtual: bool,
    pub from_windows: Vec<String>,
    pub to_windows: Option<String>,
    pub local: BTreeMap<String, String>,
}

impl Plan {
    pub fn mac_only(&self) -> bool {
        self.from_windows.is_empty() && self.to_windows.is_none()
    }
    pub fn uses_virtual(&self) -> bool {
        self.to_windows.as_deref() == Some(VIRTUAL) || self.local.values().any(|v| v == VIRTUAL)
    }
    pub fn validate(&self) -> anyhow::Result<()> {
        let mut destinations = std::collections::BTreeSet::new();
        if self
            .from_windows
            .iter()
            .chain(self.local.keys())
            .any(|s| s == VIRTUAL || s.is_empty() || s.len() > 128 || !destinations.insert(s))
            || destinations.len() > 32
            || self
                .local
                .values()
                .chain(self.to_windows.iter())
                .any(|s| s.is_empty() || s.len() > 128)
            || self.local.iter().any(|(to, from)| to == from)
            || (self.mac_only() && self.local.is_empty())
            || (self.windows_virtual && self.from_windows.is_empty())
        {
            anyhow::bail!("Invalid desktop assignments.");
        }
        Ok(())
    }

    fn native(&self, device: &crate::shared::Device) -> Option<Self> {
        let lookup = |id: &String| {
            if id == VIRTUAL {
                return Some(id.clone());
            }
            device
                .displays
                .iter()
                .find(|s| s.id == *id)?
                .native_id
                .clone()
        };
        Some(Self {
            windows_virtual: self.windows_virtual,
            from_windows: self
                .from_windows
                .iter()
                .map(lookup)
                .collect::<Option<_>>()?,
            to_windows: match &self.to_windows {
                Some(s) => Some(lookup(s)?),
                None => None,
            },
            local: self
                .local
                .iter()
                .map(|(to, from)| Some((lookup(to)?, lookup(from)?)))
                .collect::<Option<_>>()?,
        })
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Selection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Plan>,
    pub windows: String,
    pub mac: String,
    pub windows_display: String,
    pub mac_display: String,
    /// Physical Mac panel that receives Windows. If different, its desktop
    /// moves locally onto the panel whose desktop is sent to Windows.
    #[serde(default)]
    pub mac_destination: Option<String>,
    #[serde(default)]
    pub mac_only: bool,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
}

fn enabled_by_default() -> bool {
    true
}

impl Selection {
    /// Check physical outputs only. The helpers create virtual sources after
    /// their destinations are ready, so requiring those here would deadlock.
    pub fn available(&self, devices: &BTreeMap<String, crate::shared::Device>) -> bool {
        let has = |name: &str, id: &str| {
            devices.get(name).is_some_and(|d| {
                d.bounds.is_some_and(crate::topology::valid)
                    && d.displays
                        .iter()
                        .any(|m| m.id == id && m.bounds.is_some_and(crate::topology::valid))
            })
        };
        if !self.mac_only && !has(&self.windows, &self.windows_display) {
            return false;
        }
        let mac = |id: &String| id == VIRTUAL || has(&self.mac, id);
        if let Some(plan) = &self.plan {
            plan.from_windows
                .iter()
                .chain(plan.to_windows.iter())
                .chain(plan.local.keys())
                .chain(plan.local.values())
                .all(mac)
        } else {
            mac(&self.mac_display) && self.mac_destination.as_ref().is_none_or(mac)
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct SwapView {
    pub peer: String,
    pub display: Rect,
    pub image_width: i32,
    pub image_height: i32,
    #[serde(default)]
    pub integrated: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct Request {
    #[serde(skip_serializing_if = "Option::is_none")]
    codec: Option<VideoCodec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    capture_display: Option<String>,
    // The viewer keys its capture session on this request. Windows can
    // move the output without changing its GDI name.
    #[serde(skip_serializing_if = "Option::is_none")]
    capture_bounds: Option<Rect>,
    plan: Option<Plan>,
    peer: String,
    display: String,
    show_cursor: bool,
    output: Option<String>,
    local_only: bool,
    virtual_size: Option<[u32; 2]>,
}

impl SwapView {
    pub fn image_rect(&self) -> Rect {
        let width = i64::from(self.display.width);
        let height = i64::from(self.display.height);
        let iw = i64::from(self.image_width);
        let ih = i64::from(self.image_height);
        let (width, height) = if width * ih <= height * iw {
            (width, width * ih / iw)
        } else {
            (height * iw / ih, height)
        };
        let width = (width as i32).max(1);
        let height = (height as i32).max(1);
        Rect {
            x: self.display.x + (self.display.width - width) / 2,
            y: self.display.y + (self.display.height - height) / 2,
            width,
            height,
        }
    }
}

fn read_recent(path: &Path) -> Option<Vec<u8>> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    if SystemTime::now().duration_since(modified).ok()? > Duration::from_secs(4) {
        return None;
    }
    fs::read(path).ok()
}

fn read_view(path: &Path) -> Option<SwapView> {
    parse_view(&read_recent(path)?)
}

fn parse_view(bytes: &[u8]) -> Option<SwapView> {
    let view: SwapView = serde_json::from_slice(bytes).ok()?;
    ([
        view.display.width,
        view.display.height,
        view.image_width,
        view.image_height,
    ]
    .into_iter()
    .all(|n| (1..=32_768).contains(&n))
        && (view.display.x.abs_diff(0) <= 1_000_000)
        && (view.display.y.abs_diff(0) <= 1_000_000))
        .then_some(view)
}

pub fn view_active(state: &Path) -> bool {
    read_view(&state.join("screen-swap-input.json")).is_some_and(|view| view.integrated)
        || local_view_active(state)
}

pub fn local_view_active(state: &Path) -> bool {
    read_recent(&state.join("screen-swap-local.json")).is_some()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CursorMode {
    Local,
    Video,
    Away,
    Projected,
}

pub fn publish_cursor(state: &Path) -> watch::Sender<CursorMode> {
    let path = state.join("screen-swap-cursor");
    let temporary = path.with_extension("tmp");
    let (sender, mut receiver) = watch::channel(CursorMode::Local);
    tokio::spawn(async move {
        loop {
            let mode = match *receiver.borrow_and_update() {
                CursorMode::Local => "local",
                CursorMode::Video => "video",
                CursorMode::Away => "away",
                CursorMode::Projected => "projected",
            };
            if let Err(error) =
                fs::write(&temporary, mode).and_then(|()| fs::rename(&temporary, &path))
            {
                eprintln!("updating swap cursor: {error}");
            }
            if receiver.changed().await.is_err() {
                let _ = fs::remove_file(path);
                return;
            }
        }
    });
    sender
}

#[cfg(windows)]
async fn sample_view(active: bool, mut read: impl FnMut() -> Option<SwapView>) -> Option<SwapView> {
    // File.Replace can briefly make a live viewer lease unreadable. A
    // spurious disconnect drops held keys and sends the next input to
    // Windows. Confirm the miss off the hook thread before handing back.
    let first = read();
    if !active || first.is_some() {
        return first;
    }
    tokio::time::sleep(Duration::from_millis(16)).await;
    read()
}

pub fn watch_view(state: &Path) -> watch::Receiver<Option<SwapView>> {
    let path = state.join("screen-swap-input.json");
    let (sender, receiver) = watch::channel(None);
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(150));
        loop {
            tokio::select! {
                _ = sender.closed() => return,
                _ = tick.tick() => {}
            }
            #[cfg(windows)]
            let view = {
                let active = sender.borrow().is_some();
                sample_view(active, || {
                    #[derive(Deserialize)]
                    struct Shell {
                        #[serde(default)]
                        buttons: Option<crate::platform::TaskbarButtons>,
                    }
                    let bytes = read_recent(&path)?;
                    let view = parse_view(&bytes)?;
                    let buttons = serde_json::from_slice::<Shell>(&bytes)
                        .ok()
                        .and_then(|s| s.buttons);
                    crate::platform::update_taskbar(buttons.unwrap_or_default());
                    Some(view)
                })
                .await
            };
            #[cfg(not(windows))]
            let view = read_view(&path);
            sender.send_if_modified(|old| {
                if *old == view {
                    false
                } else {
                    *old = view;
                    true
                }
            });
        }
    });
    receiver
}

pub fn target_display(state: &Path) -> Option<Rect> {
    let display: Rect =
        serde_json::from_slice(&read_recent(&state.join("screen-swap-target.json"))?).ok()?;
    ((1..=32_768).contains(&display.width)
        && (1..=32_768).contains(&display.height)
        && display.x.abs_diff(0) <= 1_000_000
        && display.y.abs_diff(0) <= 1_000_000)
        .then_some(display)
}

#[cfg(target_os = "macos")]
pub fn capture_session(state: &Path) -> Option<String> {
    let lease: serde_json::Value =
        serde_json::from_slice(&read_recent(&state.join("screen-swap-target.json"))?).ok()?;
    Some(lease["session"].as_str()?.to_owned())
}

pub fn manage(
    state: &Path,
    project: PathBuf,
    shared: crate::shared::Shared,
    links: crate::network::Links,
) {
    let state = state.to_owned();
    tokio::spawn(async move {
        let path = state.join("screen-swap-command.json");
        let temporary = path.with_extension("json.tmp");
        let mut previous = None;
        let mut last_launch = None;
        let mut tick = tokio::time::interval(Duration::from_millis(350));
        let mut layouts = shared.layouts();
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                changed = layouts.changed() => if changed.is_err() { return; }
            }
            let profile = shared.profile();
            let request = profile
                .layout
                .swap
                .as_ref()
                .filter(|selection| selection.enabled)
                .and_then(|selection| {
                    let (local, peer, display) = if cfg!(windows) {
                        (
                            &selection.windows,
                            &selection.mac,
                            &selection.windows_display,
                        )
                    } else {
                        (&selection.mac, &selection.windows, &selection.mac_display)
                    };
                    if local != shared.home()
                        || (!selection.mac_only && !links.online(peer))
                        || (cfg!(windows) && selection.mac_only)
                    {
                        return None;
                    }
                    let device = shared.device();
                    let mut peers = links.devices();
                    peers.insert(local.clone(), device.clone());
                    if !selection.available(&peers) {
                        return None;
                    }
                    let codec = profile.layout.video_codec.negotiate(
                        device.codec_v1,
                        !selection.mac_only && peers.get(peer).is_some_and(|p| p.codec_v1),
                    );
                    let (capture_display, capture_bounds) =
                        if selection.plan.as_ref().is_some_and(|p| p.windows_virtual) {
                            // A legacy peer could mistake a virtual source for the
                            // physical desktop. Wait for both sides and the VDD.
                            codec?;
                            let pc = if cfg!(windows) {
                                &device
                            } else {
                                peers.get(peer)?
                            };
                            let screen = pc.displays.iter().find(|d| d.id == VIRTUAL)?;
                            let id = screen.native_id.clone()?;
                            if cfg!(windows) {
                                (Some(id), Some(screen.bounds?))
                            } else {
                                (None, None)
                            }
                        } else {
                            (None, None)
                        };
                    let output = if cfg!(target_os = "macos")
                        && let Some(id) = &selection.mac_destination
                    {
                        let screen = device.displays.iter().find(|s| s.id == *id)?;
                        Some(
                            screen
                                .native_id
                                .clone()
                                .unwrap_or_else(|| screen.id.clone()),
                        )
                    } else {
                        None
                    };
                    let plan = if let Some(plan) = &selection.plan {
                        if cfg!(windows) {
                            plan.native(peers.get(&selection.mac)?)?;
                            Some(plan.clone())
                        } else {
                            Some(plan.native(&device)?)
                        }
                    } else {
                        None
                    };
                    let virtual_size = if selection.mac_display == VIRTUAL
                        || plan.as_ref().is_some_and(Plan::uses_virtual)
                    {
                        let rect = if selection.mac_only {
                            // Mac-only projections can run while Windows is offline.
                            let target = selection
                                .plan
                                .as_ref()?
                                .local
                                .iter()
                                .find(|(_, s)| s.as_str() == VIRTUAL)?
                                .0;
                            device.displays.iter().find(|d| &d.id == target)?.bounds?
                        } else {
                            let pc = if cfg!(windows) {
                                &device
                            } else {
                                peers.get(&selection.windows)?
                            };
                            pc.displays
                                .iter()
                                .find(|d| d.id == selection.windows_display)?
                                .bounds?
                        };
                        if !crate::topology::valid(rect) {
                            return None;
                        }
                        let scale = (1920.0 / rect.width as f64)
                            .min(1080.0 / rect.height as f64)
                            .min(1.0);
                        Some([
                            (rect.width as f64 * scale) as u32,
                            (rect.height as f64 * scale) as u32,
                        ])
                    } else {
                        None
                    };
                    let native_id = if cfg!(target_os = "macos")
                        && let Some(plan) = &plan
                    {
                        plan.to_windows
                            .clone()
                            .or_else(|| plan.from_windows.first().cloned())
                            .or_else(|| plan.local.keys().next().cloned())?
                    } else if display == VIRTUAL {
                        VIRTUAL.into()
                    } else {
                        let screen = device.displays.iter().find(|screen| {
                            &screen.id == display || screen.native_id.as_ref() == Some(display)
                        })?;
                        screen
                            .native_id
                            .clone()
                            .unwrap_or_else(|| screen.id.clone())
                    };
                    Some(Request {
                        codec,
                        capture_display,
                        capture_bounds,
                        plan,
                        virtual_size,
                        output,
                        local_only: selection.mac_only,
                        peer: peer.clone(),
                        display: native_id,
                        show_cursor: shared.leader(&links).as_deref() == Some(local),
                    })
                });
            if request != previous {
                last_launch = None;
            }
            if let Some(request) = &request {
                let saved = serde_json::to_vec(request).ok().is_some_and(|bytes| {
                    fs::write(&temporary, bytes)
                        .and_then(|()| fs::rename(&temporary, &path))
                        .is_ok()
                });
                if saved
                    && read_recent(&state.join("screen-swap-helper.txt")).is_none()
                    && last_launch.is_none_or(|sent: std::time::Instant| {
                        sent.elapsed() >= Duration::from_secs(8)
                    })
                {
                    last_launch = Some(std::time::Instant::now());
                    if let Err(error) = launch_helper(&project) {
                        eprintln!("starting display swap: {error:#}");
                    }
                }
            } else if previous.is_some() || path.exists() {
                let _ = fs::remove_file(&path);
            }
            previous = request;
        }
    });
}

#[cfg(windows)]
fn launch_helper(project: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-STA",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
        ])
        .arg(project.join("windows/swap/launch.ps1"))
        .arg("-Managed")
        .creation_flags(0x0800_0000)
        .spawn()?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn launch_helper(_: &Path) -> std::io::Result<()> {
    let application = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Applications/OKOM Display Swap.app");
    Command::new("/usr/bin/open")
        .arg("-g")
        .arg(application)
        .args(["--args", "--managed"])
        .spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_offer_video_to_capable_peers() {
        use VideoCodec::*;
        for (codec, name) in [
            (Auto, "auto"),
            (H264, "h264"),
            (Hevc, "hevc"),
            (Jpeg, "jpeg"),
        ] {
            assert_eq!(codec.negotiate(true, true), Some(codec));
            assert_eq!(codec.negotiate(true, false), None);
            assert_eq!(codec.negotiate(false, true), None);
            assert_eq!(serde_json::to_value(codec).unwrap(), name);
        }
        let old: Plan =
            serde_json::from_str(r#"{"from_windows":["1"],"local":{},"to_windows":null}"#).unwrap();
        assert!(!old.windows_virtual);
        let invalid = Plan {
            windows_virtual: true,
            to_windows: Some("1".into()),
            ..Default::default()
        };
        assert!(invalid.validate().is_err());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn viewer_lease_survives_one_failed_read_but_releases_on_stop() {
        let view = SwapView {
            peer: "mac".into(),
            display: Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            },
            image_width: 100,
            image_height: 100,
            integrated: true,
        };
        let mut reads = [None, Some(view.clone())].into_iter();
        assert_eq!(
            sample_view(true, || reads.next().unwrap()).await,
            Some(view)
        );
        assert_eq!(sample_view(true, || None).await, None);
        let mut idle = [None].into_iter();
        assert_eq!(sample_view(false, || idle.next().unwrap()).await, None);
    }

    #[test]
    fn image_coordinates_exclude_letterboxing() {
        let view = SwapView {
            peer: "mac".into(),
            display: Rect {
                x: -1920,
                y: 0,
                width: 1920,
                height: 1080,
            },
            image_width: 1440,
            image_height: 1080,
            integrated: false,
        };
        assert_eq!(
            view.image_rect(),
            Rect {
                x: -1680,
                y: 0,
                width: 1440,
                height: 1080
            }
        );
        let middle = view.image_rect().normalize(-960, 540);
        assert!((32700..=32850).contains(&middle.x));
        assert!((32700..=32850).contains(&middle.y));
    }
}
