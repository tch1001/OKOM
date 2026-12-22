use crate::{controller::Layout, network::Links};
use anyhow::{Context, Result, bail};
use iroh::EndpointId;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio::sync::watch;

pub const MAX_PROFILE: usize = 128 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Version {
    sequence: u64,
    author: EndpointId,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Profile {
    pub version: Version,
    pub layout: Arc<Layout>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Device {
    #[serde(default)]
    pub region_capture: bool,
    #[serde(default)]
    pub codec_v1: bool,
    #[serde(default)]
    pub windows_virtual_available: bool,
    pub platform: String,
    pub can_control: bool,
    #[serde(default)]
    pub local_swap_active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_request: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_answer: Option<(String, u8)>,
    pub displays: Vec<Display>,
    #[serde(default)]
    pub bounds: Option<crate::input::Rect>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Display {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub bounds: Option<crate::input::Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_id: Option<String>,
}

#[derive(Clone)]
pub struct Shared(Arc<State>);

struct State {
    path: PathBuf,
    home: String,
    id: EndpointId,
    device: watch::Sender<Device>,
    commit: Mutex<()>,
    pending_preset: Mutex<Option<String>>,
    profiles: watch::Sender<Arc<Profile>>,
    layouts: watch::Sender<Arc<Layout>>,
    #[cfg(target_os = "macos")]
    peer_cursor: watch::Sender<bool>,
}

impl Shared {
    pub fn open(
        state: &Path,
        path: &Path,
        home: String,
        id: EndpointId,
        device: Device,
        preferred_seed: bool,
    ) -> Result<Self> {
        let path_to_profile = state.join("shared-layout.json");
        let profile: Profile = match fs::read(&path_to_profile) {
            Ok(contents) => {
                serde_json::from_slice(&contents).context("reading shared-layout.json")?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let mut layout =
                    Layout::parse(&fs::read(path).context("reading initial layout")?, &home)?;
                if preferred_seed && layout.priority.is_empty() {
                    layout.priority.push(home.clone());
                }
                Profile {
                    version: Version {
                        sequence: u64::from(preferred_seed),
                        author: id,
                    },
                    layout: Arc::new(layout),
                }
            }
            Err(error) => return Err(error.into()),
        };
        profile.layout.validate("")?;
        let (layouts, _) = watch::channel(profile.layout.clone());
        let (profiles, _) = watch::channel(Arc::new(profile));
        let (device, _) = watch::channel(device);
        Ok(Self(Arc::new(State {
            path: path_to_profile,
            home,
            id,
            device,
            commit: Mutex::new(()),
            pending_preset: Mutex::new(None),
            profiles,
            layouts,
            #[cfg(target_os = "macos")]
            peer_cursor: watch::channel(false).0,
        })))
    }

    pub fn home(&self) -> &str {
        &self.0.home
    }
    pub fn device(&self) -> Device {
        self.0.device.borrow().clone()
    }
    pub fn device_changes(&self) -> watch::Receiver<Device> {
        self.0.device.subscribe()
    }

    // Only queue the latest selection. Keep validation, file writes and
    // peer synchronization off the low-level input callback.
    pub fn request_preset(&self, id: &str) {
        *self.0.pending_preset.lock().unwrap() = Some(id.to_owned());
    }

    pub fn take_preset(&self) -> Option<String> {
        self.0.pending_preset.lock().unwrap().take()
    }

    // One temporary request/reply travels with device status, never in
    // the saved profile. Only a function number is returned, no text.
    pub fn refresh_shortcut_request(
        &self,
        token: Option<String>,
        peers: &std::collections::BTreeMap<String, Device>,
    ) {
        self.0.device.send_if_modified(|device| {
            let expired = device.shortcut_answer.as_ref().is_some_and(|(t, _)| {
                Some(t) != token.as_ref()
                    && !peers
                        .values()
                        .any(|p| p.shortcut_request.as_ref() == Some(t))
            });
            let changed = device.shortcut_request != token;
            device.shortcut_request = token;
            if expired {
                device.shortcut_answer = None;
            }
            expired || changed
        });
    }

    pub fn record_shortcut(&self, token: String, number: u8) {
        self.0.device.send_if_modified(|device| {
            if device
                .shortcut_answer
                .as_ref()
                .is_some_and(|(t, _)| *t == token)
            {
                return false;
            }
            device.shortcut_answer = Some((token, number));
            true
        });
    }

    #[cfg(target_os = "macos")]
    pub fn set_peer_cursor(&self, active: bool) {
        self.0.peer_cursor.send_replace(active);
    }

    #[cfg(target_os = "macos")]
    pub fn monitor_displays(&self) {
        #[cfg(target_os = "macos")]
        {
            let mut cursor = self.0.peer_cursor.subscribe();
            let file = self.0.path.with_file_name("screen-swap-peer-active");
            tokio::spawn(async move {
                loop {
                    if *cursor.borrow_and_update() {
                        let _ = fs::write(&file, []);
                    } else {
                        let _ = fs::remove_file(&file);
                    }
                    if cursor.changed().await.is_err() {
                        break;
                    }
                }
            });
        }
        let shared = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_millis(250));
            loop {
                tick.tick().await;
                let profile = shared.profile();
                let monitors = profile.layout.monitors.get(shared.home());
                shared.update_monitors(crate::platform::displays_for_layout(monitors), false);
            }
        });
    }

    pub fn update_monitors(&self, mut displays: Vec<Display>, windows_virtual_available: bool) {
        let bounds = crate::platform::bounds()
            .ok()
            .filter(|b| !displays.is_empty() && crate::topology::valid(*b));
        // An empty inventory invalidates the last routes just like a partial
        // unplug. A connected peer is not proof that it has a usable display.
        if bounds.is_none() {
            displays.clear();
        }
        let active = bounds.is_some()
            && cfg!(target_os = "macos")
            && crate::swap::local_view_active(self.0.path.parent().unwrap());
        self.0.device.send_if_modified(|device| {
            if device.displays == displays
                && device.bounds == bounds
                && device.local_swap_active == active
                && device.windows_virtual_available == windows_virtual_available
            {
                return false;
            }
            device.displays = displays;
            device.bounds = bounds;
            device.local_swap_active = active;
            device.windows_virtual_available = windows_virtual_available;
            true
        });
    }

    pub fn profiles(&self) -> watch::Receiver<Arc<Profile>> {
        self.0.profiles.subscribe()
    }
    pub fn layouts(&self) -> watch::Receiver<Arc<Layout>> {
        self.0.layouts.subscribe()
    }
    pub fn profile(&self) -> Arc<Profile> {
        self.0.profiles.borrow().clone()
    }

    pub fn leader(&self, links: &Links) -> Option<String> {
        let layout = self.0.layouts.borrow();
        layout
            .priority
            .iter()
            .chain(layout.displays.keys())
            .find(|name| {
                if name.as_str() == self.home() {
                    self.0.device.borrow().can_control
                } else {
                    links.can_control(name)
                }
            })
            .cloned()
    }

    pub fn save(&self, expected: Version, layout: Layout) -> Result<Option<Arc<Profile>>> {
        let _guard = self.0.commit.lock().unwrap();
        let current = self.profile();
        if current.version != expected {
            return Ok(None);
        }
        let sequence = current
            .version
            .sequence
            .checked_add(1)
            .context("layout version exhausted")?;
        let profile = Arc::new(Profile {
            version: Version {
                sequence,
                author: self.0.id,
            },
            layout: Arc::new(layout),
        });
        self.persist(profile.clone())?;
        Ok(Some(profile))
    }

    pub fn receive(&self, profile: Profile) -> Result<()> {
        let _guard = self.0.commit.lock().unwrap();
        if profile.version > self.profile().version {
            self.persist(Arc::new(profile))?;
        }
        Ok(())
    }

    pub fn local_swap_enabled(&self) -> bool {
        self.profile()
            .layout
            .swap
            .as_ref()
            .is_some_and(|s| s.enabled && (self.home() == s.windows || self.home() == s.mac))
    }

    pub fn stop_local_swap(&self) -> Result<()> {
        if self.local_swap_enabled() {
            self.set_swap(Some(false))?;
        }
        Ok(())
    }

    pub fn set_swap(&self, enabled: Option<bool>) -> Result<()> {
        loop {
            let profile = self.profile();
            let mut layout = (*profile.layout).clone();
            let swap = layout
                .swap
                .as_mut()
                .context("choose monitors in the layout editor first")?;
            let desired = enabled.unwrap_or(!swap.enabled);
            if swap.enabled == desired {
                return Ok(());
            }
            swap.enabled = desired;
            if self.save(profile.version, layout)?.is_some() {
                return Ok(());
            }
        }
    }

    fn persist(&self, profile: Arc<Profile>) -> Result<()> {
        profile.layout.validate("")?;
        let bytes = serde_json::to_vec_pretty(profile.as_ref())?;
        if bytes.len() > MAX_PROFILE {
            bail!("the shared layout is too large");
        }
        let temporary = self.0.path.with_extension("json.tmp");
        fs::write(&temporary, &bytes)?;
        fs::rename(temporary, &self.0.path)?;
        self.0.layouts.send_replace(profile.layout.clone());
        self.0.profiles.send_replace(profile);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_keeps_the_latest_saved_layout_and_priority() {
        let windows_id = iroh::SecretKey::generate().public();
        let mac_id = iroh::SecretKey::generate().public();
        let directory = std::env::temp_dir().join(format!("okom-profile-{windows_id}"));
        let windows = directory.join("windows");
        let mac = directory.join("mac");
        fs::create_dir_all(&windows).unwrap();
        fs::create_dir_all(&mac).unwrap();
        let seed = directory.join("layout.json");
        fs::write(&seed, br#"{"displays":{"brick":{"x":0,"y":0,"width":100,"height":100},"mac":{"x":0,"y":-100,"width":100,"height":100}}}"#).unwrap();
        let device = Device {
            region_capture: false,
            platform: "test".into(),
            can_control: true,
            codec_v1: true,
            windows_virtual_available: false,
            local_swap_active: false,
            shortcut_request: None,
            shortcut_answer: None,
            displays: vec![],
            bounds: None,
        };
        let primary = Shared::open(
            &windows,
            &seed,
            "brick".into(),
            windows_id,
            device.clone(),
            true,
        )
        .unwrap();
        let secondary =
            Shared::open(&mac, &seed, "mac".into(), mac_id, device.clone(), false).unwrap();
        secondary.receive((*primary.profile()).clone()).unwrap();
        let before = secondary.profile();
        let mut updated = (*before.layout).clone();
        updated.priority = vec!["mac".into(), "brick".into()];
        updated.displays.get_mut("mac").unwrap().x = 15;
        let change = secondary
            .save(before.version, updated.clone())
            .unwrap()
            .unwrap();
        primary.receive((*change).clone()).unwrap();
        primary.receive((*before).clone()).unwrap();
        assert!(
            primary
                .save(before.version, updated.clone())
                .unwrap()
                .is_none()
        );
        let restarted =
            Shared::open(&windows, &seed, "brick".into(), windows_id, device, true).unwrap();
        assert_eq!(*restarted.profile().layout, updated);
        assert_eq!(restarted.profile().version, change.version);
        fs::remove_dir_all(directory).unwrap();
    }
}
