use anyhow::{Context, Result, bail};
use iroh::{EndpointAddr, EndpointId, SecretKey};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Peer {
    pub id: EndpointId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<SocketAddr>,
}

impl Peer {
    pub fn endpoint(&self) -> EndpointAddr {
        let addr = EndpointAddr::new(self.id);
        match self.address {
            Some(socket) => addr.with_ip_addr(socket),
            None => addr,
        }
    }
}

pub type Peers = BTreeMap<String, Peer>;

pub fn state_dir() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("OKOM_STATE") {
        return Ok(path.into());
    }
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Library/Application Support"));
    Ok(base
        .context("could not find the user application data directory")?
        .join("one-keyboard-one-mouse"))
}

pub fn identity(state: &Path) -> Result<SecretKey> {
    fs::create_dir_all(state)?;
    let path = state.join("identity.bin");
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(&path) {
        Ok(mut file) => {
            let secret = SecretKey::generate();
            file.write_all(&secret.to_bytes())?;
            file.sync_all()?;
            Ok(secret)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let bytes: [u8; 32] = fs::read(&path)?
                .try_into()
                .map_err(|_| anyhow::anyhow!("invalid identity at {}", path.display()))?;
            Ok(SecretKey::from_bytes(&bytes))
        }
        Err(error) => Err(error.into()),
    }
}

pub fn peers(state: &Path) -> Result<Peers> {
    match fs::read(state.join("peers.json")) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).context("invalid peers.json")?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Peers::new()),
        Err(error) => Err(error.into()),
    }
}

pub fn pair(state: &Path, local: EndpointId, label: String, peer: Peer) -> Result<()> {
    if label.is_empty()
        || !label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        bail!("use a label made from letters, digits, hyphens or underscores");
    }
    if peer.id == local {
        bail!("cannot pair this device with itself");
    }
    let mut paired = peers(state)?;
    if paired
        .iter()
        .any(|(other, existing)| other != &label && existing.id == peer.id)
    {
        bail!("this device identity already has another label");
    }
    if paired
        .get(&label)
        .is_some_and(|previous| previous.id != peer.id)
    {
        bail!("label {label} already trusts another device; unpair it first");
    }
    paired.insert(label, peer);
    save_peers(state, &paired)
}

pub fn save_peers(state: &Path, paired: &Peers) -> Result<()> {
    let temp = state.join("peers.json.tmp");
    fs::write(&temp, serde_json::to_vec_pretty(paired)?)?;
    fs::rename(temp, state.join("peers.json"))?;
    Ok(())
}
