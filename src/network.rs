use crate::{
    config::Peers,
    input::{Button, Event, Position},
    platform,
    shared::{Device, MAX_PROFILE, Profile, Shared},
};
use anyhow::{Context, Result, bail};
use iroh::{
    Endpoint, EndpointId,
    endpoint::{ConnectOptions, Connection, QuicTransportConfig, RecvStream, SendStream, presets},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    net::{Ipv4Addr, SocketAddrV4},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{io::AsyncReadExt, sync::Notify, time};

const LEGACY: &[u8] = b"one-keyboard-one-mouse/1";
const DATAGRAMS: &[u8] = b"one-keyboard-one-mouse/2";
const WAKE: &[u8] = b"one-keyboard-one-mouse/3";
const ALPN: &[u8] = b"one-keyboard-one-mouse/4";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
const SESSION_TIMEOUT: Duration = Duration::from_secs(4);
const MOTION_INTERVAL: Duration = Duration::from_millis(4);
const SETTLE: Duration = Duration::from_millis(45);
const PACKET_SIZE: usize = 20;

// Every non-heartbeat stream event advances the epoch. A datagram can never
// move the pointer across a click, a display change, or a reliable correction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Motion {
    epoch: u64,
    sequence: u64,
    position: Position,
}

impl Motion {
    fn encode(self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(PACKET_SIZE);
        bytes.extend(self.epoch.to_be_bytes());
        bytes.extend(self.sequence.to_be_bytes());
        bytes.extend(self.position.x.to_be_bytes());
        bytes.extend(self.position.y.to_be_bytes());
        bytes
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != PACKET_SIZE {
            return None;
        }
        Some(Self {
            epoch: u64::from_be_bytes(bytes[..8].try_into().ok()?),
            sequence: u64::from_be_bytes(bytes[8..16].try_into().ok()?),
            position: Position {
                x: u16::from_be_bytes(bytes[16..18].try_into().ok()?),
                y: u16::from_be_bytes(bytes[18..].try_into().ok()?),
            },
        })
    }
}

#[derive(Default)]
struct MotionReceiver {
    epoch: u64,
    sequence: u64,
    future: Option<Motion>,
}

impl MotionReceiver {
    fn receive(&mut self, motion: Motion) -> Option<Position> {
        if motion.epoch < self.epoch || motion.sequence <= self.sequence {
            return None;
        }
        self.sequence = motion.sequence;
        if motion.epoch == self.epoch {
            Some(motion.position)
        } else {
            self.future = Some(motion);
            None
        }
    }

    fn advance(&mut self) -> Option<Position> {
        self.epoch += 1;
        self.future
            .take_if(|m| m.epoch == self.epoch)
            .map(|m| m.position)
    }
}

#[derive(Default)]
struct Outbox {
    pending: Mutex<VecDeque<Event>>,
    ready: Notify,
}

impl Outbox {
    fn push(&self, event: Event) -> bool {
        let mut pending = self.pending.lock().unwrap();
        if let (Event::Move(_), Some(last @ Event::Move(_))) = (event, pending.back_mut()) {
            *last = event;
            return true;
        }
        if pending.len() >= 256 {
            return false;
        }
        pending.push_back(event);
        self.ready.notify_one();
        true
    }

    fn pop_ready(&self, allow_motion: bool) -> Option<Event> {
        let mut pending = self.pending.lock().unwrap();
        // A click or key needs the latest preceding position even during the motion interval.
        if !allow_motion && pending.len() == 1 && matches!(pending.front(), Some(Event::Move(_))) {
            return None;
        }
        pending.pop_front()
    }

    async fn next(&self, next_motion: time::Instant) -> Event {
        loop {
            let allow_motion = time::Instant::now() >= next_motion;
            if let Some(event) = self.pop_ready(allow_motion) {
                return event;
            }
            if allow_motion {
                self.ready.notified().await;
            } else {
                tokio::select! {
                    _ = self.ready.notified() => {},
                    _ = time::sleep_until(next_motion) => {},
                }
            }
        }
    }
}

struct Link {
    events: Arc<Outbox>,
    connection: Connection,
    device: Option<Device>,
}

#[derive(Clone, Default)]
pub struct Links(
    Arc<Mutex<BTreeMap<String, Link>>>,
    #[cfg(test)] Option<(String, std::sync::mpsc::Sender<Event>)>,
);

impl Links {
    #[cfg(test)]
    pub fn test_peer(name: &str) -> (Self, std::sync::mpsc::Receiver<Event>) {
        let (send, recv) = std::sync::mpsc::channel();
        (
            Self(Default::default(), Some((name.to_owned(), send))),
            recv,
        )
    }
    pub fn wake_all(&self) {
        for link in self.0.lock().unwrap().values() {
            if supports_wake(&link.connection) && link.connection.close_reason().is_none() {
                link.events.push(Event::Wake);
            }
        }
    }

    pub fn online(&self, name: &str) -> bool {
        #[cfg(test)]
        if let Some((peer, _)) = &self.1 {
            return name == peer;
        }
        self.0
            .lock()
            .unwrap()
            .get(name)
            .is_some_and(|link| link.connection.close_reason().is_none())
    }

    pub fn send(&self, name: &str, event: Event) -> bool {
        #[cfg(test)]
        if let Some((peer, tx)) = &self.1 {
            return name == peer && tx.send(event).is_ok();
        }
        let links = self.0.lock().unwrap();
        let Some(link) = links.get(name) else {
            return false;
        };
        if link.connection.close_reason().is_some() {
            return false;
        }
        if link.events.push(event) {
            return true;
        }
        link.connection
            .close(1u32.into(), b"input consumer fell behind");
        false
    }

    pub fn devices(&self) -> BTreeMap<String, Device> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(name, link)| {
                link.connection
                    .close_reason()
                    .is_none()
                    .then_some(link.device.as_ref())
                    .flatten()
                    .map(|device| (name.clone(), device.clone()))
            })
            .collect()
    }

    #[cfg(windows)]
    pub fn region_capture(&self, name: &str) -> bool {
        #[cfg(test)]
        if let Some((peer, _)) = &self.1 {
            return name == peer;
        }
        self.0.lock().unwrap().get(name).is_some_and(|link| {
            link.connection.close_reason().is_none()
                && link
                    .device
                    .as_ref()
                    .is_some_and(|device| device.region_capture)
        })
    }

    pub fn can_control(&self, name: &str) -> bool {
        self.0.lock().unwrap().get(name).is_some_and(|link| {
            link.connection.close_reason().is_none()
                && link
                    .device
                    .as_ref()
                    .is_some_and(|device| device.can_control)
        })
    }
}

fn supports_wake(connection: &Connection) -> bool {
    matches!(connection.alpn(), ALPN | WAKE)
}

struct Sink {
    headless: bool,
    owner: Option<EndpointId>,
    keys: BTreeSet<u16>,
    buttons: BTreeSet<Button>,
    last_wake: Option<time::Instant>,
    shared: Option<Shared>,
    links: Links,
}

impl Sink {
    fn handle(&mut self, peer: EndpointId, name: &str, event: Event) {
        if self.headless {
            return;
        }
        if matches!(event, Event::Wake) {
            let now = time::Instant::now();
            if self
                .last_wake
                .is_none_or(|sent| now.duration_since(sent) >= Duration::from_secs(4))
            {
                self.last_wake = Some(now);
                platform::wake_display();
            }
            return;
        }
        if self.shared.as_ref().is_some_and(|state| {
            state
                .leader(&self.links)
                .is_some_and(|leader| leader != name)
        }) {
            self.release(peer);
            return;
        }
        if let Event::Enter { .. } = event {
            if let Some(previous) = self.owner.filter(|owner| *owner != peer) {
                if self.shared.is_none() {
                    return;
                }
                self.release(previous);
            }
            #[cfg(target_os = "macos")]
            if self.owner.is_none()
                && let Some(shared) = &self.shared
            {
                shared.set_peer_cursor(true);
            }
            self.owner = Some(peer);
        }
        if self.owner != Some(peer) {
            return;
        }
        match event {
            Event::Leave => {
                self.release(peer);
                return;
            }
            Event::Key { code, down } => {
                if down {
                    self.keys.insert(code);
                } else if !self.keys.remove(&code) {
                    return;
                }
            }
            Event::Button { button, down } => {
                if down {
                    self.buttons.insert(button);
                } else if !self.buttons.remove(&button) {
                    return;
                }
            }
            Event::Heartbeat => return,
            _ => {}
        }
        platform::inject(event);
    }

    fn release(&mut self, peer: EndpointId) {
        if self.owner != Some(peer) {
            return;
        }
        for code in std::mem::take(&mut self.keys) {
            platform::inject(Event::Key { code, down: false });
        }
        for button in std::mem::take(&mut self.buttons) {
            platform::inject(Event::Button {
                button,
                down: false,
            });
        }
        self.owner = None;
        #[cfg(target_os = "macos")]
        if let Some(shared) = &self.shared {
            shared.set_peer_cursor(false);
        }
    }
}

pub async fn start(
    secret: iroh::SecretKey,
    peers: Peers,
    port: Option<u16>,
    headless: bool,
    links: Links,
    shared: Option<Shared>,
) -> Result<Endpoint> {
    let mut builder = Endpoint::builder(presets::N0)
        .secret_key(secret)
        .alpns(vec![
            ALPN.to_vec(),
            WAKE.to_vec(),
            DATAGRAMS.to_vec(),
            LEGACY.to_vec(),
        ])
        .transport_config(
            QuicTransportConfig::builder()
                .datagram_send_buffer_size(PACKET_SIZE)
                // The receive window includes QUIC's internal datagram metadata.
                .datagram_receive_buffer_size(Some(128))
                .build(),
        );
    if let Some(port) = port {
        builder = builder.bind_addr(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port))?;
    }
    let endpoint = builder
        .bind()
        .await
        .map_err(|error| anyhow::anyhow!(error))?;
    let local = endpoint.id();
    let sink = Arc::new(Mutex::new(Sink {
        headless,
        owner: None,
        keys: BTreeSet::new(),
        buttons: BTreeSet::new(),
        last_wake: None,
        shared: shared.clone(),
        links: links.clone(),
    }));
    let known: BTreeMap<_, _> = peers
        .iter()
        .map(|(name, peer)| (peer.id, name.clone()))
        .collect();
    for (name, peer) in peers.into_iter().filter(|(_, peer)| local < peer.id) {
        let (endpoint, links, sink, shared) = (
            endpoint.clone(),
            links.clone(),
            sink.clone(),
            shared.clone(),
        );
        tokio::spawn(async move {
            while !endpoint.is_closed() {
                if let Ok(Ok(connection)) = time::timeout(CONNECT_TIMEOUT, async {
                    let options = ConnectOptions::new().with_additional_alpns(vec![
                        WAKE.to_vec(),
                        DATAGRAMS.to_vec(),
                        LEGACY.to_vec(),
                    ]);
                    let connecting = endpoint
                        .connect_with_opts(peer.endpoint(), ALPN, options)
                        .await
                        .ok()
                        .context("dial failed")?;
                    connecting.await.map_err(|error| anyhow::anyhow!(error))
                })
                .await
                {
                    let _ = session(connection, true, &name, &links, &sink, shared.as_ref()).await;
                }
                time::sleep(Duration::from_secs(1)).await;
            }
        });
    }
    let listening = endpoint.clone();
    tokio::spawn(async move {
        while let Some(incoming) = listening.accept().await {
            let (links, sink, shared) = (links.clone(), sink.clone(), shared.clone());
            let known = known.clone();
            tokio::spawn(async move {
                if let Ok(Ok(connection)) = time::timeout(CONNECT_TIMEOUT, incoming).await {
                    let remote = connection.remote_id();
                    if let Some(name) = known.get(&remote).filter(|_| remote < local) {
                        let _ =
                            session(connection, false, name, &links, &sink, shared.as_ref()).await;
                    } else {
                        connection.close(2u32.into(), b"peer is not paired");
                    }
                }
            });
        }
    });
    Ok(endpoint)
}

async fn session(
    connection: Connection,
    dialed: bool,
    name: &str,
    links: &Links,
    sink: &Mutex<Sink>,
    shared: Option<&Shared>,
) -> Result<()> {
    let remote = connection.remote_id();
    let (mut outgoing, mut incoming) = time::timeout(CONNECT_TIMEOUT, async {
        if dialed {
            connection.open_bi().await
        } else {
            connection.accept_bi().await
        }
    })
    .await?
    .map_err(|error| anyhow::anyhow!(error))?;
    time::timeout(CONNECT_TIMEOUT, async {
        write_event(&mut outgoing, Event::Heartbeat).await?;
        if !matches!(read_event(&mut incoming).await?, Event::Heartbeat) {
            bail!("invalid first frame");
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    let events = Arc::new(Outbox::default());
    {
        use std::collections::btree_map::Entry;
        let mut active = links.0.lock().unwrap();
        match active.entry(name.to_owned()) {
            Entry::Vacant(entry) => {
                entry.insert(Link {
                    events: events.clone(),
                    connection: connection.clone(),
                    device: None,
                });
            }
            Entry::Occupied(_) => {
                bail!("peer already connected");
            }
        }
    }
    let fast = connection.alpn() != LEGACY;
    eprintln!("connected {name} ({remote})");
    eprintln!(
        "motion {name} {}",
        if fast { "datagrams" } else { "legacy" }
    );
    let diagnostics = async {
        loop {
            if let Some(path) = connection.paths().iter().find(|p| p.is_selected()) {
                let route = if path.is_relay() { "relay" } else { "direct" };
                eprintln!("path {name} {route} rtt={}ms", path.rtt().as_millis());
            }
            time::sleep(Duration::from_secs(5)).await;
        }
    };
    let transmit = async {
        let mut heartbeat = time::interval(Duration::from_secs(1));
        heartbeat.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        let mut next_motion = time::Instant::now();
        let mut settle = next_motion;
        let mut pending = None;
        let mut epoch = 0;
        let mut sequence = 0;
        loop {
            let event = tokio::select! {
                event = events.next(next_motion) => Some(event),
                _ = heartbeat.tick() => Some(Event::Heartbeat),
                _ = time::sleep_until(settle), if pending.is_some() => None,
            };
            if let Some(Event::Move(position)) = event {
                next_motion = time::Instant::now() + MOTION_INTERVAL;
                if fast {
                    sequence += 1;
                    let motion = Motion {
                        epoch,
                        sequence,
                        position,
                    };
                    connection
                        .send_datagram(motion.encode().into())
                        .map_err(|error| anyhow::anyhow!(error))?;
                    pending = Some(Event::Move(position));
                    settle = time::Instant::now() + SETTLE;
                    continue;
                }
            }
            // Recover a lost final sample at rest, or just before the next
            // ordered action. Heartbeats must not interrupt continuous motion.
            let correction = if matches!(event, Some(Event::Heartbeat)) {
                None
            } else {
                pending.take()
            };
            for frame in correction.into_iter().chain(event) {
                time::timeout(SESSION_TIMEOUT, write_event(&mut outgoing, frame))
                    .await
                    .context("sending input timed out")??;
                if !matches!(frame, Event::Heartbeat) {
                    epoch += 1;
                }
            }
        }
    };
    let receive = async {
        let mut motion = MotionReceiver::default();
        loop {
            // Keep a partially read stream frame alive when a datagram wins.
            let read = time::timeout(SESSION_TIMEOUT, read_event(&mut incoming));
            tokio::pin!(read);
            let event = loop {
                tokio::select! {
                    result = &mut read => break result.context("peer input and heartbeat timed out")??,
                    packet = connection.read_datagram(), if fast => {
                        let packet = packet.map_err(|error| anyhow::anyhow!(error))?;
                        if let Some(position) = Motion::decode(&packet).and_then(|m| motion.receive(m)) {
                            sink.lock().unwrap().handle(remote, name, Event::Move(position));
                        }
                    }
                }
            };
            if !matches!(event, Event::Heartbeat) {
                let mut sink = sink.lock().unwrap();
                if !matches!(event, Event::Wake) || supports_wake(&connection) {
                    sink.handle(remote, name, event);
                }
                if let Some(position) = motion.advance() {
                    sink.handle(remote, name, Event::Move(position));
                }
            }
        }
    };
    let result: Result<()> = tokio::select! {
        result = transmit => result,
        result = receive => result,
        result = exchange_settings(&connection, dialed, name, links, shared), if connection.alpn() == ALPN => result,
        _ = diagnostics => unreachable!(),
    };
    sink.lock().unwrap().release(remote);
    links.0.lock().unwrap().remove(name);
    connection.close(0u32.into(), b"session ended");
    match &result {
        Ok(()) => eprintln!("disconnected {name}"),
        Err(error) => eprintln!("disconnected {name}: {error:#}"),
    }
    result
}

#[derive(Deserialize, Serialize)]
struct Hello {
    label: String,
    device: Device,
}

// Older peers read the same top-level profile and ignore the optional geometry.
#[derive(Serialize)]
struct SettingsUpdate {
    #[serde(flatten)]
    profile: Arc<Profile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device: Option<Device>,
}

#[derive(Deserialize)]
struct SettingsGeometry {
    device: Option<Device>,
}

impl SettingsUpdate {
    fn decode(bytes: &[u8]) -> Result<Self> {
        // Deserialize the original profile directly so JSON's numeric key-map
        // keys keep their normal map-key coercion through the wire extension.
        Ok(Self {
            profile: Arc::new(serde_json::from_slice(bytes)?),
            device: serde_json::from_slice::<SettingsGeometry>(bytes)
                .ok()
                .and_then(|frame| frame.device),
        })
    }
}

async fn exchange_settings(
    connection: &Connection,
    dialed: bool,
    name: &str,
    links: &Links,
    shared: Option<&Shared>,
) -> Result<()> {
    let (mut send, mut receive) = time::timeout(CONNECT_TIMEOUT, async {
        if dialed {
            connection.open_bi().await
        } else {
            connection.accept_bi().await
        }
    })
    .await?
    .map_err(|error| anyhow::anyhow!(error))?;
    let hello = shared.map(|shared| Hello {
        label: shared.home().to_owned(),
        device: shared.device(),
    });
    let remote: Option<Hello> = time::timeout(CONNECT_TIMEOUT, async {
        write_settings(&mut send, &hello).await?;
        read_settings(&mut receive).await
    })
    .await??;
    if let (Some(shared), Some(remote)) = (shared, remote) {
        if remote.label == name && remote.device.displays.len() <= 32 {
            if let Some(link) = links.0.lock().unwrap().get_mut(name) {
                link.device = Some(remote.device);
            }
            let mut profiles = shared.profiles();
            let mut devices = shared.device_changes();
            let transmit = async {
                loop {
                    let frame = SettingsUpdate {
                        profile: profiles.borrow_and_update().clone(),
                        device: Some(devices.borrow_and_update().clone()),
                    };
                    time::timeout(CONNECT_TIMEOUT, write_settings(&mut send, &frame)).await??;
                    tokio::select! {
                        changed = profiles.changed() => changed?,
                        changed = devices.changed() => changed?,
                    }
                }
            };
            let receive_profiles = async {
                loop {
                    let update = SettingsUpdate::decode(&read_settings_bytes(&mut receive).await?)?;
                    if let Some(device) = update.device.filter(|device| device.displays.len() <= 32)
                        && let Some(link) = links.0.lock().unwrap().get_mut(name)
                    {
                        link.device = Some(device);
                    }
                    if let Err(error) = shared.receive((*update.profile).clone()) {
                        eprintln!("shared layout from {name}: {error:#}");
                    }
                }
            };
            return tokio::select! { result = transmit => result, result = receive_profiles => result };
        }
    }
    std::future::pending().await
}

async fn write_settings<T: Serialize>(stream: &mut SendStream, value: &T) -> Result<()> {
    let contents = serde_json::to_vec(value)?;
    if contents.len() > MAX_PROFILE {
        bail!("oversized shared layout");
    }
    let mut frame = Vec::with_capacity(contents.len() + 4);
    frame.extend_from_slice(&(contents.len() as u32).to_be_bytes());
    frame.extend_from_slice(&contents);
    stream
        .write_all(&frame)
        .await
        .map_err(|error| anyhow::anyhow!(error))?;
    Ok(())
}

async fn read_settings<T: DeserializeOwned>(stream: &mut RecvStream) -> Result<T> {
    Ok(serde_json::from_slice(&read_settings_bytes(stream).await?)?)
}

async fn read_settings_bytes(stream: &mut RecvStream) -> Result<Vec<u8>> {
    let length = AsyncReadExt::read_u32(stream).await? as usize;
    if length > MAX_PROFILE {
        bail!("oversized shared layout");
    }
    let mut contents = vec![0; length];
    AsyncReadExt::read_exact(stream, &mut contents).await?;
    Ok(contents)
}

async fn write_event(stream: &mut SendStream, event: Event) -> Result<()> {
    let contents = serde_json::to_vec(&event)?;
    let mut frame = Vec::with_capacity(contents.len() + 2);
    frame.extend_from_slice(&(contents.len() as u16).to_be_bytes());
    frame.extend_from_slice(&contents);
    stream
        .write_all(&frame)
        .await
        .map_err(|error| anyhow::anyhow!(error))?;
    Ok(())
}

async fn read_event(stream: &mut RecvStream) -> Result<Event> {
    let length = AsyncReadExt::read_u16(stream).await? as usize;
    let mut buffer = [0; 512];
    let frame = buffer.get_mut(..length).context("oversized input frame")?;
    AsyncReadExt::read_exact(stream, frame).await?;
    Ok(serde_json::from_slice(frame)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_carries_coordinate_space_without_changing_legacy_xy() {
        let position = Position { x: 4321, y: 54321 };
        let old: Event = serde_json::from_str(r#"{"Enter":{"x":4321,"y":54321}}"#).unwrap();
        assert!(matches!(old, Event::Enter {position:p,desktop:false} if p==position));
        let bytes = serde_json::to_vec(&Event::enter_desktop(position)).unwrap();
        let roundtrip: Event = serde_json::from_slice(&bytes).unwrap();
        assert!(matches!(roundtrip, Event::Enter {position:p,desktop:true} if p==position));
        #[derive(Deserialize)]
        enum OldEvent {
            Enter(Position),
        }
        let OldEvent::Enter(p) = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(p, position);
    }

    #[test]
    fn live_geometry_updates_preserve_the_existing_profile_format() {
        let author = iroh::SecretKey::generate().public();
        let profile = serde_json::json!({
            "version": {"sequence": 1, "author": author },
            "layout": {"displays": {}, "keymap": {"brick": {"227": 224}}}
        });
        let legacy = SettingsUpdate::decode(&serde_json::to_vec(&profile).unwrap()).unwrap();
        assert!(legacy.device.is_none());
        let update = SettingsUpdate {
            profile: legacy.profile,
            device: Some(Device {
                region_capture: true,
                platform: "mac".to_owned(),
                can_control: true,
                codec_v1: true,
                windows_virtual_available: false,
                local_swap_active: false,
                shortcut_request: None,
                shortcut_answer: None,
                displays: vec![],
                bounds: None,
            }),
        };
        let bytes = serde_json::to_vec(&update).unwrap();
        let old_peer: Profile = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(old_peer.layout.keymap["brick"][&227], 224);
        assert_eq!(old_peer.version, update.profile.version);
        let new_peer = SettingsUpdate::decode(&bytes).unwrap();
        assert_eq!(new_peer.profile.layout.keymap["brick"][&227], 224);
        assert_eq!(new_peer.device.unwrap().platform, "mac");
    }

    #[test]
    fn newer_motion_wins_and_packets_cannot_cross_clicks() {
        let mut rx = MotionReceiver::default();
        let sample = |epoch, x: u16| Motion {
            epoch,
            sequence: u64::from(x),
            position: Position { x, y: 500 },
        };
        assert_eq!(rx.receive(sample(0, 2)), Some(sample(0, 2).position));
        assert_eq!(rx.receive(sample(0, 1)), None);
        assert_eq!(rx.receive(sample(0, 2)), None);
        // A drag movement beats the reliable correction and mouse-down.
        assert_eq!(rx.receive(sample(2, 3)), None);
        assert_eq!(rx.receive(sample(2, 4)), None);
        assert_eq!(rx.advance(), None);
        assert_eq!(rx.advance(), Some(sample(2, 4).position));
        assert_eq!(rx.receive(sample(1, 5)), None);
        assert_eq!(rx.receive(sample(2, 6)), Some(sample(2, 6).position));
        assert_eq!(rx.advance(), None);
    }

    #[test]
    fn motion_packet_is_fixed_size_and_round_trips() {
        let motion = Motion {
            epoch: 7,
            sequence: u64::MAX,
            position: Position { x: 0, y: u16::MAX },
        };
        let bytes = motion.encode();
        assert_eq!(bytes.len(), PACKET_SIZE);
        assert_eq!(Motion::decode(&bytes), Some(motion));
        assert_eq!(Motion::decode(&bytes[1..]), None);
        assert_eq!(Motion::decode(&[0; PACKET_SIZE + 1]), None);
    }

    #[test]
    fn motion_burst_keeps_latest_position_and_preserves_button_order() {
        let outbox = Outbox::default();
        for x in 0..4096 {
            assert!(outbox.push(Event::Move(Position { x, y: 0 })));
        }
        assert!(outbox.pop_ready(false).is_none());
        assert!(outbox.push(Event::Button {
            button: Button::Left,
            down: true
        }));
        assert!(outbox.push(Event::Move(Position { x: 4096, y: 0 })));
        assert!(matches!(
            outbox.pop_ready(false),
            Some(Event::Move(Position { x: 4095, .. }))
        ));
        assert!(matches!(
            outbox.pop_ready(false),
            Some(Event::Button {
                button: Button::Left,
                down: true
            })
        ));
        assert!(matches!(
            outbox.pop_ready(true),
            Some(Event::Move(Position { x: 4096, .. }))
        ));
    }
}
