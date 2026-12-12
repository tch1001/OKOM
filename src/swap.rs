use crate::input::Rect;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};
use tokio::sync::watch;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Selection {
    pub windows: String,
    pub mac: String,
    pub windows_display: String,
    pub mac_display: String,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
}

fn enabled_by_default() -> bool {
    true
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
    peer: String,
    display: String,
    show_cursor: bool,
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
    let view: SwapView = serde_json::from_slice(&read_recent(path)?).ok()?;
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
}

pub fn publish_cursor(state: &Path) -> watch::Sender<bool> {
    let path = state.join("screen-swap-cursor");
    let temporary = path.with_extension("tmp");
    let (sender, mut receiver) = watch::channel(false);
    tokio::spawn(async move {
        loop {
            let video = *receiver.borrow_and_update();
            let mode = if video { "video" } else { "local" };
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
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tick.tick().await;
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
                    (local == shared.home() && links.online(peer)).then(|| Request {
                        peer: peer.clone(),
                        display: display.clone(),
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
            } else if previous.is_some() {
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
