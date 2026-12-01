# ClickCraft

ClickCraft is a native Rust desktop macro recorder for Windows, macOS, and Linux. Record mouse movement, clicks, scrolling, and keyboard input, then replay it without writing a script.

## Run

Install the [Rust toolchain](https://rustup.rs/) and run:

```sh
cargo run --release
```

The executable is produced in `target/release` (`clickcraft.exe` on Windows). Build on the operating system you intend to run it on.

### Platform requirements

- **Windows:** Run in an interactive desktop session. Windows may block input into applications running at a higher privilege level; use an appropriate matching privilege level.
- **macOS:** Grant the launching application (for example Terminal, or the ClickCraft app if packaged) access under **System Settings → Privacy & Security → Accessibility** and, if requested, **Input Monitoring**. Restart ClickCraft after changing permissions. Some secure input fields cannot be recorded.
- **Linux:** Use an **X11 session** with the XRecord and XTest extensions. Native Wayland global recording and playback are not supported; an XWayland window alone does not provide access to the whole Wayland desktop. Install X11 development libraries to build, for example on Debian/Ubuntu: `sudo apt install libx11-dev libxtst-dev libxi-dev libxkbcommon-dev libgl1-mesa-dev`.

## Use

1. Press **F8** to start recording. Perform the actions you want to repeat, then press **F8** again to stop. F8 and F9 are reserved and are not recorded. The Record button also works, but clicks made on ClickCraft while recording are included in the macro.
2. Select playback speed, repeat count, and start delay. Press **F9** or Play, then switch to the intended application before the delay ends. Press **F9** or Stop playback to cancel. The start delay applies only before the first repetition.
3. Use **Save** and **Open** to store and reload `.clickcraft` JSON files. Save a recording before starting another, or discard it with Clear.

Macros use absolute screen coordinates and physical key positions. Use the same display arrangement, scaling, and keyboard layout when replaying. Playback sends real input to the active desktop; review the target and use a start delay, especially with repeated playback. Cancelling playback attempts to release any keys or buttons it pressed. Recording may contain sensitive input; store macro files accordingly.

The input backend currently does not capture drag movement or middle-button clicks on macOS, and some system-reserved or unsupported keys and buttons may not replay on every platform.

ClickCraft is an independent project inspired by the basic record-and-replay workflow of TinyTask. It does not include TinyTask's executable compilation feature.
