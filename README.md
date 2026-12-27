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
slots, and the `Quick access` heading over a row of six apps (see
[Quick access](#quick-access)). The
grid (menu, then `Apps`) shows that same row above `All apps`, six columns and
three visible rows. Between the two the widgets fade out, the row and its
heading move up and `All apps` slides in from below; Back runs it in reverse.
The timings are in `Motion` in `ui/theme.slint`.

Arrow keys or a D-pad move the focus and Enter/OK launches the focused app.
`M` or the Menu key opens the side menu, and Escape/Backspace goes back.
Holding Enter/OK or a right-click on a Quick access card on Home, or on any card
in the grid, opens the action menu of the app: `Start`, `Add to favorite` or
`Remove from favorite`, and `Stop`. Cards show a green dot while their app runs
and a star when it is a favourite.
Left/Right stop at the ends of a row. The default focus is the first app, without
apps the media widget, without a widget the menu button; the Home key and the
menu's `Home` item return to Home with that focus.

On the media widget, OK enters the playback buttons, Left/Right move between
them and Back leaves. The buttons are placeholders, as are the Bluetooth, Wi-Fi
and Ethernet icons, the two empty slots, and the `Widgets` and `Settings` menu
entries.

The status pill shows, in order, the Bluetooth, Wi-Fi and Ethernet icons that
are on, a divider, the date (`Sat 26 Dec`) and the time. Its right edge is
fixed; it is 226u wide without icons and 246u + 42u per icon otherwise, and
grows when the text needs more.

## Quick access

The row shows the apps of up to three sources, in the configured order, and then
the other apps, six in all. The registry keys, declared in
`data/launcher-preference.toml`:

| Key | Default | Meaning |
|---|---|---|
| `launcher.quick_access.show_favorites` | `true` | show the favourites |
| `launcher.quick_access.show_recent` | `true` | show the apps launched last |
| `launcher.quick_access.show_frequent` | `false` | show the apps launched most |
| `launcher.quick_access.order` | `favorites,recent,frequent` | the order of the sources |
| `launcher.apps.favorites` | empty | written by the launcher |
| `launcher.apps.recent` | empty | written by the launcher |
| `launcher.apps.frequent` | empty | written by the launcher, `id=count` |

With all three flags false, favourites and recent are shown. An order that is not
the three names once each, separated by commas, is read as the default. A launch
is one picked in the launcher that the dispatcher accepted.

The launcher subscribes to all seven keys and applies a change at once. A registry
restart is not announced, so it subscribes again every 10 s (`REGISTRY_CHECK` in
`src/dispatcher.rs`). A favourite or a launch the registry did not accept is kept
and written after the next read, and lasts only while the launcher runs.

## Assets

The font is Plus Jakarta Sans (see `THIRD_PARTY`), built into the binary.

Shadows are pre-rendered masks. They use only the Python standard library.

```sh
python3 -I assets/shadows/generate.py          # rewrite the masks
python3 -I assets/shadows/generate.py --check
```

The round buttons (menu and playback) use `assets/buttons`: the Penpot circle
exports and the glyph SVGs, each SVG's viewBox being its button board. The files
are checked with `sha256sum -c SHA256SUMS` run from that folder. Their focus
shadows are `generate.py` masks.

The popup bubbles use `assets/popup`, written from the Penpot bubble paths,
each viewBox being its 480x320 box plus 2 px for the stroke, checked with
`sha256sum -c SHA256SUMS` from that folder.

`SHOTS=<dir> cargo test --locked --test shots` writes PPM renders of the main
screens.
