# Albox Launcher

A small fullscreen TV home screen written in Rust and Slint for Albox Linux. It
runs as a Wayland client of the Albox compositor.
Installed applications are listed, launched, stopped, and activated through the
dispatcher IPC broker at `/run/albox/ipc-broker.sock`.

## Build

The project uses the released upstream Slint from crates.io.
Build with a Rust toolchain and network access for the initial dependency fetch:

```sh
cargo test --locked
cargo check --locked
```

## Renderer

The box build uses Skia OpenGL with full redraw (`--no-default-features --features
backend-wayland,renderer-skia-opengl,renderer-software`; Skia comes from the
rust-skia prebuilt archive named by `SKIA_BINARIES_URL`). If GL fails, Slint's
chain falls back to wgpu, then to Skia's software surface, with no message.
Slint's own software renderer is used only with `SLINT_BACKEND=winit-software`.

With debug enabled, the launcher writes one `LAUNCHER_RENDERER` line to
`launcher.log` at the first GPU frame written while debug logging is on.
`gpu=yes` means Panfrost or Mali draws. No line at all means no GPU frame
(software).

Host builds use femtovg and software, no Skia. Do not set
`SLINT_SKIA_PARTIAL_RENDERING`: it leaves a black strip beside the open side menu.

## Layout and controls

The layout follows the 4K Penpot design at half scale on a 1920x1080 canvas.

Home shows the menu button, the status pill, the media widget, two empty widget
slots, the `Apps` heading and a row of six app tiles, paged six at a time. The
grid (menu, then `Apps`) shows `Quick access` (the first six apps) above
`All apps`, six columns and three visible rows.

Arrow keys or a D-pad move the focus and Enter/OK launches the focused app.
Hold Enter/OK or right-click for the context menu (`Start`, `Activate`, `Stop`,
`Status`), `M` or the Menu key opens the side menu, Home returns to the first
app, and Escape/Backspace goes back.

On the media widget, OK enters the playback buttons, Left/Right move between
them and Back leaves. The buttons are placeholders, as are the Bluetooth, Wi-Fi
and Ethernet icons, the two empty slots, and the `Widgets` and `Settings` menu
entries.

The status pill shows, in order, the Bluetooth, Wi-Fi and Ethernet icons that
are on, a divider, the date (`Sat 26 Dec`) and the time. Its right edge is
fixed; it is 214u wide without icons and 236u + 42u per icon otherwise, and
grows when the text needs more.

## Assets

The font is Plus Jakarta Sans (see `THIRD_PARTY`), built into the binary.

Shadows are pre-rendered masks, and the media artwork is flattened from the
design exports. Both use only the Python standard library.

```sh
python3 -I assets/shadows/generate.py          # rewrite the masks
python3 -I assets/shadows/generate.py --check
python3 -I assets/media/flatten.py             # rewrite the artwork
python3 -I assets/media/flatten.py --check
```

The round buttons (menu and playback) are Penpot exports in `assets/buttons`,
checked with `sha256sum -c SHA256SUMS` run from that folder.

`SHOTS=<dir> cargo test --locked --test shots` writes PPM renders of the main
screens.
