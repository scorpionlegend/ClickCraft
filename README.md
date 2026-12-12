# ClickCraft

ClickCraft is a native Rust desktop macro recorder for Windows, macOS, and Linux. Record mouse movement, clicks, scrolling, and keyboard input, then replay it without writing a script.

## Run

Install the [Rust toolchain](https://rustup.rs/) and run:

```sh
cargo run --release
```

The executable is produced in `target/release` (`clickcraft.exe` on Windows). Build on the operating system you intend to run it on.

## Releases

The [GitHub Releases](https://github.com/scorpionlegend/ClickCraft/releases) page publishes:

- **Windows x86-64:** standalone `.exe` and `.msi` installer.
- **macOS:** separate Intel and Apple silicon `.dmg` images and `.pkg` installers. The DMG includes the app, an Applications shortcut, and the installer package.
- **Linux x86-64:** standalone executable, `.tar.gz`, AppImage, Debian `.deb`, RPM `.rpm`, and Flatpak bundle.

The Windows and macOS downloads are currently unsigned; Windows may show a SmartScreen warning, and macOS may warn that the app is not notarized. Trusted macOS distribution requires an Apple Developer ID signing certificate and notarization.

Because macOS releases are unsigned, Accessibility permission may not carry over after an update. If ClickCraft is already listed but input does not work, remove its old entry, add the updated app again, and restart it. Consistently signing future releases with the same Developer ID can help macOS recognize updates as the same app; the first signed release may still need to be authorized again.

The Release workflow can also be run manually to test packaging without publishing a release. The RPM metadata records that no project license has been declared.

## Updates

On Windows, macOS, and Linux, open **Settings** in the app and enable **Automatically install updates when idle** to check for the latest GitHub release at startup and install it when the app is idle and has no unsaved recording. You can also use **Check now** and install an available update directly in the app. Updates are downloaded from the project's GitHub Releases and verified against `SHA256SUMS.txt`; the app does not open a download page. Native installers may request administrator approval. Automatic updates are off by default.

### Platform requirements

- **Windows:** Run in an interactive desktop session. Windows may block input into applications running at a higher privilege level; use an appropriate matching privilege level.
- **macOS:** Grant the launching application (for example Terminal, or the ClickCraft app if packaged) access under **System Settings → Privacy & Security → Accessibility** and, if requested, **Input Monitoring**. If the app reports that Accessibility access is required, use **Open Accessibility Settings** to open the relevant panel and enable ClickCraft; you may need to add the app with the plus button. Quit and restart ClickCraft after changing permissions. Some secure input fields cannot be recorded.
- **Linux:** Use an **X11 session** with the XRecord and XTest extensions. Native Wayland global recording and playback are not supported; an XWayland window alone does not provide access to the whole Wayland desktop. Install X11 development libraries to build, for example on Debian/Ubuntu: `sudo apt install libx11-dev libxtst-dev libxi-dev libxkbcommon-dev libgl1-mesa-dev`.

## Use

1. Press **F8** to start recording. Perform the actions you want to repeat, then press **F8** again to stop. The recording and playback hotkeys are reserved and are not recorded. Change them in **Settings**; click a hotkey box in Settings, then press the key or combination you want (for example F6 or Ctrl+Shift+R). Letters, numbers and other typing keys need at least one modifier; Esc cancels. The Record button also works, but clicks made on ClickCraft while recording are included in the macro.
2. Select playback speed, repeat mode, and start delay. Repeat mode offers preset counts, a custom count, or continuous playback. Press **F9** or Play, then switch to the intended application before the delay ends. Press **F9** or Stop playback to cancel. The start delay applies only before the first repetition.
3. Use **Save** and **Open** to store and reload `.clickcraft` JSON files. Save a recording before starting another, or discard it with Clear.

### Macro builder

Open **Settings** and select **Macro builder** to build or edit a macro instead of recording one. The selected mode is remembered. The current macro, its unsaved changes, and its file carry over when switching modes; either mode can open recorder or builder files.

- Add mouse clicks, key presses, and waits. Edit the values directly in each row. For a click, enter the screen coordinates or choose **Pick location** and left-click the desired point on the desktop. The selection click also reaches the application under the pointer. For a key, choose **Choose key** and press a key or combination; use **Esc key** to add Escape itself. Press Escape to cancel a selection. Location and key selection require global input permissions.
- Recordings appear as individual recorded input events with their delays, including mouse movement, button presses and releases, scrolling, and key presses and releases. Reordering or removing those events can change how held buttons and keys behave. Mouse movement coordinates and event delays can be edited directly.
- Drag a row's `::` handle to reorder actions, or use its up/down buttons. Actions run from top to bottom. Clicks and key presses last 50 milliseconds; add waits to control timing, including between repetitions.
- Play, repeat, save, and reopen builder macros with the controls below the list. Builder files retain their editable actions and require a ClickCraft version with builder support. The recording hotkey is disabled in builder mode; the playback hotkey still works.

Macros use absolute screen coordinates and physical key positions. Use the same display arrangement, scaling, and keyboard layout when replaying. Playback sends real input to the active desktop; review the target and use a start delay, especially with repeated playback. Cancelling playback attempts to release any keys or buttons it pressed. Recording may contain sensitive input; store macro files accordingly.

The input backend currently does not capture drag movement or middle-button clicks on macOS, and some system-reserved or unsupported keys and buttons may not replay on every platform.

ClickCraft uses a vendored `rdev` 0.5.3 with a macOS listener patch that skips unused text translation while retaining physical input events. The macOS regression tests can be run with `cargo test --manifest-path vendor/rdev/Cargo.toml --locked --release --lib physical_`.

ClickCraft is an independent project inspired by the basic record-and-replay workflow of TinyTask. It does not include TinyTask's executable compilation feature.
