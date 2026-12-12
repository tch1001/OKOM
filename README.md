# One Keyboard One Mouse

Share a physical keyboard and mouse between Windows and macOS desktops. Every device runs the same app. Choose the device that currently has the physical keyboard and mouse as the controller. Other devices receive input when the pointer moves onto their configured displays.

## Run the paired computers

Launch the commands in the logged-in desktop sessions. On macOS, approve Accessibility for receiving input and Input Monitoring when using the Mac as the controller. Restart the app after changing permissions.

On Windows, open **Edit layout and key mappings** from the One Keyboard One Mouse system tray menu. Drag displays to arrange them, enter precise positions in **Display settings**, or select a display to edit its keys. **Save and apply** writes `layout.json`. The running controller picks up valid changes without reconnecting. Look under the taskbar's **Show hidden icons** arrow if needed. The tray also starts or stops the controller and opens the `ssh mac` and `ssh home` shortcuts.

With the mouse and keyboard on `BRICK`, run this on the Mac from the project directory.

```sh
./target/debug/one-keyboard-one-mouse run
```

Run this on Windows from the project directory.

```powershell
.\target\debug\one-keyboard-one-mouse.exe run --control brick layout.json
```

Move the pointer through the shared edge. Press **F12** while controlling a remote display to return to the physical keyboard's computer. Switching displays waits until held buttons and keys have been released. If a peer disconnects, the controller can keep using reachable peers, and the disconnected device can reconnect when it comes back. To move the physical-controller role to the Mac, restart the Mac app with `run --control mac layout.json` and run Windows in receive mode.

## Pair another device

Run `id` on each device and exchange the two public IDs. On each device, run `pair LABEL DEVICE_ID` with the other device's ID. Match `LABEL` to the name used in the layout. For example, `BRICK` labels the Mac `mac` and the Mac labels `BRICK` `brick`. Restart the running app after pairing or unpairing. Use `peers` to see the current trusted devices and `unpair LABEL` to revoke trust.

Iroh connects paired devices directly over QUIC when it can. It uses its address lookup and encrypted relay fallback when needed. An optional direct address can be supplied with `pair LABEL DEVICE_ID IP:PORT` if the other app runs with `--port PORT` and that UDP port is reachable. For a Windows controller started from the tray, put the port number in `controller-port.txt` in the app's local data directory. `run --headless` tests pairing and reconnection without desktop permissions or input injection.

## Arrange displays and remap keys

Copy `layout.example.json` to `layout.json` and edit the rectangles on both computers if either may become the controller. The `display` command prints the local desktop dimensions. Coordinates increase to the right and down. Use negative coordinates for displays to the left or above, and offset the rectangles to control which parts of their edges connect. The pointer can cross into the nearest online rectangle in the direction of travel when their edge spans align. The controller reloads a valid saved layout and brings the cursor home if it was on another device.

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

The layout uses one logical desktop rectangle per device. Multiple displays attached to the same computer share that rectangle. Use one physical controller at a time. The controller role is selected on startup. Volume up, volume down, and mute are shared; other media keys and some platform-specific keys are outside the shared keyboard table. Windows secure desktops and elevated applications can reject synthetic input from a normal app. System login screens are outside the supported desktop session.
