# One extra Windows desktop

OKOM can extend Windows onto a Mac panel at 1920 × 1080 and 60 Hz. The optional [Virtual Display Driver](https://github.com/VirtualDrivers/Virtual-Display-Driver) creates a Windows monitor. OKOM captures that monitor and directs the image to the selected panel. Mirroring an existing Windows desktop needs no driver. Multiple mirrors still share one desktop.

This setup reserves **one dedicated output** on x64 Windows. Use the stock monitor identity and a single output. Keep a physical screen primary. If another application uses this driver, leave that installation alone. OKOM disconnects its reserved output whenever a configuration no longer needs it.

## Install once

Run commands from the repository root. Stop any screen sharing or display swap first. Installation and changes to active displays can briefly blank a screen or move windows. The [driver maintainers](https://github.com/VirtualDrivers/Virtual-Display-Driver/blob/26.12.3/README.md) recommend removing VDD before major GPU or chipset driver updates.

1. Build the helper and optionally verify the upstream download in a normal x64 PowerShell session.

   ```powershell
   .\windows\virtual-display\build.ps1 -Test
   .\windows\virtual-display\setup.ps1
   ```

   This downloads the [26.12.3 x64 driver-only ZIP](https://github.com/VirtualDrivers/Virtual-Display-Driver/releases/tag/26.12.3) for verification, then removes the temporary files. Its SHA-256 is `9238068c6288e05445381e7bfb111d71e1a554d44f5f9293d5156d181c83c066`. The script checks all four file hashes and requires valid SignPath Foundation signatures on the catalog and driver DLL. This is a third-party user-mode display driver.

2. Review the script and `InstallAdapter.cs`. For a new installation only, run the following command in an administrator x64 PowerShell session.

   ```powershell
   .\windows\virtual-display\setup.ps1 -Install
   ```

   This downloads and verifies the same package again, installs to `C:\VirtualDisplayDriver` and registers one `Root\MttVDD` adapter through [SetupAPI](https://learn.microsoft.com/en-us/windows/win32/api/setupapi/nf-setupapi-setupdicreatedeviceinfow) and [Newdev](https://learn.microsoft.com/en-us/windows/win32/api/newdev/nf-newdev-updatedriverforplugandplaydevicesw). Windows may ask for publisher approval. Stop if Windows rejects the signature. Keep certificate stores, driver signing, Secure Boot and script policy unchanged. The script refuses an existing adapter or destination folder and leaves restart decisions to you.

   If scripts are blocked, use the [upstream manual installation guide](https://github.com/VirtualDrivers/Virtual-Display-Driver/wiki/Installation) with the same verified package. Extract the four files to `C:\VirtualDisplayDriver`. In Device Manager choose **Action → Add legacy hardware → Install the hardware that I manually select → Display adapters → Have Disk**. Choose `MttVDD.inf` and install **Virtual Display Driver**. Leave existing display adapters untouched.

3. In **Settings → System → Display**, keep a physical screen as the main display. Set the new virtual display to **Extend**. As the usual Windows user, reserve it for OKOM and disconnect the idle output.

   ```powershell
   .\target\windows-virtual-display.exe register | Out-String
   .\target\windows-virtual-display.exe stop | Out-String
   .\target\windows-virtual-display.exe status | Out-String
   ```

   The idle result should be `{"available":true,"display":null,"error":null}`. Open OKOM's layout editor and assign the Windows virtual desktop to a Mac panel. If the option is missing, wait for the next device refresh. The Windows monitor appears as an extended desktop in Windows while in use. The Mac panel keeps its macOS identity.

## Stop or remove

Stop the mapping and exit OKOM first. To return the adapter to manual control, run the following commands in the usual Windows account.

```powershell
.\target\windows-virtual-display.exe stop | Out-String
.\target\windows-virtual-display.exe unregister | Out-String
```

To [remove the dedicated driver](https://github.com/VirtualDrivers/Virtual-Display-Driver/wiki/Uninstalling-Virtual-Display-Driver), open **Device Manager → Display adapters → Virtual Display Driver → Uninstall device**. Select driver package removal only if no other software depends on it. Delete the four setup files in `C:\VirtualDisplayDriver` only if they belong to this installation. No OKOM service, scheduled task or certificate needs removal. If the display becomes unusable after an update, boot Windows in Safe Mode and uninstall the dedicated adapter.

## Helper contract

`target\windows-virtual-display.exe` runs without a console or elevation. Redirect stdout to read its single UTF-8 JSON line. An error sets `error` and exit code 1. PowerShell's `| Out-String` waits for the GUI-subsystem executable and shows its output.

| Operation | Behavior |
| --- | --- |
| `status` | Reports availability and the active GDI name, or `null` while detached. Unregistered systems report `available=false`. |
| `register` | Validates a single stock MTT1337 extended output and saves its adapter key in `%LOCALAPPDATA%\OKOM\virtual-display.txt`. |
| `ensure 1920 1080 x y` | Attaches or moves the reserved screen to signed Windows desktop coordinates and verifies the position, size and 60 Hz mode. For example, `ensure 1920 1080 0 -1080` places it immediately above the primary display. |
| `ensure 1920 1080` | Manual compatibility mode. Keeps a matching active display in place. Attaches a new display to the right of the rightmost screen. |
| `stop` | Disconnects the reserved secondary output. Repeating it is safe. |
| `unregister` | Forgets the per-user reservation. Leaves driver and display settings intact. |

OKOM computes the position from the physical tiles assigned to the Windows virtual desktop and the native bounds of the connected Windows monitors. It reconciles the position on layout changes, reconnection and manual changes in Windows Settings. A single virtual output can have only one native position even when mirrored. The helper rejects gaps, corner-only contact and overlapping screens.

Activation appends the reserved output to the live [Windows display path list](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setdisplayconfig). A move at the same resolution uses [DM_POSITION](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-changedisplaysettingsexw) on that output alone. Detachment uses a [zero-sized secondary display mode](https://learn.microsoft.com/en-us/windows/win32/gdi/enumeration-and-display-control). The helper verifies the result by enumerating displays again. If the adapter identity changes after reinstallation, repeat registration. If a crash leaves the desktop active, run `stop` or disconnect that display through Windows Settings.
