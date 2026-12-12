mod config;
mod controller;
mod input;
mod network;
mod platform;
mod wake;

use anyhow::{Context, Result, bail};
use std::path::Path;

const HELP: &str = "one-keyboard-one-mouse
  id                                  Show this device's pairing ID
  pair LABEL DEVICE_ID [IP:PORT]      Trust a device and optionally add a direct address
  unpair LABEL                        Remove a paired device
  peers                               List paired devices
  display                             Show the local desktop dimensions
  run [--port PORT]                   Receive input from paired devices
  run --control LABEL LAYOUT.json [--port PORT]
                                      Share this device's physical input
  run --headless [--port PORT]         Test pairing without touching the desktop

Pair both ways. Press F12 while on a remote display to return to the local display.";

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let Some(command) = args.next() else {
        println!("{HELP}");
        return Ok(());
    };
    if matches!(command.as_str(), "help" | "--help" | "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let state = config::state_dir()?;
    let secret = config::identity(&state)?;
    match command.as_str() {
        "id" => println!("{}", secret.public()),
        "pair" => {
            let label = args.next().context("missing peer label")?;
            let id = args.next().context("missing device ID")?.parse()?;
            let address = args.next().map(|value| value.parse()).transpose()?;
            if args.next().is_some() {
                bail!("unexpected pairing argument");
            }
            config::pair(&state, secret.public(), label, config::Peer { id, address })?;
        }
        "unpair" => {
            let label = args.next().context("missing peer label")?;
            let mut paired = config::peers(&state)?;
            if paired.remove(&label).is_none() {
                bail!("no peer named {label}");
            }
            config::save_peers(&state, &paired)?;
        }
        "peers" => {
            for (label, peer) in config::peers(&state)? {
                println!("{label}\t{}", peer.id);
            }
        }
        "display" => {
            println!("{}", serde_json::to_string(&platform::bounds()?)?);
        }
        "run" => {
            let mut headless = false;
            let mut port = None;
            let mut control = None;
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--headless" => headless = true,
                    "--port" => port = Some(args.next().context("missing port")?.parse::<u16>()?),
                    "--control" => {
                        let label = args.next().context("missing local display label")?;
                        let path = args.next().context("missing layout file")?;
                        control = Some((label, path));
                    }
                    _ => bail!("unknown run argument {arg}"),
                }
            }
            if headless && control.is_some() {
                bail!("--headless and --control cannot be combined");
            }
            if !headless {
                platform::initialize(control.is_some())?;
            }
            let links = network::Links::default();
            let controller = control
                .map(|(label, path)| {
                    let layout = controller::Layout::watch(Path::new(&path), &label)?;
                    let bounds = platform::bounds()?;
                    Ok::<_, anyhow::Error>(controller::Controller::new(
                        layout,
                        label,
                        bounds,
                        links.clone(),
                        wake::Packets::load(&state)?,
                    ))
                })
                .transpose()?;
            let endpoint =
                network::start(secret, config::peers(&state)?, port, headless, links).await?;
            eprintln!("listening as {}", endpoint.id());
            let result = if let Some(controller) = controller {
                platform::run_capture(controller)
            } else {
                tokio::signal::ctrl_c().await.map_err(Into::into)
            };
            endpoint.close().await;
            result?;
        }
        _ => bail!("unknown command {command}\n{HELP}"),
    }
    Ok(())
}
