//! Manage one explicitly registered Virtual Display Driver output. The helper
//! is never elevated here. Installation and registration are separate steps.
use crate::{
    input::Rect,
    network::Links,
    shared::{Display, Shared},
    swap::{Selection, VIRTUAL},
    topology::Topology,
};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{
    os::windows::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[derive(Default, Deserialize)]
struct Status {
    available: bool,
    display: Option<String>,
    error: Option<String>,
}

impl Status {
    fn identify(&self, displays: &mut [Display]) {
        if self.available
            && let Some(name) = &self.display
            && let Some(output) = displays
                .iter_mut()
                .find(|d| d.id.eq_ignore_ascii_case(name))
        {
            output.native_id = Some(std::mem::replace(&mut output.id, VIRTUAL.to_string()));
            output.label = "Windows virtual desktop".into();
        }
    }
}

enum Action {
    Status,
    Ensure(Rect),
    Stop,
}

fn invoke(exe: &Path, action: Action) -> Result<Status> {
    let mut command = Command::new(exe);
    match action {
        Action::Status => command.arg("status"),
        Action::Stop => command.arg("stop"),
        Action::Ensure(rect) => command
            .arg("ensure")
            .args([rect.width, rect.height, rect.x, rect.y].map(|v| v.to_string())),
    };
    let mut child = command
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    while child.try_wait()?.is_none() {
        if start.elapsed() > Duration::from_secs(7) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("display helper timed out");
        }
        thread::sleep(Duration::from_millis(25));
    }
    let out = child.wait_with_output()?;
    let data = std::str::from_utf8(&out.stdout)?.trim_start_matches('\u{feff}');
    let status: Status = serde_json::from_str(data).context("invalid display helper reply")?;
    if let Some(message) = status.error {
        bail!("{message}");
    }
    if !out.status.success() {
        bail!("display helper exited with {}", out.status);
    }
    Ok(status)
}

// Translate the offset along a shared edge into Windows pixels. Small
// alignment errors from dragging tiles shouldn't leave dead corners.
fn offset(delta: i32, span: i32, target: i32, native: i32, size: i32) -> i32 {
    let center = 2 * delta + target - span;
    let value = if center.abs() <= 32 {
        (native - size) / 2
    } else if delta.abs() <= 16 {
        0
    } else if (delta + target - span).abs() <= 16 {
        native - size
    } else {
        let shift = f64::from(center) * f64::from(native) / f64::from(span);
        ((f64::from(native - size) + shift) / 2.0).round() as i32
    };
    value.clamp(1 - size, native - 1)
}

// Windows requires actual edge contact, even when the physical layout
// contains a gap. Only the reserved output may move.
fn placement(topology: &Topology, selection: &Selection) -> Option<Rect> {
    let sources = crate::configurations::assigned(topology, Some(selection));
    let virtual_id = format!("{}/{}", selection.windows, VIRTUAL);
    let anchors = topology
        .tiles
        .iter()
        .filter_map(|(id, tile)| {
            (tile.device == selection.windows).then_some((id, tile.rect, tile.native?))
        })
        .collect::<Vec<_>>();
    let mut best = None;
    // Mirrors share a single Windows coordinate. Prefer an unobstructed
    // edge to a visible Windows desktop, then the nearest, widest seam.
    for (dest, tile) in &topology.tiles {
        if sources.get(dest) != Some(&virtual_id) {
            continue;
        }
        let b = tile.rect;
        for &(id, a, native) in &anchors {
            let gx = (b.x - a.x - a.width).max(a.x - b.x - b.width);
            let gy = (b.y - a.y - a.height).max(a.y - b.y - b.height);
            let horizontal = gx > gy;
            let positive = if horizontal { b.x > a.x } else { b.y > a.y };
            let mut screen = Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            };
            if horizontal {
                screen.y =
                    native.y + offset(b.y - a.y, a.height, b.height, native.height, screen.height);
            } else {
                screen.x =
                    native.x + offset(b.x - a.x, a.width, b.width, native.width, screen.width);
            }
            // If native physical monitors differ from OKOM, advance past
            // any blockers on this side without rearranging those monitors.
            let mut edge = native;
            loop {
                if horizontal {
                    screen.x = if positive {
                        edge.x + edge.width
                    } else {
                        edge.x - screen.width
                    };
                } else {
                    screen.y = if positive {
                        edge.y + edge.height
                    } else {
                        edge.y - screen.height
                    };
                }
                let Some((_, _, blocker)) = anchors.iter().find(|(_, _, r)| screen.intersects(*r))
                else {
                    break;
                };
                edge = *blocker;
            }
            let overlap = if horizontal {
                (a.y + a.height).min(b.y + b.height) - a.y.max(b.y)
            } else {
                (a.x + a.width).min(b.x + b.width) - a.x.max(b.x)
            };
            let rank = (
                edge != native,
                sources.get(id) != Some(id),
                overlap <= 0,
                gx.max(gy),
                -overlap,
            );
            if best.as_ref().is_none_or(|(old, _)| rank < *old) {
                best = Some((rank, screen));
            }
        }
    }
    best.map(|(_, rect)| rect)
}

fn wanted(shared: &Shared, links: &Links) -> Option<Rect> {
    let profile = shared.profile();
    let s = profile.layout.swap.as_ref().filter(|s| {
        s.enabled
            && s.windows == shared.home()
            && s.plan.as_ref().is_some_and(|plan| plan.windows_virtual)
    })?;
    let mut devices = links.devices();
    devices.insert(shared.home().to_owned(), shared.device());
    if !devices.get(&s.mac)?.codec_v1 || !s.available(&devices) {
        return None;
    }
    placement(&Topology::resolve(&profile.layout, &devices), s)
}

// Query the helper on changes, including plug/unplug and registration. Keep
// this off the input thread and never start an external program per frame.
fn watch(shared: Shared, links: Links, done: mpsc::Receiver<()>) {
    let exe = Path::new("target/windows-virtual-display.exe");
    let mut status = Status::default();
    let mut last_check = None;
    let mut previous = Vec::new();
    let mut last_wanted = None;
    let mut previous_error = None;
    loop {
        let desired = wanted(&shared, &links);
        let mut displays = crate::platform::displays();
        let interval = if previous_error.is_some() { 5 } else { 30 };
        if desired != last_wanted
            || previous != displays
            || last_check.is_none_or(|t: Instant| t.elapsed() >= Duration::from_secs(interval))
        {
            let result = (|| -> Result<Status> {
                if !exe.is_file() {
                    return Ok(Status::default());
                }
                let found = invoke(exe, Action::Status)?;
                if !found.available {
                    return Ok(found);
                }
                match (desired, found.display.is_some()) {
                    (Some(rect), _) => invoke(exe, Action::Ensure(rect)),
                    (None, true) => invoke(exe, Action::Stop),
                    _ => Ok(found),
                }
            })();
            match result {
                Ok(next) => {
                    status = next;
                    previous_error = None;
                }
                Err(error) => {
                    // Never reclassify a physical panel on the basis of a
                    // cached GDI name after Windows has reassigned outputs.
                    status = invoke(exe, Action::Status).unwrap_or_default();
                    let error = format!("{error:#}");
                    if previous_error.as_ref() != Some(&error) {
                        eprintln!("Windows virtual desktop: {error}");
                        previous_error = Some(error);
                    }
                }
            }
            last_check = Some(Instant::now());
            last_wanted = desired;
            displays = crate::platform::displays();
            previous = displays.clone();
        }
        status.identify(&mut displays);
        shared.update_monitors(displays, status.available);
        if !matches!(
            done.recv_timeout(Duration::from_millis(300)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            break;
        }
    }
    if (status.display.is_some() || last_wanted.is_some())
        && exe.is_file()
        && let Err(e) = invoke(exe, Action::Stop)
    {
        eprintln!("disconnecting Windows virtual desktop: {e:#}");
    }
}

pub struct Monitor(mpsc::Sender<()>, Option<thread::JoinHandle<()>>);

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.0.send(());
        if let Some(worker) = self.1.take() {
            let _ = worker.join();
        }
    }
}

pub fn start(shared: Shared, links: Links) -> Monitor {
    let (stop, done) = mpsc::channel();
    Monitor(
        stop,
        Some(thread::spawn(move || watch(shared, links, done))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{controller::Layout, shared::Device};
    use std::collections::BTreeMap;

    fn setup() -> (Layout, BTreeMap<String, Device>) {
        let layout = serde_json::from_str(
            r#"{
            "displays":{"pc":{"x":7,"y":-24,"width":1926,"height":1080},
                        "mac":{"x":1,"y":-1119,"width":1920,"height":1080}},
            "monitors":{"mac":{"dell":{"x":1,"y":-1119,"width":1920,"height":1080}}},
            "swap":{"windows":"pc","windows_display":"display5","mac":"mac","mac_display":"dell",
                "plan":{"windows_virtual":true,"from_windows":["dell"],"local":{}}}
        }"#,
        )
        .unwrap();
        let devices = serde_json::from_str(r#"{
            "pc":{"platform":"windows","can_control":true,"bounds":{"x":0,"y":0,"width":3840,"height":1080},
                "displays":[{"id":"display5","label":"PC","bounds":{"x":0,"y":0,"width":1920,"height":1080}},
                            {"id":"@virtual","label":"VDD","bounds":{"x":1920,"y":0,"width":1920,"height":1080}}]},
            "mac":{"platform":"mac","can_control":true,"bounds":{"x":0,"y":0,"width":1920,"height":1080},
                "displays":[{"id":"dell","label":"Dell","bounds":{"x":0,"y":0,"width":1920,"height":1080}}]}
        }"#).unwrap();
        (layout, devices)
    }

    fn location(layout: &Layout, devices: &BTreeMap<String, Device>) -> Option<(i32, i32)> {
        placement(
            &Topology::resolve(layout, devices),
            layout.swap.as_ref().unwrap(),
        )
        .map(|r| (r.x, r.y))
    }

    #[test]
    fn follows_physical_layout_even_when_virtual_is_already_active() {
        let (mut layout, mut devices) = setup();
        assert_eq!(location(&layout, &devices), Some((0, -1080)));
        let pc = devices.get_mut("pc").unwrap();
        pc.displays.pop();
        pc.bounds = pc.displays[0].bounds;
        assert_eq!(location(&layout, &devices), Some((0, -1080)));
        for (x, y, expected) in [
            (2000, -24, (1920, 0)),
            (-2000, 176, (-1920, 200)),
            (7, 1080, (0, 1080)),
            (328, -1130, (317, -1080)),
        ] {
            let tile = layout
                .monitors
                .get_mut("mac")
                .unwrap()
                .get_mut("dell")
                .unwrap();
            tile.x = x;
            tile.y = y;
            assert_eq!(location(&layout, &devices), Some(expected));
        }
        devices.remove("mac");
        assert_eq!(location(&layout, &devices), None);
    }

    #[test]
    fn independent_of_virtual_origin_and_avoids_other_windows_panels() {
        let (mut layout, mut devices) = setup();
        let pc = devices.get_mut("pc").unwrap();
        let rect = pc.displays[0].bounds.unwrap();
        pc.bounds = Some(Rect {
            y: -1080,
            height: 2160,
            width: 3840,
            ..rect
        });
        pc.displays[1].bounds = Some(Rect { y: -1080, ..rect });
        pc.displays.push(Display {
            id: "external".into(),
            label: "Second".into(),
            native_id: None,
            bounds: Some(Rect { x: 1920, ..rect }),
        });
        let topology = Topology::resolve(&layout, &devices);
        assert_eq!(topology.tiles["pc/display5"].rect.y, -24);
        assert_eq!(location(&layout, &devices), Some((0, -1080)));
        layout.monitors.get_mut("mac").unwrap().insert(
            "dell".into(),
            Rect {
                x: 4000,
                y: -24,
                ..rect
            },
        );
        assert_eq!(location(&layout, &devices), Some((3840, 0)));
    }

    #[test]
    fn mirrors_choose_one_native_edge_deterministically() {
        let (mut layout, mut devices) = setup();
        let mac = devices.get_mut("mac").unwrap();
        let mut second = mac.displays[0].clone();
        second.id = "other".into();
        second.bounds.as_mut().unwrap().y = 1080;
        mac.displays.push(second);
        mac.bounds.as_mut().unwrap().height = 2160;
        layout.monitors.get_mut("mac").unwrap().insert(
            "other".into(),
            Rect {
                x: 7,
                y: 1056,
                width: 1920,
                height: 1080,
            },
        );
        layout
            .swap
            .as_mut()
            .unwrap()
            .plan
            .as_mut()
            .unwrap()
            .from_windows
            .push("other".into());
        assert_eq!(location(&layout, &devices), Some((0, 1080)));
    }

    #[test]
    fn only_the_registered_output_is_virtual() {
        let mut displays: Vec<Display> = serde_json::from_str(
            r#"[{"id":"DISPLAY1","label":"Monitor"},{"id":"DISPLAY2","label":"Reserved"}]"#,
        )
        .unwrap();
        let mut state = Status {
            available: false,
            display: Some("display2".into()),
            error: None,
        };
        state.identify(&mut displays);
        assert_eq!(displays[1].id, "DISPLAY2");
        state.available = true;
        state.identify(&mut displays);
        assert_eq!(displays[0].id, "DISPLAY1");
        assert_eq!(displays[1].id, VIRTUAL);
        assert_eq!(displays[1].native_id.as_deref(), Some("DISPLAY2"));
    }
}
