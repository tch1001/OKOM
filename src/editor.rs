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
}

pub fn start(state: &Path, shared: Shared, links: Links) {
    let state = state.to_owned();
    tokio::spawn(async move {
        let published = state.join("native-layout.json");
        let request = state.join("native-layout-edit.json");
        let toggle = state.join("native-layout-toggle-swap");
        let processing = state.join("native-layout-processing.json");
        let result = state.join("native-layout-result.json");
        let mut previous = Vec::new();
        let mut tick = tokio::time::interval(Duration::from_millis(125));
        loop {
            tick.tick().await;
            if fs::remove_file(&toggle).is_ok()
                && let Err(error) = shared.set_swap(None)
            {
                eprintln!("toggling display swap: {error:#}");
            }
            let reply = if fs::rename(&request, &processing).is_ok() {
                let edit = fs::metadata(&processing)
                    .ok()
                    .filter(|info| info.len() <= MAX_PROFILE as u64)
                    .and_then(|_| fs::read(&processing).ok())
                    .and_then(|bytes| serde_json::from_slice::<Edit>(&bytes).ok());
                let _ = fs::remove_file(&processing);
                edit.map(|edit| {
                    let error = match shared.save(edit.version, edit.layout) {
                        Ok(Some(_)) => None,
                        Ok(None) => Some("The layout changed on another device. Reopen the editor and try again.".into()),
                        Err(error) => Some(error.to_string()),
                    };
                    serde_json::json!({"id": edit.id, "error": error})
                })
            } else {
                None
            };
            let mut devices = links.devices();
            devices.insert(shared.home().to_owned(), shared.device().clone());
            let contents = serde_json::to_vec(&serde_json::json!({
                "profile": shared.profile(), "home": shared.home(), "devices": devices,
                "leader": shared.leader(&links), "swap_active": crate::swap::view_active(&state),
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

fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, bytes)?;
    fs::rename(temporary, path)
}
