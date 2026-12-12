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

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Device {
    pub platform: String,
    pub can_control: bool,
    pub displays: Vec<Display>,
    #[serde(default)]
    pub bounds: Option<crate::input::Rect>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Display {
    pub id: String,
    pub label: String,
}

#[derive(Clone)]
pub struct Shared(Arc<State>);

struct State {
    path: PathBuf,
    home: String,
    id: EndpointId,
    device: Device,
    commit: Mutex<()>,
    profiles: watch::Sender<Arc<Profile>>,
    layouts: watch::Sender<Arc<Layout>>,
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
        Ok(Self(Arc::new(State {
            path: path_to_profile,
            home,
            id,
            device,
            commit: Mutex::new(()),
            profiles,
            layouts,
        })))
    }

    pub fn home(&self) -> &str {
        &self.0.home
    }
    pub fn device(&self) -> &Device {
        &self.0.device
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
                    self.device().can_control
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
            platform: "test".into(),
            can_control: true,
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
