# Contributing to Limi

Follow the [build and setup instructions](README.md#build-and-run), then make your changes on a branch from `main`. Commit intentional Cargo dependency changes alongside the updated `Cargo.lock`.

## Test your change

Run the [local checks](README.md#develop-and-verify). Place unit tests next to the behavior they cover. For changes to pairing, the protocol, input focus, or transfers, run the loopback self-test too.

The self-test runs without a desktop and uses simulated input and clipboard hooks. Changes to the GUI, native tray, clipboard integration, input devices, audio, or LAN discovery also benefit from a check on the affected desktop. Use a temporary `LIMI_HOME` for a fresh profile. Run this command in a graphical session to capture the current UI.

```sh
cargo run --locked -- --screenshot target/limi.png
```

## Open a pull request

Describe the problem, the behavior that changed, and the checks you ran. Include the OS and desktop environment for platform-specific changes, screenshots for visual changes, and compatibility notes for saved settings or peer messages when relevant.

For a bug report, include the Limi version, OS and desktop environment, steps to reproduce, and the expected and actual results. Copy relevant output from **Settings** → **System** → **Diagnostics** and redact private device names or network addresses before sharing it.
