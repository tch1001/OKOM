# Display swap checks

Use the saved swap with Windows on the Dell and the Mac desktop on the Windows laptop. Keep a harmless text window open on each desktop so a misplaced click or keystroke is visible. Hold Esc on either keyboard to restore the original layout.

## Startup and recovery

| Exercise | Expected behavior |
|---|---|
| Start via hotkey, menu and layout editor | The loading window leaves focus where it was. The first picture replaces the indicator. No confirmation dialog or empty black viewer. |
| Cancel during startup, then restart | Both indicators close. Only the newest assignment can signal readiness. |
| Change from a two-way swap to a mirror or rotation | The helper compares the entire request. Changing only a destination must restart the old mapping. |
| Turn the built-in panel off and on | Input stays on the selected desktop. A missing panel cannot be reached through another edge. |
| Stop the receiver, interrupt the connection or close a viewer | Stop releases the cursor and input. A failed launch cannot leave a permanent progress window. |

## Check both ends of the video link

| Exercise | Expected behavior |
|---|---|
| Click the Windows logo, press Win or Ctrl+Esc | One searchable Apps window appears on the Windows desktop. Type a few letters, press Esc, reopen and click away. |
| Open another pinned app, change taskbar alignment or scale and repeat | The actual button positions determine the hit targets. Adjacent pinned apps and gaps retain their normal clicks. |
| Click Search or use Win+S | Only the projected search field gets keyboard focus. Check Win+Shift+S separately. |
| Click Task View or use Win+Tab | A window picker appears on the Windows desktop. Choose a window or dismiss it. |
| Alt+Tab, Shift+Alt+Tab and Cmd+Tab | The intended desktop alone switches apps. Test releasing the modifier and cancelling with Esc. |
| Open tray menus, app context menus and tooltips | The viewer covers ordinary popups on the physical host. Clicking away or returning to the other desktop dismisses OKOM's menu. |
| Cross a screen edge, hover over the Dock, drag a window and select text | A single pointer tracks the active desktop. The obscured desktop receives no hover while the pointer is over the viewer. |
| Cmd+Shift+4 over the Mac picture | A crosshair stays within the picture. Esc cancels. Use a synthetic test pattern for checking saved pixels. |
| Enter and leave browser fullscreen, minimize and restore | Look for flashes, sustained duplicates, lost input and changes in focus. Check the menu bar and Dock on return. |
| Repeat with original desktops | Native Start, Search, taskbar buttons, shortcuts and mouse actions work normally. |

## Limits to retest across operating system updates

- Start, Search and Task View use OKOM replacements. Their scope is opening apps and choosing windows. Right-click system menus, Widgets, Quick Settings, notification center, system media overlays, desktop previews and native screen snipping are separate Windows surfaces.
- Ordinary topmost windows can still be overtaken by system UI. macOS fullscreen transitions can also briefly show a system animation above the viewer. A swap is not a privacy boundary.
- The app leaves sign-in, secure desktop prompts, protected video and system notification preferences under operating system control.
- Run `cargo test --locked` on both hosts. On Windows, `windows/swap/tests/verify-ui.ps1` exercises the progress window against temporary requests and checks taskbar button discovery without generating clicks.
