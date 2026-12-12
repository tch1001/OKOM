use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{
    net::{Ipv4Addr, UdpSocket},
    path::Path,
    sync::mpsc::{SyncSender, sync_channel},
    time::{Duration, Instant},
};

#[derive(Deserialize)]
struct Target {
    source: Ipv4Addr,
    broadcast: Ipv4Addr,
    mac: String,
    #[cfg(target_os = "macos")]
    interface: Option<String>,
}

pub struct Packets(Option<SyncSender<()>>);

impl Packets {
    pub fn load(state: &Path) -> Result<Self> {
        let file = state.join("wake.json");
        let contents = match std::fs::read(&file) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Self(None)),
            Err(error) => return Err(error.into()),
        };
        let targets: Vec<Target> =
            serde_json::from_slice(&contents).context("invalid wake.json")?;
        let mut configured = Vec::new();
        for target in targets {
            let payload = magic_packet(&target.mac)?;
            configured.push((target, payload));
        }
        let (sender, receiver) = sync_channel(1);
        std::thread::Builder::new()
            .name("wake-on-lan".into())
            .spawn(move || {
                while receiver.recv().is_ok() {
                    for (target, payload) in &configured {
                        let sent = UdpSocket::bind((target.source, 0)).and_then(|socket| {
                            #[cfg(target_os = "macos")]
                            if let Some(interface) = &target.interface {
                                bind_macos_interface(&socket, interface)?;
                            }
                            socket.set_broadcast(true)?;
                            socket.send_to(payload, (target.broadcast, 9))
                        });
                        match sent {
                            Ok(_) => eprintln!("sent Wake-on-LAN on {}", target.source),
                            Err(error) => eprintln!("Wake-on-LAN on {}: {error}", target.source),
                        }
                    }
                }
            })?;
        Ok(Self(Some(sender)))
    }

    pub fn send(&self) {
        if let Some(sender) = &self.0 {
            let _ = sender.try_send(());
        }
    }
}

#[cfg(target_os = "macos")]
fn bind_macos_interface(socket: &UdpSocket, name: &str) -> std::io::Result<()> {
    use std::{
        ffi::{CString, c_char, c_void},
        io,
        os::fd::AsRawFd,
    };
    unsafe extern "C" {
        fn if_nametoindex(name: *const c_char) -> u32;
        fn setsockopt(
            socket: i32,
            level: i32,
            option: i32,
            value: *const c_void,
            length: u32,
        ) -> i32;
    }
    const IPPROTO_IP: i32 = 0;
    const IP_BOUND_IF: i32 = 25;
    let name =
        CString::new(name).map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let index = unsafe { if_nametoindex(name.as_ptr()) };
    if index == 0 {
        return Err(io::Error::last_os_error());
    }
    let value = (&index as *const u32).cast::<c_void>();
    if unsafe {
        setsockopt(
            socket.as_raw_fd(),
            IPPROTO_IP,
            IP_BOUND_IF,
            value,
            size_of::<u32>() as u32,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn magic_packet(mac: &str) -> Result<[u8; 102]> {
    let parts: Vec<_> = mac.split([':', '-']).collect();
    if parts.len() != 6 || parts.iter().any(|part| part.len() != 2) {
        bail!("invalid Wake-on-LAN MAC address");
    }
    let mut address = [0; 6];
    for (byte, part) in address.iter_mut().zip(parts) {
        *byte = u8::from_str_radix(part, 16).context("invalid Wake-on-LAN MAC address")?;
    }
    let mut packet = [255; 102];
    for copy in packet[6..].chunks_exact_mut(6) {
        copy.copy_from_slice(&address);
    }
    Ok(packet)
}

#[derive(Default)]
pub struct Shake {
    since: Option<Instant>,
    last_wake: Option<Instant>,
    direction: i32,
    distance: u32,
    strokes: u8,
}

impl Shake {
    pub fn observe(&mut self, dx: i32, now: Instant) -> bool {
        let amount = dx.unsigned_abs();
        if amount < 2
            || self
                .last_wake
                .is_some_and(|last| now.duration_since(last) < Duration::from_secs(8))
        {
            return false;
        }
        if self
            .since
            .is_none_or(|since| now.duration_since(since) > Duration::from_millis(850))
        {
            self.since = Some(now);
            self.distance = 0;
            self.direction = dx.signum();
            self.strokes = 0;
        }
        if self.direction != dx.signum() {
            self.strokes = if self.distance >= 95 {
                self.strokes + 1
            } else {
                0
            };
            self.direction = dx.signum();
            self.distance = 0;
        }
        self.distance = self.distance.saturating_add(amount);
        if self.strokes < 3 || self.distance < 95 {
            return false;
        }
        self.last_wake = Some(now);
        self.since = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_packet_contains_sync_bytes_and_sixteen_copies() {
        let packet = magic_packet("01:23:45:67:89:ab").unwrap();
        assert_eq!(&packet[..6], &[255; 6]);
        assert!(
            packet[6..]
                .chunks_exact(6)
                .all(|part| part == [1, 35, 69, 103, 137, 171])
        );
        assert!(magic_packet("01:23:45").is_err());
    }

    #[test]
    fn shake_needs_four_large_strokes_and_has_a_cooldown() {
        let now = Instant::now();
        let mut shake = Shake::default();
        for (i, dx) in [120, -120, 120].into_iter().enumerate() {
            assert!(!shake.observe(dx, now + Duration::from_millis(i as u64 * 100)));
        }
        assert!(shake.observe(-120, now + Duration::from_millis(300)));
        assert!(!shake.observe(120, now + Duration::from_secs(1)));
        let mut small = Shake::default();
        for (i, dx) in [12, -12, 12, -12, 12].into_iter().enumerate() {
            assert!(!small.observe(dx, now + Duration::from_millis(i as u64 * 100)));
        }
    }
}
