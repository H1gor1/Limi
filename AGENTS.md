# Working on Limi

Limi is a Rust desktop application built with eframe and egui. Read the [README](README.md) for setup and platform support and [DESIGN.md](DESIGN.md) before changing UI copy or layout. The binary entry point is [src/main.rs](src/main.rs). Keep the app’s built-in copy and developer documentation in English.

## Source map

| Path | Responsibility |
| --- | --- |
| `src/ui/` and `src/tray.rs` | Desktop pages, pairing and settings dialogs, native tray actions |
| `src/core/network.rs` and `src/core/pairing.rs` | mDNS, session setup, trust checks, and pairing state |
| `src/proto.rs` | Serialized messages, Noise XX handshake, and encrypted frame transport |
| `src/core/focus.rs` and `src/input/` | Input ownership and release, monitor geometry, native capture and injection |
| `src/config.rs` and `src/core/storage.rs` | Device identity, preferences, paired peers, and background persistence |
| `src/clip.rs` and `src/core/transfer.rs` | OS clipboard integration, file staging, checksums, and delivery |
| `src/audio/` and `src/platform.rs` | System audio, native file picking, opening folders, and HTTPS links |
| `src/updater/` | Release manifest checks, SHA-256 verification, and restart-to-apply updates |
| `src/selftest.rs` | Headless, two-peer smoke test over loopback |
| `packaging/` and `.github/workflows/` | Installers (`.exe`, `.AppImage`, `.dmg`), manifest generation, and CI/release workflows |

## Implementation constraints

- Preserve platform guards for native input and audio. Keep the GUI responsive by running network, filesystem, and platform work away from the egui update thread.
- Treat serialized config keys, protocol message tags, and mDNS properties as compatibility contracts. Update tests and document the pairing or migration implications when a change affects them.
- Preserve peer identity verification, message and transfer bounds, path validation, and safe publication of received files.
- Keep unit tests independent of the display session, host clipboard, real input devices, and user configuration. Use temporary directories for state. Use the self-test to verify behavior across a real encrypted session.
- Use `LIMI_HOME` when manually testing with a fresh identity. Keep real `config.json` files and private device keys out of commits, reports, and screenshots.

## Verification

Run the [local checks](README.md#develop-and-verify) before handing off changes. CI uses the Rust minimum from `Cargo.toml`. It checks formatting on Linux and runs Clippy, the unit suite, and the headless self-test on Linux, Windows, and macOS. Test changes to system integrations on the affected desktop when available and report which platforms and behaviors were exercised.
