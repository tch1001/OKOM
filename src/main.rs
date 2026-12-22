mod config;
mod configurations;
mod controller;
mod editor;
mod input;
mod network;
mod platform;
mod shared;
mod swap;
mod topology;
mod wake;
#[cfg(windows)]
mod windows_virtual;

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
  run --managed LABEL LAYOUT.json [--port PORT]
                                      Sync layout and elect the input controller
  layout                              Open the local layout editor
  run --headless [--port PORT]         Test pairing without touching the desktop

Pair both ways. Press F12 while on a remote display to return to the local display.";

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args.next();
    #[cfg(target_os = "macos")]
    if platform::is_menu_bar_bundle()
        && matches!(command.as_deref(), None | Some("--start-at-login"))
    {
        platform::run_menu_bar(command.is_some());
        return Ok(());
    }
    let Some(command) = command else {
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
        "layout" => {
            #[cfg(windows)]
            std::process::Command::new("target/windows-layout-editor.exe")
                .arg(state.join("native-layout.json"))
                .spawn()
                .context("open the layout editor from the Windows tray to build it")?;
            #[cfg(target_os = "macos")]
            platform::run_layout_editor(&state)?;
        }
        "run" => {
            let mut headless = false;
            let mut port = None;
            let mut control = None;
            let mut managed = false;
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--headless" => headless = true,
                    "--port" => port = Some(args.next().context("missing port")?.parse::<u16>()?),
                    "--control" | "--managed" => {
                        managed = arg == "--managed";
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
            let mut can_control = control.is_some();
            if !headless && managed {
                platform::initialize(false)?;
                if let Err(error) = platform::initialize(true) {
                    can_control = false;
                    eprintln!("{error:#}; starting as a receiver");
                }
            } else if !headless {
                platform::initialize(can_control)?;
            }
            let links = network::Links::default();
            let shared = if managed {
                let (label, path) = control.as_ref().context("missing managed layout")?;
                Some(shared::Shared::open(
                    &state,
                    Path::new(path),
                    label.clone(),
                    secret.public(),
                    shared::Device {
                        region_capture: cfg!(target_os = "macos"),
                        codec_v1: true,
                        windows_virtual_available: false,
                        platform: if cfg!(windows) { "windows" } else { "mac" }.into(),
                        can_control,
                        local_swap_active: false,
                        shortcut_request: None,
                        shortcut_answer: None,
                        displays: platform::displays(),
                        bounds: platform::bounds().ok(),
                    },
                    cfg!(windows),
                )?)
            } else {
                None
            };
            let swap_view = swap::watch_view(&state);
            #[cfg(windows)]
            let _monitor = shared
                .as_ref()
                .map(|s| windows_virtual::start(s.clone(), links.clone()));
            if let Some(shared) = &shared {
                #[cfg(target_os = "macos")]
                shared.monitor_displays();
                editor::start(&state, shared.clone(), links.clone());
                swap::manage(
                    &state,
                    std::env::current_dir()?,
                    shared.clone(),
                    links.clone(),
                );
            }
            let controller = control
                .filter(|_| can_control)
                .map(|(label, path)| {
                    let layout = match &shared {
                        Some(shared) => shared.layouts(),
                        None => controller::Layout::watch(Path::new(&path), &label)?,
                    };
                    let bounds = platform::bounds()?;
                    Ok::<_, anyhow::Error>(controller::Controller::new(
                        layout,
                        label,
                        bounds,
                        links.clone(),
                        wake::Packets::load(&state)?,
                        swap_view,
                        shared.clone(),
                        swap::publish_cursor(&state),
                    ))
                })
                .transpose()?;
            let endpoint = network::start(
                secret,
                config::peers(&state)?,
                port,
                headless,
                links,
                shared,
            )
            .await?;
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
