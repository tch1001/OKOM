# One Keyboard One Mouse

Share a physical keyboard and mouse between Windows and macOS desktops. Every device runs the same app. Choose the device that currently has the physical keyboard and mouse as the controller. Other devices receive input when the pointer moves onto their configured displays.

## Run the paired computers

Launch the commands in the logged-in desktop sessions. On macOS, approve Accessibility for receiving input and Input Monitoring when using the Mac as the controller. Restart the app after changing permissions.

Open **Edit layout and key mappings** from the Windows tray or Mac menu bar. Drag displays into place, edit their coordinates, set controller priority, or remap keys by destination. **Save layout** applies the layout and shares it with paired devices. The Windows tray also opens the `ssh mac` and `ssh home` shortcuts.

With the mouse and keyboard on `BRICK`, install the Mac receiver from the project directory.

```sh
sh macos/install-menu-bar.sh --login
```

The keyboard icon in the macOS menu bar starts, stops, or restarts the receiver. It can also open the project folder and receiver log. Approve Accessibility for **One Keyboard One Mouse** when prompted. If you already have a receiver running from this project's Terminal command, the menu app takes over once it has permission. The optional `--login` argument enables **Start at Login**, which you can toggle from the menu.

Run this on Windows from the project directory.

```powershell
.\target\debug\one-keyboard-one-mouse.exe run --managed brick layout.json
```

Move the pointer through a shared edge to send keyboard and mouse input to the next desktop. Switching displays waits until held buttons and keys have been released. The highest-priority available device shares its physical keyboard and mouse. The Mac needs Input Monitoring permission to take the role. When a higher-priority device returns, it becomes the main device again.

## Pair another device

Run `id` on each device and exchange the two public IDs. On each device, run `pair LABEL DEVICE_ID` with the other device's ID. Match `LABEL` to the name used in the layout. For example, `BRICK` labels the Mac `mac` and the Mac labels `BRICK` `brick`. Restart the running app after pairing or unpairing. Use `peers` to see the current trusted devices and `unpair LABEL` to revoke trust.

## Display swap

**OKOM Display Swap** shows the selected Windows desktop on one Mac display and the desktop from that Mac display on Windows. Each device has its own display selector. The app targets up to 60 frames per second at 1920 × 1080. Windows targets 30 frames per second when it falls back from Desktop Duplication to screen copying.

Install the Mac preview once with `sh macos/install-screen-swap.sh`. In the layout editor on either computer, select one monitor from each device and click **Swap displays**. Allow Screen & System Audio Recording for OKOM Display Swap if macOS prompts. The preview streams video only.

Move the pointer through the edges shown in **Arrangement**. The cursor and keyboard follow the active desktop. While the Windows desktop is shown on the Mac, hold **Alt** and press **Tab** to pick a window, then release **Alt** to switch. Tapping the Windows key opens the Windows Apps folder on the projected desktop. Use **Toggle Display Swap** in the Windows tray or Mac menu bar to reuse your saved monitors. The keyboard shortcut is **Ctrl+Alt+F10** (**Control+Option+F10** on the Mac). Hold **Esc** on the main device for three-quarters of a second to stop the swap.

The preview uses the `mac` SSH alias over direct Ethernet. Windows needs `screen-swap-connection.json` in the OKOM local app data folder with `wiredAddress` for the Mac Ethernet address and `hostKeyAlias` for its existing trusted IP in SSH `known_hosts`. Both devices need an identical, randomly generated 32-character hexadecimal token in `screen-swap-token` in that folder. These are local settings. The video listener binds to loopback while Display Swap is enabled.

Iroh connects paired devices directly over QUIC when it can. It uses its address lookup and encrypted relay fallback when needed. An optional direct address can be supplied with `pair LABEL DEVICE_ID IP:PORT` if the other app runs with `--port PORT` and that UDP port is reachable. For a Windows controller started from the tray, put the port number in `controller-port.txt` in the app's local data directory. `run --headless` tests pairing and reconnection without desktop permissions or input injection.

## Arrange displays and remap keys

Copy `layout.example.json` to `layout.json` to seed the layout. Managed mode stores edits in `shared-layout.json` in each device's OKOM data directory. Peers exchange their latest saved layout when they reconnect. Concurrent edits converge to the higher revision, with a deterministic device-ID tie-break at the same revision. The `display` command prints local desktop dimensions. Coordinates increase to the right and down. Use negative coordinates for displays to the left or above, and offset rectangles to control which parts of their edges connect.

Each destination in `keymap` maps source USB HID keyboard codes to destination codes. Unlisted keys retain their usual physical key mapping. Use an empty `keymap` to keep all defaults.

| Key | Left | Right |
| --- | --- | --- |
| Control | 224 | 228 |
| Shift | 225 | 229 |
| Alt or Option | 226 | 230 |
| Windows or Command | 227 | 231 |

The example maps Windows Control to Mac Command for shortcuts and Mac Command to Windows Control. F12 is reserved for returning home while the pointer is remote.

## Wake displays and sleeping devices

Shake the physical mouse left and right twice quickly to ask connected peers to wake their displays. For a sleeping PC or Mac with Wake-on-LAN enabled, add an entry for its Ethernet MAC address to `wake.json` in the controller's local app data directory. A wake packet is sent through the configured local Ethernet interface when the same gesture is detected. For example, with `192.168.77.1/30` on the controller:

```json
[
  { "source": "192.168.77.1", "broadcast": "192.168.77.3", "mac": "02:00:00:00:00:02" }
]
```

On macOS, add an `interface` field such as `"en5"` when routes to that broadcast address overlap. Restart the controller after changing `wake.json`. Network wake from system sleep depends on the target's network hardware and power settings. The receiver runs in a signed-in desktop session. Waking the screen does not unlock it.

## Build

Run `cargo build --locked` and `cargo test --locked` from the project directory. macOS needs the Xcode command-line tools. Windows needs a Rust-compatible native toolchain. With GNU Rust, use a matching MinGW-w64 GCC toolchain and put its `bin` directory on `PATH` before running Cargo.

The repository can be shared without credentials. Each device stores its identity and trust list in its local application data directory. `OKOM_STATE` can point to a separate directory for testing.

## Current limits

The arrangement uses one logical desktop rectangle per device. The swap picker can select individual monitors within a desktop. Volume up, volume down, and mute are shared. Windows secure desktops and elevated applications can reject synthetic input from a normal app. System login screens are outside the supported desktop session.
