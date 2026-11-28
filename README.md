# Limi

[![CI](https://github.com/H1gor1/Limi/actions/workflows/ci.yml/badge.svg)](https://github.com/H1gor1/Limi/actions/workflows/ci.yml)

**Two computers. One mouse and keyboard.**

<img src="assets/limi-brand.png" alt="Limi's gecko mascot" width="260">

Limi connects computers on the same local network. Move the pointer across arranged screens, sync clipboard content, send files, or play a remote computer's audio locally. Computers pair by confirming a six-digit code and communicate over encrypted peer-to-peer sessions.

## Download and updates

Pre-built packages are published on [GitHub Releases](https://github.com/H1gor1/Limi/releases) and served through the [Limi website repository](https://github.com/H1gor1/Limi-website):

- **Windows**: `Limi-<version>-windows-x86_64-setup.exe` (per-user installer; no administrator prompt required)
- **Linux**: `Limi-<version>-linux-x86_64.AppImage` (x86_64 portable bundle)
- **macOS**: `Limi-<version>-macos-universal.dmg` (Apple Silicon and Intel universal `Limi.app`)

Packaged builds check for updates automatically (configurable under **Settings** → **System** → **Updates**), verify SHA-256 checksums, stage the update in the background, and apply it when you click **Restart to update** or the next time you quit and reopen Limi. See [the release and website deployment guide](docs/RELEASES.md) for creating tagged releases and hosting the custom update endpoint on Cloudflare.

## Platform support

| Feature | Linux | Windows | macOS |
| --- | --- | --- | --- |
| Pairing, clipboard, and file transfers | Yes | Yes | Yes |
| System menu | StatusNotifierItem tray | Notification area | Menu bar |
| Mouse and keyboard sharing | Wayland and X11 | Win32 | Quartz with Accessibility and Input Monitoring access |
| System audio sharing | PulseAudio or PipeWire | WASAPI | Core Audio (capture requires macOS 14.2+) |

## Build and run

Install Rust **1.90 or later** and the native build tools for your platform. Use a C compiler and linker on Linux, Visual Studio Build Tools with the C++ workload and Windows SDK on Windows, or Xcode Command Line Tools on macOS.

```sh
git clone https://github.com/H1gor1/Limi.git
cd Limi
cargo run --locked --release
```

To build the executable separately, run `cargo build --locked --release`. Cargo writes it to `target/release/limi` on Linux and macOS or `target\release\limi.exe` on Windows.

On Linux, Limi uses the desktop's OpenGL stack and integrates with Wayland or X11. Optional integrations use these tools.

| Integration | Tools |
| --- | --- |
| Automatic monitor detection | `xrandr`. Set the dimensions under **My desk** → **Screen layout** if detection is unavailable or inaccurate. |
| File picker | `zenity` or `kdialog`. Dragging files into the window also works. |
| System audio | `parec` and `pacat` for PulseAudio or `pw-record` and `pw-play` for PipeWire. |
| Granting input access from the app | `pkexec` and a desktop privilege prompt for granting access to `/dev/input` and `/dev/uinput`. |

The Linux tray needs a panel that supports StatusNotifierItem. For GNOME, enable the [AppIndicator and KStatusNotifierItem extension](https://extensions.gnome.org/extension/615/appindicator-support/). The window's **Actions** menu also offers quick controls.

Linux packages should install `packaging/linux/share/applications/limi.desktop` into the XDG applications directory and `packaging/linux/share/icons/hicolor/512x512/apps/limi.png` into the matching hicolor icon directory. The desktop entry name and icon name match the window app ID (`limi`) so Wayland task managers can associate the window with Limi.

When running a release build directly from a checkout, register it in your desktop's app menu with `desktop-file-install`. Run these commands from the repository root after building.

```sh
limi_data_dir="${XDG_DATA_HOME:-$HOME/.local/share}"
install -Dm644 packaging/linux/share/icons/hicolor/512x512/apps/limi.png \
  "$limi_data_dir/icons/hicolor/512x512/apps/limi.png"
desktop-file-install --dir="$limi_data_dir/applications" --set-key=Exec \
  --set-value="\"$PWD/target/release/limi\"" packaging/linux/share/applications/limi.desktop
```

On macOS, allow Limi under **Privacy & Security** in **Accessibility** and **Input Monitoring**, then reopen it. macOS asks for system audio recording permission the first time Limi captures sound. On Windows, applications running with elevated privileges can reject input from a non-elevated Limi session.

## Pair and share

1. Connect both computers to the same local network and open **Add computer** on each one. If discovery fails, enter the address shown in the other computer's pairing dialog.
2. Confirm the six-digit code on both computers after checking that it matches.
3. Arrange your computers in **My desk** → **Screen layout**. Check **Settings** → **Mouse and keyboard** for input permissions on each computer. Press **Ctrl + Alt + F12** (**Control + Option + F12** on macOS) to regain local control.
4. Use **Sharing** to manage the clipboard and audio or to send files. Received files go to the system Downloads folder by default.

Computers running Linux, Windows, and macOS can pair with each other. To switch between two paired computers from the same mouse and keyboard, arrange them on different edges of your local screen.

Automatic discovery uses mDNS on UDP **5353**. Peer sessions use TCP **47821** by default. If that port is busy, Limi uses an available port. Open **Settings** → **System** → **Diagnostics** to check the listener port and session log. For manual pairing on a different port, enter the address as `IP:port`. If a pairing was created before the current protocol, remove it on both computers and pair again.

## Develop and verify

```sh
rustup component add rustfmt clippy
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo run --locked -- --selftest target/local-selftest
```

The headless self-test starts two cores over loopback and checks encrypted pairing, simulated input focus, screen layout, clipboard and file transfers, and audio frame delivery. It writes its artifacts into a unique subdirectory of the supplied path. Set `LIMI_SELFTEST_AUDIO=1` to also exercise the host's audio integration in an interactive desktop session.

Configuration is stored in the OS user configuration directory under `limi/config.json`. Set `LIMI_HOME` to a separate directory for an isolated development identity. The configuration includes a private device key. See the [contribution guide](CONTRIBUTING.md) for validation and reporting, and [AGENTS.md](AGENTS.md) for the source map and implementation constraints.

## Design

[DESIGN.md](DESIGN.md) documents the brand, typography, and desktop UI conventions. The bundled Source Sans 3 font is distributed under the [SIL Open Font License](assets/SourceSans3-OFL.txt).

## License

Limi is available under the [MIT License](LICENSE). The bundled font keeps its own license, noted above.
