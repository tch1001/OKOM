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

For a stable local signing identity across rebuilds, set `OKOM_SIGN_IDENTITY` to the desired code-signing identity before running both Mac installers. The default ad hoc signature changes on rebuilds and macOS may ask for permission again.

Run this on Windows from the project directory.

```powershell
.\target\debug\one-keyboard-one-mouse.exe run --managed brick layout.json
```

Move the pointer through a shared edge to send keyboard and mouse input to the next desktop. Switching displays waits until held buttons and keys have been released. The highest-priority available device shares its physical keyboard and mouse. The Mac needs Input Monitoring permission to take the role. When a higher-priority device returns, it becomes the main device again.

## Pair another device

Run `id` on each device and exchange the two public IDs. On each device, run `pair LABEL DEVICE_ID` with the other device's ID. Match `LABEL` to the name used in the layout. For example, `BRICK` labels the Mac `mac` and the Mac labels `BRICK` `brick`. Restart the running app after pairing or unpairing. Use `peers` to see the current trusted devices and `unpair LABEL` to revoke trust.

## Display swap

Install the Mac helper with `sh macos/install-screen-swap.sh`. Allow Screen & System Audio Recording for **OKOM Display Swap** if prompted. The helper streams video only.

### Physical layouts and virtual configurations

1. Open **Edit layout and key mappings** on either computer. A physical configuration stores the positions and sizes of the monitors on your desk. Drag monitors into place and save. Creating a physical layout copies the current positions and starts with each monitor showing its own desktop.
2. Create and name a virtual configuration under that physical layout. Select each monitor, choose the desktop to show there and save. Each assignment is independent. Select the same desktop twice to mirror it, or assign three different sources to rotate the desktops. A desktop left off every monitor still exists in its operating system. Hold **Esc** to recover the original views.
3. Switch from **Virtual configurations** in the Windows tray or Mac menu bar. Each entry shows its physical layout and virtual configuration. Moving a monitor updates every configuration that uses that physical layout. Desktop assignments only change in the selected configuration. Controller priority and key mappings are shared across configurations.
4. Existing layouts start under **Desk** with **Original desktops** and, when a swap is saved, **Saved swap**. Pausing a mapping keeps it saved. Choose it again to resume. The names and assignments sync with the layout when peers reconnect.

Leave the editor open while plugging in a monitor or closing the laptop lid. Both editors refresh the canvas and desktop choices as displays come and go. A disconnected screen keeps its saved position for next time. You can only move the pointer onto a screen that the operating system reports as active. A swap that needs a missing panel waits for it to return.

macOS can expose a group of mirrored monitors as one desktop. OKOM shows that group once and uses a known member's saved position where possible. To arrange those screens independently, set them to extend the desktop in macOS Displays. Some monitors keep reporting a connection when switched off with their power button.

### Desktop sources

Choose **Mac virtual desktop** for an additional independent Mac workspace. Choose it on multiple panels to mirror that same workspace. OKOM creates one extended display while the configuration needs it, and removes it when the mapping is stopped. Use macOS Displays to arrange that workspace for dragging Mac windows. Free pointer movement follows OKOM's physical positions.

The Windows viewer catches hover events while you work on the Mac. The Mac viewer covers menus on the projected panel and hides the system cursor there. The virtual display, background cursor control and Dock cursor override rely on private macOS interfaces that may change. If the override is unavailable, the Dock may show a second cursor over its icons.

An existing Windows desktop can appear on multiple Mac monitors without a driver. To extend Windows onto a Mac panel, [set up the optional Windows virtual display](windows/virtual-display/README.md) once. In **Edit layout and key mappings**, choose a physical Mac panel, select **Windows virtual desktop** and save. Windows gains one independent 1920 × 1080 desktop at 60 Hz. You can mirror it on both Mac panels. Your physical Windows panel can still display its own desktop or a Mac desktop. OKOM disconnects the reserved output when the mapping is paused or the peer leaves.

One Windows desktop can stream to the Mac at a time. Choose an existing monitor or the reserved virtual output. OKOM positions the Windows virtual display using the active physical layout. For example, put the Dell above the laptop in OKOM and drag an app window up to reach it. Changes to the virtual display in Windows Settings are overridden while the mapping is active. Physical Windows monitors keep their native positions.

Windows needs a shared edge, so OKOM closes gaps and snaps nearly aligned tiles into place. Mirrors of a single virtual desktop share one native position. OKOM prefers an unobstructed edge near a visible Windows desktop. If a physical monitor blocks the requested position, the closest usable edge may differ from the layout. Free pointer movement still follows OKOM's physical tiles.

### Video compression

Use **Video compression** in the Windows tray or Mac menu bar. The check mark shows your preference and the menu title shows the active format while connected. Changing it restarts the video connection. The choice is saved with your shared settings and applies to all configurations.

- **Automatic** tries H.264 first and allows H.265 where supported. Both directions use the same format.
- **H.264** and **H.265 (HEVC)** request a specific video format. macOS uses VideoToolbox. Windows uses a local FFmpeg executable with NVENC or a software encoder and D3D11VA decoding. Install FFmpeg on Windows and make `ffmpeg.exe` available on PATH for video compression. The launcher also recognizes Gyan FFmpeg installed by WinGet.
- **JPEG** sends independent frames. It can be quicker to process on a fast wired network, at higher bandwidth. OKOM uses JPEG with older peers, when FFmpeg is missing or when a video codec fails. Toggle the swap off and back on to retry video.

The helpers periodically write `screen-swap-codec.json` in each device's OKOM settings folder. This reports the negotiated format, frame rates, payload bitrates and processing times. These samples exclude the full input, network and display delay.

The app targets up to 60 frames per second at 1920 × 1080. Windows targets 30 frames per second when it falls back from Desktop Duplication to screen copying.

Move the pointer through the edges shown in the layout. The cursor and keyboard follow the active desktop. The Mac receiver uses the system double-click interval for word selection and multiple clicks. Each app determines the selection for a triple-click.

During startup a small **Switching displays…** window shows that OKOM is connecting. It leaves keyboard focus alone and closes when the picture is ready. Hold **Esc** on either keyboard to cancel. On Windows, run the tray app to get this indicator while the video helper starts.

When using the Windows desktop projected on a Mac monitor, these controls open on that desktop.

| Control | Result during a swap |
|---|---|
| Click Start or Search, press the Windows key, Ctrl+Esc or Win+S | Search installed applications. Type a name, use the arrow keys and press Enter. Esc dismisses the launcher. |
| Click Task View or press Win+Tab | Pick an open window. |
| Hold Alt and press Tab | Cycle through windows. Release Alt to switch. |

The launcher searches installed apps only. Native Start pins, power actions, file search and virtual desktop management are available in the original layout. OKOM reads taskbar button positions from Windows accessibility information. If a taskbar replacement does not expose these buttons, use the keyboard shortcuts. Windows system flyouts and secure desktops can still appear on the original monitor. See the [display swap checks](windows/swap/tests/display-checks.md) for coverage and known limits.

Use **Toggle Display Swap** in either menu to pause or resume the current assignment. The keyboard shortcut is **Ctrl+Alt+F10** (**Control+Option+F10** on the Mac). Hold **Esc** for three-quarters of a second on either device with keyboard capture enabled to restore the original displays. **Stop Receiver** on macOS and **Stop controller** on Windows also close the local viewer and stop sharing input.

Video uses the `mac` SSH alias over direct Ethernet. Windows needs `screen-swap-connection.json` in the OKOM local app data folder with `wiredAddress` for the Mac Ethernet address and `hostKeyAlias` for its existing trusted IP in SSH `known_hosts`. For link-local addresses, the optional `wiredInterface` field names the Mac Ethernet interface (for example `en5`). The launcher can then ask the paired Mac for its current link-local address after an adapter reconnects. Both devices need an identical, randomly generated 32-character hexadecimal token in `screen-swap-token` in that folder. These are local settings. The video listener binds to loopback while Display Swap is enabled.

Iroh connects paired devices directly over QUIC when it can. It uses its address lookup and encrypted relay fallback when needed. An optional direct address can be supplied with `pair LABEL DEVICE_ID IP:PORT` if the other app runs with `--port PORT` and that UDP port is reachable. For a Windows controller started from the tray, put the port number in `controller-port.txt` in the app's local data directory. `run --headless` tests pairing and reconnection without desktop permissions or input injection.

## Arrange displays and remap keys

### Taking a screenshot of a Mac desktop shown on Windows

With Windows controlling the pointer, move onto the Mac image and press **Command+Shift+4** on the controlling keyboard. Use the key mapped to Command, usually the Windows key. Drag over the region to save a PNG on the Mac. Hold **Control** with the shortcut to copy it to the Mac clipboard instead. Tap **Esc** to cancel a selection. Holding **Esc** for 750 ms still restores the original desktops.

The crosshair and outline are drawn locally. OKOM crops the Mac frame before video compression, so the screenshot excludes the Windows viewer, pointer and outline. The captured detail is limited by the Mac capture resolution. The saved file uses the Mac screenshot folder (Desktop by default). If macOS denies folder access, OKOM copies the image to the Mac clipboard. This shortcut supports a rectangular selection. Other macOS screenshot modes, including Space for window selection, are outside this feature.

### Display shortcuts

In **Edit layout and key mappings → Display shortcuts**, choose a virtual configuration, click **Press key**, and press a function key without modifiers. Use **Clear** to free a key before assigning it elsewhere. **Save shortcuts** syncs every assignment without changing the active display mapping. Shortcuts stay with a renamed preset. A new copy starts unassigned.

On a VIA keyboard, assign spare keys to individual F13 through F20 keycodes (e.g. `KC_F13`). These work with either keyboard host. Windows also supports F21 through F24. You can bind F1 through F11, which consumes their unmodified presses while OKOM runs. Shortcuts apply to every attached keyboard that sends the same key. F12 and Esc are reserved. Hold Esc for 750 ms on either computer running OKOM with keyboard access to restore native desktops.

For a monitor in another room, leave its cable connected to one computer and enable an extended desktop there. In OKOM, save two virtual configurations using the same physical layout. Set the monitor's source to Windows in one and macOS in the other. Give each its own key. Displays mirrored by the operating system share a single source until you separate them in display settings.

### Layout files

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

Each monitor gets its own tile. New tiles use the operating system's logical desktop dimensions, which can differ from the panel's physical resolution on Retina displays. OKOM places a new monitor at the nearest free edge if its initial position is occupied. You can put another computer between two screens on the same device. Touching edges are allowed. Saving keeps each monitor's placement across reconnects.

Free pointer movement uses the OKOM tiles. While a mouse button is held, the pointer stays on that computer and follows its operating system's display arrangement for window dragging. Swapping two monitors exchanges the desktops at those positions. All other monitors stay accessible at their original edges. If the lower screen is narrower, cross through the part of the edge that touches it.

Volume up, volume down, and mute are shared. Windows secure desktops and elevated applications can reject synthetic input from a normal app. System login screens are outside the supported desktop session.
