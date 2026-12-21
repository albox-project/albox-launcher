# Albox Launcher

A small fullscreen TV home screen written in Rust and Slint for Albox Linux. It
uses the `linuxsgc` Slint backend to display through simple-graphics-controller.
Installed applications are listed, launched, stopped, and activated through the
dispatcher IPC broker at `/run/albox/ipc-broker.sock`.

## Build

The project pins the Slint fork and revision used by the Albox SGC backend.
Build with a Rust toolchain and network access for the initial dependency fetch:

```sh
cargo test --locked
cargo check --locked
```

## Layout and controls

The home screen displays a top bar (hamburger menu button and status pill with
Bluetooth, Wi-Fi, divider, and clock), three placeholder widget cards (`Widget 1`
through `Widget 3`), the `Application` section header, and a five-column paged
row of app tiles. Use arrow keys or a D-pad to move focus, Enter/OK to launch
the focused app, hold Enter/OK or right-click for the context menu (`Start`,
`Activate`, `Stop`, `Status`), `M` for the side menu, and Escape/Backspace to
dismiss overlays.
