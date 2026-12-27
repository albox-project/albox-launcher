#![cfg(feature = "renderer-software")]
use albox_launcher::controller::{self, format_date_text, LauncherHandles};
use albox_launcher::debug::{self, DebugSink};
use albox_launcher::dispatcher::{Command, Operation, Update};
use albox_launcher::model::{catalog_tiles, TILE_PALETTE};
use albox_launcher::{Elevation, FontProbe, MainWindow, Motion};
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

thread_local! {
    static FAKE_TIME_MS: Cell<u64> = const { Cell::new(0) };
    static LAST_WINDOW: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

struct TestPlatform;
impl Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        LAST_WINDOW.with(|slot| *slot.borrow_mut() = Some(window.clone()));
        Ok(window)
    }
    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(FAKE_TIME_MS.get())
    }
}

fn last_window() -> Rc<MinimalSoftwareWindow> {
    LAST_WINDOW.with(|slot| slot.borrow().clone().expect("no window"))
}

fn advance(delta: u64) {
    FAKE_TIME_MS.set(FAKE_TIME_MS.get() + delta);
    slint::platform::update_timers_and_animations();
}

fn settle() {
    advance(400);
}

fn press(w: &MinimalSoftwareWindow, k: Key) {
    w.dispatch_event(WindowEvent::KeyPressed { text: k.into() });
}

fn release(w: &MinimalSoftwareWindow, k: Key) {
    w.dispatch_event(WindowEvent::KeyReleased { text: k.into() });
}

fn repeat(w: &MinimalSoftwareWindow, k: Key) {
    w.dispatch_event(WindowEvent::KeyPressRepeated { text: k.into() });
}

fn tap(w: &MinimalSoftwareWindow, k: Key) {
    press(w, k);
    release(w, k);
}

fn click(w: &MinimalSoftwareWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    w.dispatch_event(WindowEvent::PointerMoved { position });
    w.dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Left,
    });
    w.dispatch_event(WindowEvent::PointerReleased {
        position,
        button: PointerEventButton::Left,
    });
}

fn hover(w: &MinimalSoftwareWindow, x: f32, y: f32) {
    w.dispatch_event(WindowEvent::PointerMoved {
        position: LogicalPosition::new(x, y),
    });
}

fn wheel(w: &MinimalSoftwareWindow, x: f32, y: f32, delta_y: f32) {
    w.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(x, y),
        delta_x: 0.0,
        delta_y,
    });
}

fn sample_catalog(count: usize) -> Vec<albox_launcher::model::Tile> {
    let entries: Vec<_> = (0..count)
        .map(|i| {
            let letter = char::from(b'a' + i as u8);
            serde_json::json!({
                "id": format!("com.albox.app.{letter}"),
                "name": format!("App {}", letter.to_ascii_uppercase()),
            })
        })
        .collect();
    catalog_tiles(&serde_json::Value::Array(entries)).unwrap()
}

struct Frame {
    pixels: Vec<PremultipliedRgbaColor>,
    width: usize,
    height: usize,
}

impl Frame {
    fn rgb(&self, x: f32, y: f32) -> [u8; 3] {
        let p = self.pixels[y as usize * self.width + x as usize];
        [p.red, p.green, p.blue]
    }

    fn luma(&self, x: f32, y: f32) -> f32 {
        luma(self.rgb(x, y))
    }
}

fn luma([r, g, b]: [u8; 3]) -> f32 {
    0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b)
}

fn amber([r, g, b]: [u8; 3]) -> bool {
    r > 200 && g > 120 && b < 90
}

fn fill(k: usize) -> [u8; 3] {
    let rgb = u32::from_str_radix(&TILE_PALETTE[k % TILE_PALETTE.len()][1..], 16).unwrap();
    [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]
}

fn render(window: &MinimalSoftwareWindow) -> Frame {
    let size = window.size();
    let (width, height) = (size.width as usize, size.height as usize);
    let mut pixels = vec![PremultipliedRgbaColor::default(); width * height];
    window.request_redraw();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, width);
    });
    Frame {
        pixels,
        width,
        height,
    }
}

struct App {
    window: Rc<MinimalSoftwareWindow>,
    ui: MainWindow,
    handles: Rc<LauncherHandles>,
    commands: Receiver<Command>,
    log: Rc<RefCell<Vec<String>>>,
    logging: Rc<Cell<bool>>,
}

/// Wired and shown, before any app list.
fn wired(width: u32, height: u32) -> App {
    slint::platform::set_platform(Box::new(TestPlatform)).unwrap();
    let ui = MainWindow::new().unwrap();
    let window = last_window();
    let (tx, commands) = std::sync::mpsc::sync_channel::<Command>(32);
    let handles = controller::wire_window(&ui, tx);
    let log = Rc::new(RefCell::new(Vec::new()));
    let logging = Rc::new(Cell::new(true));
    debug::set_debug_sink(Some(DebugSink {
        enabled: logging.clone(),
        lines: log.clone(),
    }));
    window.set_size(slint::PhysicalSize::new(width, height));
    ui.show().unwrap();
    App {
        window,
        ui,
        handles,
        commands,
        log,
        logging,
    }
}

/// The product's start state: wired, snapshot applied, warm-up over.
fn start(width: u32, height: u32, apps: usize) -> App {
    let app = wired(width, height);
    app.snapshot(apps);
    render(&app.window);
    advance(1100);
    render(&app.window);
    advance(400);
    app
}

impl App {
    fn snapshot(&self, apps: usize) {
        self.handles.apply(
            &self.ui,
            Update::Snapshot {
                tiles: sample_catalog(apps),
                running: HashSet::from(["com.albox.app.a".into()]),
            },
        );
    }

    fn render(&self) -> Frame {
        render(&self.window)
    }

    /// The same frame with every shadow drawn per frame switched off.
    fn render_without_shadows(&self, still_too: bool) -> Frame {
        let elevation = self.ui.global::<Elevation<'_>>();
        elevation.set_live(false);
        elevation.set_still(!still_too);
        let frame = self.render();
        elevation.set_live(true);
        elevation.set_still(true);
        frame
    }

    fn tap(&self, k: Key) {
        tap(&self.window, k);
        self.assert_single_focus();
    }

    /// Tap and let every animation finish.
    fn key(&self, k: Key) {
        self.tap(k);
        settle();
    }

    /// The only way these tests open the grid; the Return is t = 0.
    fn open_grid_by_keys(&self) {
        tap(&self.window, Key::Menu);
        advance(400);
        press(&self.window, Key::DownArrow);
        self.render();
        tap(&self.window, Key::Return);
        self.assert_single_focus();
        // As on screen: a frame reads the new values, which starts the fade.
        self.render();
    }

    fn assert_single_focus(&self) {
        let ui = &self.ui;
        let (menu, grid, widget) = (
            ui.get_hamburger_focused(),
            ui.get_grid_view(),
            ui.get_widgets_focused(),
        );
        assert!(!(menu && widget), "menu button and widget both focused");
        assert!(!(grid && widget), "widget focused behind the grid");
        let zone = if menu {
            0
        } else if grid {
            if ui.get_quick_focused() {
                4
            } else {
                5
            }
        } else if widget {
            if ui.get_widget_control() >= 0 {
                2
            } else {
                1
            }
        } else {
            3
        };
        assert_eq!(ui.get_focus_zone(), zone);
        if !self.logging.get() {
            return;
        }
        let kept = self.log.borrow().len();
        self.handles.log_focus(ui);
        let line = self.log.borrow_mut().split_off(kept).remove(0);
        let section = [
            "hamburger",
            "widgets",
            "widget_controls",
            "apps",
            "quick",
            "grid",
        ][zone as usize];
        assert!(line.contains(&format!("section={section} ")), "{line}");
    }

    fn toast(&self) -> String {
        self.ui.get_toast().to_string()
    }

    fn menu_rows(&self) -> usize {
        self.ui.get_menu_items().row_count()
    }

    fn launched(&self) -> Option<String> {
        self.commands.try_recv().ok().map(|c| c.id)
    }

    fn logged(&self, text: &str) -> bool {
        self.log.borrow().iter().any(|line| line.contains(text))
    }
}

fn assert_approx(name: &str, actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 0.25,
        "{name}: got {actual}, expected {expected}"
    );
}

#[test]
fn albox_4k_six_column_layout_and_navigation() {
    slint::platform::set_platform(Box::new(TestPlatform)).unwrap();
    let ui = MainWindow::new().unwrap();
    let window = last_window();
    let (tx, rx) = std::sync::mpsc::sync_channel::<Command>(16);
    let handles = controller::wire_window(&ui, tx);
    ui.show().unwrap();

    // Debug sink captures focus and drawer transitions.
    let debug_enabled = Rc::new(Cell::new(true));
    let debug_lines = Rc::new(RefCell::new(Vec::new()));
    debug::set_debug_sink(Some(DebugSink {
        enabled: debug_enabled.clone(),
        lines: debug_lines.clone(),
    }));

    // 1. Clock & date populated on wire_window.
    assert!(!ui.get_clock_text().is_empty());
    assert!(!ui.get_date_text().is_empty());

    // 2. Exact 6-column 1920x1080 u geometry across TV/desktop resolutions.
    for (w, h) in [(1280u32, 720u32), (1920, 1080), (3840, 2160)] {
        window.set_size(slint::PhysicalSize::new(w, h));
        let u = (w as f32 / 1920.0).min(h as f32 / 1080.0);
        let cx = (w as f32 - 1920.0 * u) / 2.0;
        let cy = (h as f32 - 1080.0 * u) / 2.0;
        assert_eq!(ui.get_columns(), 6);
        assert_approx("u", ui.get_u(), u);
        assert_approx("canvas-x", ui.get_canvas_x(), cx);
        assert_approx("canvas-y", ui.get_canvas_y(), cy);
        assert_approx("hamburger-x", ui.get_hamburger_x(), cx + 64.0 * u);
        assert_approx("hamburger-y", ui.get_hamburger_y(), cy + 44.0 * u);
        assert_approx("hamburger-w", ui.get_hamburger_width(), 56.0 * u);
        assert_approx("hamburger-h", ui.get_hamburger_height(), 56.0 * u);
        assert_approx(
            "status-right",
            ui.get_status_x() + ui.get_status_width(),
            cx + 1856.0 * u,
        );
        assert_approx("status-y", ui.get_status_y(), cy + 44.0 * u);
        assert_approx(
            "status-w",
            ui.get_status_width(),
            (330.0 * u).max(ui.get_status_need_width()),
        );
        assert_approx("status-h", ui.get_status_height(), 56.0 * u);
        assert_approx("row-x", ui.get_row_x(), cx + 64.0 * u);
        assert_approx("row-y", ui.get_row_y(), cy + 868.0 * u);
        assert_approx("row-w", ui.get_row_width(), 1792.0 * u);
        assert_approx("row-h", ui.get_row_height(), 154.0 * u);
        assert_approx("tile-w", ui.get_tile_width(), 272.0 * u);
        assert_approx("tile-pitch", ui.get_tile_pitch(), 304.0 * u);
        assert_approx("focused-tile-w", ui.get_focused_tile_width(), 320.0 * u);
        assert_approx("focused-tile-h", ui.get_focused_tile_height(), 182.0 * u);
        assert_approx("card-x", ui.get_card_x(), cx + 64.0 * u);
        assert_approx("card-y", ui.get_card_y(), cy + 160.0 * u);
        assert_approx("card-w", ui.get_card_width(), 576.0 * u);
        assert_approx("card-h", ui.get_card_height(), 576.0 * u);
        assert_approx("card-pitch", ui.get_card_pitch(), 608.0 * u);
        assert_approx("menu-w", ui.get_menu_width(), 480.0 * u);
    }

    window.set_size(slint::PhysicalSize::new(1280, 720));
    handles.apply(
        &ui,
        Update::Snapshot {
            tiles: sample_catalog(20),
            running: HashSet::from(["com.albox.app.a".into()]),
        },
    );
    settle();

    // 3. Home row: six apps & Down is a no-op.
    assert_eq!(ui.get_focused_index(), 0);
    press(&window, Key::DownArrow);
    assert!(
        !ui.get_grid_view(),
        "Down on Home row must not enter Grid (T996)"
    );
    assert_eq!(ui.get_focused_index(), 0);
    for _ in 0..6 {
        press(&window, Key::RightArrow);
    }
    assert_eq!(ui.get_focused_index(), 5);

    // 4. Home Up -> MediaWidget (slot 0); empty slots 1 & 2 are skipped.
    press(&window, Key::UpArrow);
    assert!(ui.get_widgets_focused());
    assert_eq!(ui.get_focus_zone(), 1);
    press(&window, Key::RightArrow);
    assert_eq!(ui.get_focus_zone(), 1);
    press(&window, Key::LeftArrow);
    assert_eq!(ui.get_focus_zone(), 1);

    // 5. Up from MediaWidget -> MenuButton (highlighted in Amber Signal #F5A524).
    press(&window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    settle();
    let u = ui.get_u();
    let pixels = render(&window).pixels;
    let mx = (ui.get_hamburger_x() + 8.0 * u) as usize;
    let my = (ui.get_hamburger_y() + 28.0 * u) as usize;
    let mp = pixels[my * 1280 + mx];
    assert!(
        mp.red > 200 && mp.green > 120 && mp.blue < 90,
        "focused MenuButton should render Amber Signal fill, got {mp:?}"
    );

    // 6. Open SideMenu via OK on MenuButton, select Apps -> 6-column Grid view.
    tap(&window, Key::Return);
    assert!(ui.get_side_menu_open());
    settle();
    // Click "Apps" row (index 1: y = 152 + 62 + 26 = 240u).
    click(&window, ui.get_menu_x() + 120.0 * u, 240.0 * u);
    assert!(!ui.get_side_menu_open());
    assert!(ui.get_grid_view());
    assert_eq!(ui.get_focused_index(), 0);
    assert!(ui.get_quick_focused());

    // Grid navigation: Quick access -> All apps by rows, Up back to Quick, then MenuButton.
    press(&window, Key::DownArrow);
    assert!(!ui.get_quick_focused());
    press(&window, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 6);
    press(&window, Key::UpArrow);
    assert_eq!(ui.get_focused_index(), 0);
    press(&window, Key::UpArrow);
    assert!(ui.get_quick_focused());
    press(&window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    press(&window, Key::DownArrow);
    assert!(!ui.get_hamburger_focused());
    assert!(ui.get_grid_view());

    // 7. Launch, context menu, status toast, and Back -> Home.
    tap(&window, Key::Return);
    let cmd = rx.try_recv().unwrap();
    assert_eq!(cmd.op, Operation::Launch);
    assert_eq!(cmd.id, "com.albox.app.a");

    ui.invoke_tile_context_menu(0);
    assert_eq!(ui.get_menu_items().row_count(), 3);
    press(&window, Key::Escape);

    press(&window, Key::Escape);
    assert!(!ui.get_grid_view());

    // 8. Home key resets focus to first app tile when catalog is non-empty.
    press(&window, Key::RightArrow);
    press(&window, Key::Home);
    assert_eq!(ui.get_focused_index(), 0);
    assert!(!ui.get_widgets_focused());
    assert!(!ui.get_hamburger_focused());

    // 9. Empty catalog: Home key falls back to populated widget (slot 0).
    handles.apply(
        &ui,
        Update::Snapshot {
            tiles: vec![],
            running: HashSet::new(),
        },
    );
    press(&window, Key::Home);
    assert!(ui.get_widgets_focused());
    assert_eq!(ui.get_focus_zone(), 1);

    // Debug sink recorded focus/drawer events.
    let recorded = debug_lines.borrow();
    assert!(recorded.iter().any(|l| l.starts_with("LAUNCHER_FOCUS")));
    assert!(recorded.iter().any(|l| l.starts_with("LAUNCHER_DRAWER")));
    debug::set_debug_sink(None);
}

#[test]
fn grid_geometry_matches_the_design() {
    let app = start(1280, 720, 20);
    app.open_grid_by_keys();
    settle();
    for (w, h) in [(1280u32, 720u32), (1920, 1080), (3840, 2160)] {
        app.window.set_size(slint::PhysicalSize::new(w, h));
        let ui = &app.ui;
        let u = ui.get_u();
        let (cx, cy) = (ui.get_canvas_x(), ui.get_canvas_y());
        assert_approx("quick row", ui.get_grid_quick_y(), cy + 182.0 * u);
        assert_approx("row 0", ui.get_grid_row1_y(), cy + 438.0 * u);
        assert_approx("pitch", ui.get_grid_row_pitch(), 190.0 * u);
        assert_eq!(ui.get_grid_visible_rows(), 3);
        for n in 0..3 {
            let y = cy + (438.0 + 190.0 * n as f32) * u;
            assert_approx("tile y", ui.invoke_tile_y(n * 6), y);
        }
        let frame = app.render();
        // Quick tiles 1..5 at x 64u + 304u*k, and the pill at (936,1012)u 48x24u.
        for k in 1..6usize {
            // Probe the right edge: the focus shadow falls on the left neighbour edge.
            let x = cx + (64.0 + 304.0 * k as f32 + 272.0) * u;
            assert_eq!(frame.rgb(x - 3.0 * u, cy + 259.0 * u), fill(k), "{w}: {k}");
            assert_ne!(frame.rgb(x + 3.0 * u, cy + 259.0 * u), fill(k), "{w}: {k}");
        }
        // The focused Quick(0) body spans (40,168)u 320x182u.
        for (x, y) in [
            (43.0, 220.0),
            (357.0, 220.0),
            (300.0, 171.0),
            (300.0, 347.0),
        ] {
            assert_eq!(frame.rgb(cx + x * u, cy + y * u), fill(0), "{w}: {x},{y}");
        }
        for (x, y) in [
            (37.0, 220.0),
            (362.0, 220.0),
            (300.0, 165.0),
            (300.0, 353.0),
        ] {
            assert_ne!(frame.rgb(cx + x * u, cy + y * u), fill(0), "{w}: {x},{y}");
        }
        let off = app.render_without_shadows(false);
        let dark = |x: f32, y: f32| off.luma(cx + x * u, cy + y * u) < 60.0;
        assert!(
            dark(942.0, 1024.0) && dark(978.0, 1024.0),
            "{w}: scroll pill"
        );
        // Headings: ink in the 132u and 388u line boxes.
        for top in [132.0, 388.0] {
            let ink = (64..200).any(|x| {
                (0..28).any(|y| off.luma(cx + x as f32 * u, cy + (top + y as f32) * u) > 235.0)
            });
            assert!(ink, "{w}: no heading at {top}u");
        }
    }
}

#[test]
fn up_from_the_widget_highlights_only_the_menu_button() {
    let app = start(1920, 1080, 20);
    app.tap(Key::UpArrow);
    app.tap(Key::UpArrow);
    advance(400);
    let frame = app.render();
    let ui = &app.ui;
    let above_card = frame.rgb(ui.get_card_x() + 288.0, ui.get_card_y() - 6.0);
    assert!(
        !amber(above_card),
        "widget still highlighted: {above_card:?}"
    );
    let button = frame.rgb(ui.get_hamburger_x() + 6.0, ui.get_hamburger_y() + 28.0);
    assert!(amber(button), "menu button not highlighted: {button:?}");
    assert_eq!(ui.get_focus_zone(), 0);
    assert!(!ui.get_widgets_focused());
}

/// Body size of a tile: the run of its fill through two clear lines, plus the border.
/// The software renderer draws no 0.75 px border, so a resting tile adds none.
fn body_size(frame: &Frame, cx: f32, cy: f32, colour: [u8; 3], border: f32) -> [f32; 4] {
    let near = |p: [u8; 3]| p.iter().zip(colour).all(|(a, b)| a.abs_diff(b) <= 2);
    let run = |at: &dyn Fn(i32) -> bool| {
        let mut lo = 0;
        while at(lo - 1) {
            lo -= 1;
        }
        let mut hi = 0;
        while at(hi + 1) {
            hi += 1;
        }
        (lo as f32, (hi + 1) as f32)
    };
    let (x0, x1) = run(&|d| near(frame.rgb(cx + d as f32, cy - 50.0)));
    let (y0, y1) = run(&|d| near(frame.rgb(cx + 110.0, cy + d as f32)));
    [
        x1 - x0 + 2.0 * border,
        y1 - y0 + 2.0 * border,
        cx + (x0 + x1) / 2.0,
        cy + (y0 + y1) / 2.0,
    ]
}

/// Right move from tile 0 to tile 1 in a row whose rest top is `row_y`.
fn check_growth(app: &App, row_y: f32, probe: f32, threshold: f32, name: &str) {
    app.render();
    app.tap(Key::RightArrow);
    let row_x = app.ui.get_row_x();
    let cy = row_y + 77.0;
    let centre = |k: f32| row_x + k * 304.0 + 136.0;
    advance(100);
    app.render();
    let off = app.render_without_shadows(false);
    // Neither end state (272 or 320) can measure inside this range.
    let [w, ..] = body_size(&off, centre(1.0), cy, fill(1), 1.0);
    println!("{name}: width at 100 ms is {w}");
    assert!(
        (276.0..=316.0).contains(&w),
        "{name}: width at 100 ms is {w}"
    );
    advance(300);
    let live = app.render();
    let off = app.render_without_shadows(false);
    let [w, h, x, y] = body_size(&off, centre(1.0), cy, fill(1), 1.0);
    assert!(
        (w - 320.0).abs() <= 1.0 && (h - 182.0).abs() <= 1.0,
        "{name}: {w}x{h}"
    );
    assert!(
        (x - centre(1.0)).abs() <= 1.0 && (y - cy).abs() <= 1.0,
        "{name}: {x},{y}"
    );
    let [w, h, ..] = body_size(&off, centre(0.0), cy, fill(0), 0.0);
    assert!(
        (w - 272.0).abs() <= 1.0 && (h - 154.0).abs() <= 1.0,
        "{name}: {w}x{h}"
    );
    // The focus shadow is drawn over the right neighbour.
    let px = row_x + 2.0 * 304.0 + probe;
    let darkening = off.luma(px, cy - 50.0) - live.luma(px, cy - 50.0);
    println!("{name}: neighbour shadow D={darkening:.1} at {probe}u");
    assert!(darkening >= threshold, "{name}: D={darkening}");
}

#[test]
fn focused_tile_grows_from_its_centre() {
    let app = start(1920, 1080, 20);
    check_growth(&app, app.ui.get_row_y(), 3.0, 6.0, "home");
    app.open_grid_by_keys();
    advance(400);
    check_growth(&app, app.ui.get_grid_quick_y(), 3.0, 3.0, "grid");
}

/// Pixels 2u or more inside the card border must look as they do without shadows.
fn assert_no_inner_frame(app: &App, scene: &str) {
    let ui = &app.ui;
    let live = app.render();
    let off = app.render_without_shadows(true);
    let (left, side) = (ui.get_card_x(), ui.get_card_width());
    let top = ui.get_card_y();
    let mut probes = 0;
    // Border (up to 4u) plus 2u, then across the unpainted part of the ring.
    for depth in [6.0, 10.0, 17.0, 21.0] {
        for along in [40.0, side / 4.0, side / 2.0, side - 40.0] {
            for (x, y) in [
                (left + along, top + depth),
                (left + along, top + side - 1.0 - depth),
                (left + depth, top + along),
                (left + side - 1.0 - depth, top + along),
            ] {
                if y < 0.0 {
                    continue;
                }
                let (a, b) = (live.rgb(x, y), off.rgb(x, y));
                assert!(
                    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2),
                    "{scene}: ({x}, {y}) {a:?} without shadows {b:?}"
                );
                probes += 1;
            }
        }
    }
    assert!(probes >= 16, "{scene}: {probes} probes");
}

#[test]
fn media_card_has_no_inner_frame() {
    let app = start(1920, 1080, 20);
    assert_no_inner_frame(&app, "rest");
    app.key(Key::UpArrow);
    assert_no_inner_frame(&app, "level 1");
    app.key(Key::Return);
    assert_no_inner_frame(&app, "level 2");
    app.key(Key::Escape);
    app.key(Key::DownArrow);
    app.open_grid_by_keys();
    settle();
    app.render();
    // Mid change the software renderer cannot show the group opacity.
    app.tap(Key::Home);
    advance(400);
    assert_no_inner_frame(&app, "after the change");
}

#[test]
fn media_controls_follow_ok_left_right_back() {
    let app = start(1920, 1080, 20);
    app.tap(Key::UpArrow);
    advance(400);
    app.tap(Key::Return);
    assert_eq!(app.ui.get_widget_control(), 1);
    advance(400);
    let frame = app.render();
    // The unscaled card's pause and previous circles, 18u below their centres.
    let (x, y) = (app.ui.get_card_x(), app.ui.get_card_y() + 516.0);
    let (pause, previous) = (frame.rgb(x + 288.0, y), frame.rgb(x + 200.0, y));
    assert!(amber(pause), "{pause:?}");
    assert!(!amber(previous), "{previous:?}");
    app.tap(Key::RightArrow);
    assert_eq!(app.ui.get_widget_control(), 2);
    app.tap(Key::RightArrow);
    assert_eq!(app.ui.get_widget_control(), 2);
    for _ in 0..3 {
        app.tap(Key::LeftArrow);
    }
    assert_eq!(app.ui.get_widget_control(), 0);
    // A repeated OK is not a second press.
    repeat(&app.window, Key::Return);
    assert!(!app.logged("op=media_"));
    app.tap(Key::Return);
    assert!(app.logged("LAUNCHER_ACTION op=media_previous"));
    assert_eq!(app.launched(), None);
    app.tap(Key::UpArrow);
    app.tap(Key::DownArrow);
    assert_eq!(app.ui.get_widget_control(), 0);
    app.tap(Key::Escape);
    assert_eq!(app.ui.get_widget_control(), -1);
    assert!(app.ui.get_widgets_focused());
    app.tap(Key::Escape);
    assert_eq!(
        (app.ui.get_focus_zone(), app.ui.get_focused_index()),
        (3, 0)
    );
}

#[test]
fn drawer_covers_the_focused_tile() {
    let app = start(1920, 1080, 20);
    app.open_grid_by_keys();
    advance(400);
    app.render();
    app.tap(Key::Menu);
    advance(400);
    let frame = app.render();
    let luma = frame.luma(200.0, 240.0);
    assert!(luma < 40.0, "tile shows over the drawer: {luma}");
    let rows = Rc::new(Cell::new(0));
    let tiles = Rc::new(Cell::new(0));
    let (seen_rows, seen_tiles) = (rows.clone(), tiles.clone());
    app.ui.on_side_menu_clicked(move |k| {
        assert_eq!(k, 1);
        seen_rows.set(seen_rows.get() + 1);
    });
    app.ui
        .on_tile_clicked(move |_| seen_tiles.set(seen_tiles.get() + 1));
    click(&app.window, 200.0, 240.0);
    assert_eq!((rows.get(), tiles.get()), (1, 0));
}

/// Area in square u of a live shadow: its mask, minus the hole of a ring.
fn drawn_area(mask: &str) -> f32 {
    let ring = |w: f32, h: f32, bw: f32, bh: f32, inset: f32| {
        4.0 * (w * h - (bw - 2.0 * inset) * (bh - 2.0 * inset))
    };
    match mask {
        "tile-home-focus" => ring(208.0, 139.0, 160.0, 91.0, 7.0),
        "tile-grid-focus" => ring(194.0, 125.0, 160.0, 91.0, 7.0),
        "widget-rest" => ring(318.0, 318.0, 288.0, 288.0, 9.0),
        "widget-focus-extra" => ring(324.0, 324.0, 288.0, 288.0, 9.0),
        "menu-focus-extra" => 4.0 * 46.0 * 48.0,
        "drawer-edge" => 66.0 * 1080.0,
        "tile-rest" => ring(152.0, 93.0, 136.0, 77.0, 6.0),
        "drawer-row-focus" => 4.0 * 210.0 * 44.0,
        "scroll-pill" => 4.0 * 46.0 * 35.0,
        "action-menu-up" | "action-menu-down" => 4.0 * 150.0 * 110.0,
        _ => unreachable!("{mask}"),
    }
}

#[test]
fn live_shadow_pixels_stay_under_the_cap() {
    let app = start(1720, 1440, 20);
    let measure = |name: &str, masks: &[&str]| {
        let live = app.render();
        let off = app.render_without_shadows(false);
        let visible = live
            .pixels
            .iter()
            .zip(&off.pixels)
            .filter(|(a, b)| {
                a.red.abs_diff(b.red) > 2
                    || a.green.abs_diff(b.green) > 2
                    || a.blue.abs_diff(b.blue) > 2
            })
            .count();
        let u = app.ui.get_u();
        let area: f32 = masks.iter().map(|m| drawn_area(m)).sum::<f32>() * u * u;
        println!("scene={name} visible={visible} drawn<={area:.0}");
        assert!(visible <= 300_000, "{name}: {visible}");
    };
    // Start from the named state: settled and rendered once.
    let rest = || {
        advance(500);
        app.render();
    };

    rest();
    app.tap(Key::RightArrow);
    advance(100);
    measure("home_app_move", &["tile-home-focus", "tile-home-focus"]);

    app.tap(Key::Home);
    advance(400);
    app.tap(Key::UpArrow);
    rest();
    app.tap(Key::DownArrow);
    advance(100);
    measure("widget_to_app", &["widget-focus-extra", "tile-home-focus"]);

    rest();
    app.tap(Key::UpArrow);
    advance(100);
    measure("app_to_widget", &["widget-focus-extra", "tile-home-focus"]);

    rest();
    app.tap(Key::UpArrow);
    advance(100);
    measure(
        "widget_to_menu",
        &["widget-focus-extra", "menu-focus-extra"],
    );

    app.tap(Key::DownArrow);
    rest();
    app.tap(Key::Menu);
    advance(170);
    measure(
        "drawer_open",
        &["widget-focus-extra", "drawer-edge", "drawer-row-focus"],
    );

    app.tap(Key::Menu);
    advance(400);
    app.tap(Key::DownArrow);
    rest();
    app.open_grid_by_keys();
    advance(190);
    let mut grid_open = vec![
        "drawer-edge",
        "drawer-row-focus",
        "tile-home-focus",
        "tile-grid-focus",
    ];
    // Rest rings: the row 6 and All apps row 1.
    grid_open.extend(["tile-rest"; 12]);
    measure("grid_open", &grid_open);

    rest();
    app.tap(Key::RightArrow);
    advance(100);
    measure(
        "grid_quick_move",
        &["tile-grid-focus", "tile-grid-focus", "scroll-pill"],
    );

    // The menu on All apps 0: the card and the popup.
    app.tap(Key::LeftArrow);
    app.tap(Key::DownArrow);
    rest();
    press(&app.window, Key::Return);
    advance(controller::HOLD_MS + 1);
    release(&app.window, Key::Return);
    assert_eq!(app.menu_rows(), 3);
    measure("action_menu_open", &["tile-grid-focus", "action-menu-up"]);
}

/// Alpha plane of a committed mask.
fn mask(name: &str) -> (usize, usize, Vec<u8>) {
    let path = format!("{}/assets/shadows/{name}", env!("CARGO_MANIFEST_DIR"));
    let image = slint::Image::load_from_path(path.as_ref()).unwrap();
    let pixels = image.to_rgba8().unwrap();
    let alpha = pixels.as_slice().iter().map(|p| p.a).collect();
    (pixels.width() as usize, pixels.height() as usize, alpha)
}

#[test]
fn shadow_masks_match_their_spec() {
    let over = |a: f32, b: f32| 1.0 - (1.0 - a) * (1.0 - b);
    let extra = |focus: f32, rest: f32| (focus - rest) / (1.0 - rest);
    // name, size, body centre in source px, design alpha.
    let deep = [
        (
            "tile-home-focus.png",
            (208, 139),
            (104, 62),
            over(0.56, 0.36),
        ),
        ("tile-grid-focus.png", (194, 125), (97, 57), 0.48),
        ("menu-rest.png", (50, 51), (25, 23), 0.36),
        (
            "menu-focus-extra.png",
            (46, 48),
            (23, 22),
            extra(over(0.40, 0.36), 0.36),
        ),
        ("control-sm-focus.png", (40, 42), (20, 19), over(0.40, 0.36)),
        ("control-md-focus.png", (44, 46), (22, 21), over(0.40, 0.36)),
        ("status-rest.png", (129, 51), (64, 23), 0.34),
        ("drawer-row-focus.png", (210, 44), (105, 20), 0.36),
        ("tile-rest.png", (152, 93), (76, 44), 0.24),
        ("action-menu-up.png", (150, 110), (75, 52), 0.52),
        ("action-menu-down.png", (150, 110), (75, 47), 0.52),
    ];
    for (name, size, (x, y), expected) in deep {
        let (w, h, alpha) = mask(name);
        assert_eq!((w, h), size, "{name}");
        assert_eq!(alpha[0], 0, "{name}: corner");
        let got = f32::from(alpha[y * w + x]);
        println!(
            "{name}: centre alpha {got} expected {:.1}",
            expected * 255.0
        );
        assert!((got - expected * 255.0).abs() <= 3.0, "{name}: {got}");
    }

    // The bubble's arrow is in its shadow, on its own side.
    for (name, y) in [("action-menu-up.png", 17), ("action-menu-down.png", 92)] {
        let (w, _, alpha) = mask(name);
        let (arrow, beside) = (alpha[y * w + 75], alpha[y * w + 40]);
        println!("{name}: arrow alpha {arrow}, beside it {beside}");
        assert!(
            arrow >= beside.saturating_add(8),
            "{name}: {arrow} {beside}"
        );
    }

    // The media card masks are empty under the card and start right outside it.
    // name, size, card rect in source px, design alpha.
    let cards = [
        ("widget-rest.png", (318, 318), (15, 11, 288), 0.28),
        (
            "widget-focus-extra.png",
            (324, 324),
            (18, 13, 288),
            extra(0.50, 0.28),
        ),
    ];
    for (name, size, (x, y, side), design) in cards {
        let (w, h, alpha) = mask(name);
        assert_eq!((w, h), size, "{name}");
        assert_eq!(alpha[0], 0, "{name}: corner");
        let at = |x: usize, y: usize| alpha[y * w + x];
        let mid = x + side / 2;
        let (top, bottom, left) = (y, y + side - 1, x);
        for inside in [(mid, y + side / 2), (mid, top), (mid, bottom), (left, mid)] {
            assert_eq!(at(inside.0, inside.1), 0, "{name}: inside {inside:?}");
        }
        let below = f32::from(at(mid, bottom + 1));
        println!("{name}: alpha just below the card {below}");
        assert!(
            below >= 0.5 * design * 255.0 && below <= design * 255.0,
            "{name}: {below}"
        );
        assert!(at(left - 1, y + side / 2) > 0, "{name}: left of the card");
    }

    let (w, h, pill) = mask("scroll-pill.png");
    assert_eq!((w, h, pill[0]), (46, 35, 0));
    let limit = (0.36f32 * 255.0).ceil() as u8;
    assert!((1..=limit).contains(pill.iter().max().unwrap()));
    // Body centre (23,15) moved down by the 2.5 px offset.
    let row: Vec<u8> = (0..w).map(|x| pill[17 * w + x]).collect();
    let column: Vec<u8> = (0..h).map(|y| pill[y * w + 23]).collect();
    for (line, centre) in [(&row, 23), (&column, 17)] {
        assert!(line[..=centre].windows(2).all(|p| p[0] <= p[1]), "{line:?}");
        assert!(
            line[centre + 1..].windows(2).all(|p| p[0] >= p[1]),
            "{line:?}"
        );
    }

    let (w, h, edge) = mask("drawer-edge.png");
    assert_eq!((w, h), (33, 1));
    let limit = (0.55f32 * 255.0).ceil() as u8;
    assert!((1..=limit).contains(&edge[0]));
    assert!(edge.windows(2).all(|p| p[0] >= p[1]), "{edge:?}");
}

const STATUS_FLAGS: [(u8, [bool; 3]); 4] = [
    (0, [false, false, false]),
    (1, [true, false, false]),
    (2, [true, true, false]),
    (3, [true, true, true]),
];

fn set_status(ui: &MainWindow, [bluetooth, wifi, ethernet]: [bool; 3]) {
    ui.set_status_bluetooth(bluetooth);
    ui.set_status_wifi(wifi);
    ui.set_status_ethernet(ethernet);
}

/// Invariants of the pill that hold for any text.
fn assert_status_frame(ui: &MainWindow) {
    assert!(ui.get_status_need_width() <= ui.get_status_width() + 0.25);
    assert_approx(
        "time right edge",
        ui.get_status_time_x() + ui.get_status_time_width(),
        ui.get_status_width() - ui.get_status_right_padding(),
    );
    assert_approx(
        "pill right edge",
        ui.get_status_x() + ui.get_status_width(),
        ui.get_canvas_x() + 1856.0,
    );
    assert_approx("y", ui.get_status_y(), ui.get_canvas_y() + 44.0);
    assert_approx("height", ui.get_status_height(), 56.0);
}

#[test]
fn status_bar_geometry_follows_the_icon_count() {
    let app = start(1920, 1080, 6);
    let ui = &app.ui;
    assert_eq!(ui.get_status_icon_count(), 2);
    ui.set_date_text("Fri 1 Jul".into());
    ui.set_clock_text("1:11".into());
    for (n, flags) in STATUS_FLAGS {
        set_status(ui, flags);
        let frame = app.render();
        let (width, divider, date, padding) = match n {
            0 => (226.0, None, 24.0, 24.0),
            1 => (288.0, Some(68.0), 87.0, 24.0),
            2 => (330.0, Some(110.0), 129.0, 24.0),
            _ => (372.0, Some(152.0), 171.0, 24.0),
        };
        println!(
            "n={n} width={} need={}",
            ui.get_status_width(),
            ui.get_status_need_width()
        );
        assert_approx("width", ui.get_status_width(), width);
        assert_approx("date x", ui.get_status_date_x(), date);
        assert_approx("padding", ui.get_status_right_padding(), padding);
        if let Some(divider) = divider {
            assert_approx("divider x", ui.get_status_divider_x(), divider);
        }
        assert_status_frame(ui);
        if n == 3 {
            let (x, y) = (ui.get_status_x(), ui.get_status_y());
            let pill = frame.luma(x + 10.0, y + 28.0);
            for i in 0..3 {
                let left = x + 24.0 + 42.0 * i as f32;
                let drawn = (0..26).any(|dx| {
                    (0..26)
                        .any(|dy| frame.luma(left + dx as f32, y + 15.0 + dy as f32) >= pill + 60.0)
                });
                assert!(drawn, "icon {i} missing");
            }
        }
    }
}

/// Ink columns of a line rendered where nothing can clip it.
fn probe_ink(probe: &FontProbe, window: &MinimalSoftwareWindow, threshold: f32) -> (usize, usize) {
    let frame = render(window);
    let columns: Vec<usize> = (0..frame.width)
        .filter(|&x| (0..frame.height).any(|y| frame.luma(x as f32, y as f32) >= threshold))
        .collect();
    assert!(!columns.is_empty(), "no ink for {}", probe.get_text());
    (columns[0], *columns.last().unwrap())
}

#[test]
fn status_text_never_clips_or_overlaps() {
    let app = start(1920, 1080, 6);
    let ui = &app.ui;
    let probe = FontProbe::new().unwrap();
    let probe_window = last_window();
    probe_window.set_size(slint::PhysicalSize::new(300, 60));
    probe.show().unwrap();
    probe.set_size(21.0);
    probe.set_font_family("Plus Jakarta Sans".into());
    let measure = |text: &str, weight: i32| {
        probe.set_text(text.into());
        probe.set_font_weight(weight);
        let (first, last) = probe_ink(&probe, &probe_window, 60.0);
        last - first + 1
    };

    ui.set_date_text("Wed 28 Dec".into());
    ui.set_clock_text("23:59".into());
    for (n, flags) in STATUS_FLAGS {
        set_status(ui, flags);
        let frame = app.render();
        let (date_x, formula) = match n {
            0 => (24.0, 226.0),
            1 => (87.0, 288.0),
            2 => (129.0, 330.0),
            _ => (171.0, 372.0),
        };
        assert_approx("date x", ui.get_status_date_x(), date_x);
        assert!(date_x + ui.get_status_date_width() + 12.0 <= ui.get_status_time_x() + 0.25);
        assert_approx(
            "width",
            ui.get_status_width(),
            ui.get_status_need_width().max(formula),
        );
        assert!(ui.get_status_time_slot() >= ui.get_status_time_width() - 0.25);
        assert_status_frame(ui);

        let (x, y) = (ui.get_status_x(), ui.get_status_y());
        let pill = frame.luma(x + 10.0, y + 28.0);
        let inked = |from: f32, to: f32| -> (usize, usize) {
            let columns: Vec<usize> = (from as usize..to as usize)
                .filter(|&c| (15..41).any(|r| frame.luma(c as f32, y + r as f32) >= pill + 60.0))
                .collect();
            (columns[0], *columns.last().unwrap())
        };
        let time_x = x + ui.get_status_time_x();
        let date = inked(x + ui.get_status_date_x() - 2.0, time_x - 1.0);
        let time = inked(time_x - 2.0, x + ui.get_status_width() - 5.0);
        let (date_w, time_w) = (date.1 - date.0 + 1, time.1 - time.0 + 1);
        let (date_probe, time_probe) = (measure("Wed 28 Dec", 500), measure("23:59", 700));
        println!(
            "n={n} date ink {date_w}/{date_probe} time ink {time_w}/{time_probe} gap {} right {}",
            time.0 - date.1,
            x + ui.get_status_width() - time.1 as f32
        );
        assert!(date_w.abs_diff(date_probe) <= 1, "date cut");
        assert!(time_w.abs_diff(time_probe) <= 1, "time cut");
        assert!(time.0 - date.1 >= 8, "date and time collide");
        assert!(x + ui.get_status_width() - time.1 as f32 >= 20.0);
    }

    set_status(ui, [true, true, false]);
    let mut sizes = Vec::new();
    for clock in ["20:00", "1:11", "23:59"] {
        ui.set_clock_text(clock.into());
        app.render();
        sizes.push((ui.get_status_width(), ui.get_status_time_slot()));
        println!(
            "{clock}: time width {} slot {} pill {}",
            ui.get_status_time_width(),
            ui.get_status_time_slot(),
            ui.get_status_width()
        );
    }
    for (width, slot) in &sizes[1..] {
        assert!((width - sizes[0].0).abs() < 0.5 && (slot - sizes[0].1).abs() < 0.5);
    }
    ui.set_date_text("Sat 26 Dec".into());
    ui.set_clock_text("18:19".into());
    for (n, flags) in STATUS_FLAGS {
        set_status(ui, flags);
        app.render();
        println!(
            "n={n} \"Sat 26 Dec\"={} \"18:19\"={} slot={} pill={}",
            ui.get_status_date_width(),
            ui.get_status_time_width(),
            ui.get_status_time_slot(),
            ui.get_status_width()
        );
        assert_status_frame(ui);
    }
}

#[test]
fn date_text_reads_day_then_month() {
    assert_eq!(format_date_text(6, 26, 11), "Sat 26 Dec");
    assert_eq!(format_date_text(1, 5, 0), "Mon 5 Jan");
    assert_eq!(format_date_text(7, 1, 0), "Sat 26 Dec");
    assert_eq!(format_date_text(0, 1, 12), "Sat 26 Dec");
    let text = controller::local_date_text();
    assert!(!text.contains(','));
    let parts: Vec<&str> = text.split(' ').collect();
    assert_eq!(parts.len(), 3, "{text}");
    assert!(["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"].contains(&parts[0]));
    assert!((1..=31).contains(&parts[1].parse::<u32>().unwrap()));
    assert!(
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
            .contains(&parts[2])
    );
    slint::platform::set_platform(Box::new(TestPlatform)).unwrap();
    assert_eq!(MainWindow::new().unwrap().get_date_text(), "Sat 26 Dec");
}

#[test]
fn font_weights_render_from_the_variable_file() {
    slint::platform::set_platform(Box::new(TestPlatform)).unwrap();
    let probe = FontProbe::new().unwrap();
    let window = last_window();
    window.set_size(slint::PhysicalSize::new(400, 90));
    probe.show().unwrap();
    let ink = |family: &str, weight: i32| {
        probe.set_font_family(family.into());
        probe.set_font_weight(weight);
        let frame = render(&window);
        let sum: u64 = frame.pixels.iter().map(|p| u64::from(p.red)).sum();
        (sum, frame.pixels.iter().map(|p| p.red).collect::<Vec<_>>())
    };
    let weights = [400, 500, 600, 700].map(|w| ink("Plus Jakarta Sans", w));
    let sums: Vec<u64> = weights.iter().map(|w| w.0).collect();
    println!("ink sums 400..700: {sums:?}");
    assert!(sums.windows(2).all(|p| p[0] < p[1]), "{sums:?}");
    assert_ne!(weights[0].1, ink("DejaVu Sans", 400).1);
}

#[test]
fn clock_and_date_are_wired_and_refresh() {
    let before = controller::local_time_text();
    let app = start(1280, 720, 1);
    let time = app.ui.get_clock_text();
    assert!(time == before.as_str() || time == controller::local_time_text().as_str());
    assert_eq!(
        app.ui.get_date_text(),
        controller::local_date_text().as_str()
    );
    // The timer was started at time 0 and fires every 30 s.
    app.ui.set_clock_text("99:99".into());
    advance(29_999 - FAKE_TIME_MS.get());
    assert_eq!(app.ui.get_clock_text(), "99:99");
    for period in 1..=2 {
        app.ui.set_clock_text("99:99".into());
        let before = controller::local_time_text();
        advance(30_000 * period - FAKE_TIME_MS.get());
        let time = app.ui.get_clock_text();
        assert!(time == before.as_str() || time == controller::local_time_text().as_str());
    }
}

#[test]
fn drawer_opens_navigates_and_shields_the_tiles() {
    let app = start(1720, 1440, 20);
    let ui = &app.ui;
    app.key(Key::Menu);
    assert!(ui.get_side_menu_open());
    assert_approx("drawer anchor", ui.get_drawer_x(), ui.get_canvas_x());
    app.key(Key::UpArrow);
    assert_eq!(ui.get_menu_selected(), 0);
    for _ in 0..5 {
        app.key(Key::DownArrow);
    }
    assert_eq!(ui.get_menu_selected(), 3);
    for close in [Key::Escape, Key::Backspace] {
        if !ui.get_side_menu_open() {
            app.key(Key::Menu);
        }
        app.key(close);
        assert!(!ui.get_side_menu_open());
    }
    for (row, message) in [(2, "Widgets"), (3, "Settings")] {
        app.key(Key::Menu);
        for _ in 0..row {
            app.key(Key::DownArrow);
        }
        app.key(Key::Return);
        assert!(!ui.get_side_menu_open());
        assert_eq!(app.toast(), format!("{message} are not available yet"));
        advance(controller::TOAST_MS);
        assert_eq!(app.toast(), "");
    }

    // Clicks and the wheel behind the open drawer reach no tile.
    app.key(Key::Menu);
    let u = ui.get_u();
    let calls = Rc::new(Cell::new(0));
    let (a, b, c) = (calls.clone(), calls.clone(), calls.clone());
    ui.on_tile_clicked(move |_| a.set(a.get() + 1));
    ui.on_tile_hovered(move |_| b.set(b.get() + 1));
    ui.on_tile_scrolled(move |_| c.set(c.get() + 1));
    let x = ui.get_row_x() + 3.0 * ui.get_tile_pitch() + 100.0 * u;
    let y = ui.get_row_y() + 60.0 * u;
    click(&app.window, x, y);
    wheel(&app.window, x, y, -60.0);
    assert_eq!(calls.get(), 0);

    app.key(Key::DownArrow);
    app.key(Key::Return);
    assert!(ui.get_grid_view());
    app.key(Key::Home);
    assert!(!ui.get_grid_view());
}

#[test]
fn return_is_owned_and_a_hold_opens_the_menu() {
    let app = start(1920, 1080, 6);
    let ui = &app.ui;
    let hold = controller::HOLD_MS;

    // A repeated Return without an owned press does nothing.
    for enter in [&[Key::Menu][..], &[Key::UpArrow, Key::UpArrow][..], &[][..]] {
        for k in enter {
            app.key(*k);
        }
        let open = ui.get_side_menu_open();
        repeat(&app.window, Key::Return);
        advance(hold + 1);
        release(&app.window, Key::Return);
        assert_eq!((ui.get_side_menu_open(), app.menu_rows()), (open, 0));
        assert_eq!(app.launched(), None);
        app.key(Key::Home);
    }

    // Short press launches on release.
    press(&app.window, Key::Return);
    assert_eq!(app.launched(), None);
    release(&app.window, Key::Return);
    assert_eq!(app.launched().as_deref(), Some("com.albox.app.a"));
    advance(hold + 1);
    assert_eq!(app.menu_rows(), 0);
    ui.set_mode(0);

    // Long press opens the menu in the grid; neither repeat nor release launches.
    app.open_grid_by_keys();
    settle();
    press(&app.window, Key::Return);
    advance(hold + 1);
    assert_eq!(app.menu_rows(), 3);
    repeat(&app.window, Key::Return);
    release(&app.window, Key::Return);
    assert_eq!((app.menu_rows(), app.launched()), (3, None));
    repeat(&app.window, Key::Return);
    assert_eq!((app.menu_rows(), app.launched()), (3, None));
    app.key(Key::Escape);
    assert_eq!(app.menu_rows(), 0);

    // Anything else during the hold cancels it.
    let arrows = [
        Key::LeftArrow,
        Key::RightArrow,
        Key::UpArrow,
        Key::DownArrow,
    ];
    let others = [Key::Home, Key::Menu, Key::Escape];
    for k in arrows.into_iter().chain(others) {
        app.key(Key::Home);
        app.open_grid_by_keys();
        settle();
        press(&app.window, Key::Return);
        advance(200);
        press(&app.window, k);
        release(&app.window, k);
        advance(hold);
        release(&app.window, Key::Return);
        assert_eq!((app.menu_rows(), app.launched()), (0, None), "{k:?}");
        if ui.get_side_menu_open() {
            app.key(Key::Menu);
        }
    }
    // The Slint key handler itself cancels on an arrow (no Rust move here).
    app.key(Key::Home);
    let canceled = Rc::new(Cell::new(0));
    let seen = canceled.clone();
    ui.on_ok_canceled(move || seen.set(seen.get() + 1));
    ui.on_move_focus(|_| {});
    for (n, k) in arrows.into_iter().enumerate() {
        press(&app.window, Key::Return);
        press(&app.window, k);
        release(&app.window, k);
        release(&app.window, Key::Return);
        assert_eq!(canceled.get(), n + 1, "{k:?}");
        assert_eq!(app.launched(), None);
    }
}

#[test]
fn snapshot_and_menu_button_click_cancel_a_hold() {
    let app = start(1920, 1080, 6);
    press(&app.window, Key::Return);
    advance(200);
    app.snapshot(6);
    advance(controller::HOLD_MS);
    release(&app.window, Key::Return);
    assert_eq!((app.menu_rows(), app.launched()), (0, None));

    press(&app.window, Key::Return);
    advance(200);
    click(&app.window, 92.0, 72.0);
    assert!(app.ui.get_side_menu_open());
    advance(controller::HOLD_MS);
    release(&app.window, Key::Return);
    assert_eq!((app.menu_rows(), app.launched()), (0, None));
}

#[test]
fn context_menu_actions_and_bounds() {
    let app = start(1280, 720, 20);
    let ui = &app.ui;
    app.open_grid_by_keys();
    settle();
    let open = |k: usize| {
        press(&app.window, Key::Return);
        advance(controller::HOLD_MS + 1);
        release(&app.window, Key::Return);
        assert_eq!(app.menu_rows(), 3);
        for _ in 0..k {
            app.key(Key::DownArrow);
        }
        app.key(Key::Return);
        assert_eq!(app.menu_rows(), 0);
    };
    for (row, op) in [
        (0, Operation::Launch),
        (1, Operation::AddFavorite),
        (2, Operation::Stop),
    ] {
        open(row);
        assert_eq!(app.commands.try_recv().unwrap().op, op);
        ui.set_mode(0);
    }
    // App B does not run.
    app.key(Key::RightArrow);
    open(2);
    assert!(app.commands.try_recv().is_err());
    for close in [Key::Escape, Key::Menu] {
        ui.invoke_tile_context_menu(1);
        assert_eq!(app.menu_rows(), 3);
        app.key(close);
        assert_eq!(app.menu_rows(), 0);
        if ui.get_side_menu_open() {
            app.key(Key::Menu);
        }
    }

    // The menu stays inside the canvas for Quick access and every visible row.
    app.key(Key::Home);
    app.open_grid_by_keys();
    settle();
    let u = ui.get_u();
    for step in 0..4 {
        press(&app.window, Key::Return);
        advance(controller::HOLD_MS + 1);
        release(&app.window, Key::Return);
        let with = app.render();
        app.key(Key::Escape);
        let without = app.render();
        let changed: Vec<(usize, usize)> = (0..with.width * with.height)
            .filter(|&i| {
                let (a, b) = (with.pixels[i], without.pixels[i]);
                // Any change at all: the bounds are of the menu and its shadow.
                a.red.abs_diff(b.red) > 2
                    || a.green.abs_diff(b.green) > 2
                    || a.blue.abs_diff(b.blue) > 2
            })
            .map(|i| (i % with.width, i / with.width))
            .collect();
        let top = changed.iter().map(|p| p.1).min().unwrap() as f32;
        let bottom = changed.iter().map(|p| p.1).max().unwrap() as f32;
        assert!(
            top >= 0.0 && bottom < 1080.0 * u,
            "step {step}: {top}..{bottom}"
        );
        assert!(bottom - top >= 160.0 * u, "step {step}: menu cut");
        app.key(Key::DownArrow);
    }
}

#[test]
fn grid_key_graph_scroll_and_section_memory() {
    let app = start(1920, 1080, 17);
    let ui = &app.ui;
    let at = || (ui.get_quick_focused(), ui.get_focused_index());
    app.open_grid_by_keys();
    settle();
    assert_eq!(at(), (true, 0));
    app.key(Key::LeftArrow);
    assert_eq!(at(), (true, 0));
    for _ in 0..7 {
        app.key(Key::RightArrow);
    }
    assert_eq!(at(), (true, 5));
    app.key(Key::DownArrow);
    assert_eq!(at(), (false, 5));
    app.key(Key::RightArrow);
    assert_eq!(at(), (false, 5));
    app.key(Key::LeftArrow);
    assert_eq!(at(), (false, 4));
    // Down into a shorter last row goes to its last app, and scrolls nothing
    // with three rows.
    app.key(Key::DownArrow);
    app.key(Key::DownArrow);
    assert_eq!((at(), ui.get_grid_scroll_row()), ((false, 16), 0));
    app.key(Key::RightArrow);
    assert_eq!(at(), (false, 16));
    app.key(Key::LeftArrow);
    assert_eq!(at(), (false, 15));

    // Four rows: the scroll follows focus and returns to 0.
    app.snapshot(20);
    for _ in 0..3 {
        app.key(Key::DownArrow);
    }
    assert_eq!((at(), ui.get_grid_scroll_row()), ((false, 19), 1));
    for _ in 0..3 {
        app.key(Key::UpArrow);
    }
    assert_eq!(ui.get_grid_scroll_row(), 0);
    assert_eq!(at(), (false, 1));
    app.key(Key::UpArrow);
    assert_eq!(at(), (true, 1));
    app.key(Key::UpArrow);
    assert_eq!(ui.get_focus_zone(), 0);
    app.key(Key::DownArrow);
    assert_eq!((ui.get_focus_zone(), at()), (4, (true, 1)));
    app.key(Key::UpArrow);
    app.key(Key::Escape);
    assert_eq!(ui.get_focus_zone(), 4);

    // Home leaves the grid; each section remembers its own focus.
    app.key(Key::DownArrow);
    app.key(Key::DownArrow);
    assert_eq!(at(), (false, 7));
    app.key(Key::Escape);
    assert_eq!((ui.get_focus_zone(), ui.get_focused_index()), (3, 0));
    app.key(Key::RightArrow);
    app.open_grid_by_keys();
    settle();
    assert_eq!(at(), (false, 7));

    // A snapshot keeps the same app focused.
    let mut tiles = sample_catalog(20);
    let mut extra = tiles[0].clone();
    extra.id = "com.albox.app.0".into();
    tiles.insert(0, extra);
    app.handles.apply(
        ui,
        Update::Snapshot {
            tiles,
            running: HashSet::new(),
        },
    );
    assert_eq!(at(), (false, 8));
    app.key(Key::Home);
    assert_eq!((ui.get_grid_view(), ui.get_focused_index()), (false, 0));

    // A shrinking catalogue clamps the scroll row.
    app.open_grid_by_keys();
    for _ in 0..4 {
        app.key(Key::DownArrow);
    }
    assert!(ui.get_grid_scroll_row() > 0);
    app.snapshot(7);
    assert_eq!(ui.get_grid_scroll_row(), 0);
    assert!(ui.get_focused_index() < 7);

    // The wheel moves focus only while the drawer is closed.
    let u = ui.get_u();
    let (x, y) = (
        ui.invoke_tile_x(1) + 100.0 * u,
        ui.invoke_tile_y(1) + 60.0 * u,
    );
    hover(&app.window, x, y);
    assert_eq!(at(), (false, 1));
    // The pointer stays on tile 1, so its hover may take focus back: read the log.
    app.log.borrow_mut().clear();
    wheel(&app.window, x, y, -60.0);
    assert!(
        app.logged("section=grid index=6 "),
        "{:?}",
        app.log.borrow()
    );
    app.key(Key::Menu);
    let kept = at();
    app.log.borrow_mut().clear();
    wheel(&app.window, x + 500.0 * u, y, -60.0);
    assert_eq!(at(), kept);
    assert!(!app.logged("LAUNCHER_FOCUS"));
}

#[test]
fn empty_catalogue_still_navigates() {
    let app = start(1920, 1080, 0);
    let ui = &app.ui;
    assert_eq!(ui.get_focus_zone(), 1);
    app.key(Key::UpArrow);
    assert_eq!(ui.get_focus_zone(), 0);
    app.key(Key::Return);
    assert!(ui.get_side_menu_open());
    app.key(Key::Menu);
    app.key(Key::DownArrow);
    assert_eq!(ui.get_focus_zone(), 1);
    app.key(Key::DownArrow);
    assert_eq!(ui.get_focus_zone(), 1);
    app.open_grid_by_keys();
    settle();
    assert!(ui.get_grid_view());
    assert_eq!(ui.get_focus_zone(), 0, "an empty grid has only the button");
    app.key(Key::DownArrow);
    assert_eq!(ui.get_focus_zone(), 0);
    app.key(Key::Escape);
    assert!(!ui.get_grid_view(), "Back is stuck in the empty grid");
    assert_eq!(ui.get_focus_zone(), 1);
    app.open_grid_by_keys();
    settle();
    assert_eq!(ui.get_focus_zone(), 0);
    app.key(Key::Home);
    assert!(!ui.get_grid_view());
    assert_eq!(ui.get_focus_zone(), 1);
}

#[test]
fn level_two_and_quick_edge_cases() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;
    app.key(Key::UpArrow);
    app.key(Key::Return);
    app.key(Key::RightArrow);
    app.key(Key::Menu);
    assert_eq!(ui.get_widget_control(), 2);
    app.key(Key::Menu);
    assert_eq!((ui.get_focus_zone(), ui.get_widget_control()), (2, 2));

    // OK on the menu button never reaches the widget.
    let oks = Rc::new(Cell::new(0));
    let seen = oks.clone();
    ui.on_widget_ok(move || seen.set(seen.get() + 1));
    ui.set_hamburger_focused(true);
    tap(&app.window, Key::Return);
    assert!(ui.get_side_menu_open());
    assert_eq!(oks.get(), 0);
    tap(&app.window, Key::Menu);
    ui.set_hamburger_focused(false);
    settle();

    // A pointer on a home tile leaves level 2 and is the only highlight.
    hover(
        &app.window,
        ui.get_row_x() + 304.0 + 100.0,
        ui.get_row_y() + 60.0,
    );
    app.assert_single_focus();
    assert_eq!(
        (
            ui.get_focus_zone(),
            ui.get_widget_control(),
            ui.get_focused_index()
        ),
        (3, -1, 1)
    );

    app.open_grid_by_keys();
    settle();
    assert!(ui.get_quick_focused());
    app.snapshot(0);
    assert_eq!(ui.get_focus_zone(), 0);
}

#[test]
fn debug_lines_cost_nothing_when_off_and_go_idle_once() {
    let app = start(1920, 1080, 6);
    app.log.borrow_mut().clear();
    app.logging.set(false);
    // A fresh controller, so no idle timer exists from the start.
    let (tx, _commands) = std::sync::mpsc::sync_channel::<Command>(4);
    let handles = controller::wire_window(&app.ui, tx);
    handles.apply(
        &app.ui,
        Update::Snapshot {
            tiles: sample_catalog(6),
            running: HashSet::new(),
        },
    );
    tap(&app.window, Key::RightArrow);
    tap(&app.window, Key::LeftArrow);
    assert!(app.log.borrow().is_empty());
    assert!(!handles.debug.idle_timer_created());

    app.logging.set(true);
    tap(&app.window, Key::RightArrow);
    tap(&app.window, Key::Return);
    assert!(app.logged("LAUNCHER_FOCUS section=apps index=1 id=com.albox.app.b"));
    assert!(app.logged("LAUNCHER_ACTION op=launch id=com.albox.app.b"));
    advance(debug::IDLE_MS + 10);
    advance(debug::IDLE_MS + 10);
    let idle = app
        .log
        .borrow()
        .iter()
        .filter(|l| l.starts_with("LAUNCHER_IDLE"))
        .count();
    assert_eq!(idle, 1);
}

/// RGBA pixels of a committed round button export.
fn button(name: &str) -> (usize, usize, Vec<[u8; 4]>) {
    let path = format!("{}/assets/buttons/{name}", env!("CARGO_MANIFEST_DIR"));
    let image = slint::Image::load_from_path(path.as_ref()).unwrap();
    let pixels = image.to_rgba8().unwrap();
    let rgba = pixels
        .as_slice()
        .iter()
        .map(|p| [p.r, p.g, p.b, p.a])
        .collect();
    (pixels.width() as usize, pixels.height() as usize, rgba)
}

/// In a 3840x2160 frame (one export pixel per physical pixel), every opaque
/// pixel of `name` drawn with its top-left at (left, top) is in the frame,
/// except the `icon` px square about the circle centre (cx, cy).
fn assert_drawn(
    frame: &Frame,
    name: &str,
    (left, top): (f32, f32),
    (cx, cy): (f32, f32),
    icon: f32,
) {
    let (w, h, rgba) = button(name);
    let mut checked = 0;
    for y in 0..h {
        for x in 0..w {
            let [r, g, b, a] = rgba[y * w + x];
            let (fx, fy) = (left + x as f32, top + y as f32);
            let in_icon = (fx + 0.5 - cx).abs() < icon / 2.0 && (fy + 0.5 - cy).abs() < icon / 2.0;
            if a < 255 || in_icon {
                continue;
            }
            let got = frame.rgb(fx, fy);
            assert!(
                got.iter().zip([r, g, b]).all(|(p, q)| p.abs_diff(q) <= 3),
                "{name}: ({x},{y}) drawn {got:?}, export {:?}",
                [r, g, b]
            );
            checked += 1;
        }
    }
    assert!(checked > 1000, "{name}: only {checked} pixels");
}

/// With shadows off only the wallpaper is under the export `name`, drawn 1:1
/// with its top-left at (left, top) in a 3840x2160 frame (the 1920x1080
/// wallpaper at 2:1): every pixel outside the `icon` px square about the
/// circle centre is the export composed over the wallpaper (±4).
fn assert_over_wallpaper(frame: &Frame, name: &str, (left, top): (f32, f32), icon: f32) {
    let (w, h, rgba) = button(name);
    let path = format!("{}/assets/home-wallpaper.jpg", env!("CARGO_MANIFEST_DIR"));
    let wallpaper = slint::Image::load_from_path(path.as_ref()).unwrap();
    let wallpaper = wallpaper.to_rgba8().unwrap();
    assert_eq!((wallpaper.width(), wallpaper.height()), (1920, 1080));
    let (cx, cy) = (left + w as f32 / 2.0, top + h as f32 / 2.0);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (left + x as f32, top + y as f32);
            if (fx + 0.5 - cx).abs() < icon / 2.0 && (fy + 0.5 - cy).abs() < icon / 2.0 {
                continue;
            }
            let [r, g, b, a] = rgba[y * w + x];
            let under = wallpaper.as_slice()[fy as usize / 2 * 1920 + fx as usize / 2];
            let (a, na) = (u32::from(a), 255 - u32::from(a));
            let mix = |e: u8, f: u8| ((u32::from(e) * a + u32::from(f) * na + 127) / 255) as u8;
            let want = [mix(r, under.r), mix(g, under.g), mix(b, under.b)];
            let got = frame.rgb(fx, fy);
            assert!(
                got.iter().zip(want).all(|(p, q)| p.abs_diff(q) <= 4),
                "{name}: ({x},{y}) drawn {got:?}, want {want:?}"
            );
        }
    }
}

/// Min and max x and y of the `ink` pixels in the 52 px square about
/// (cx, cy), relative to that point. The square holds every glyph and stays
/// clear of the circles' edge lines.
fn ink_box(frame: &Frame, cx: f32, cy: f32, ink: impl Fn([u8; 3]) -> bool) -> (i32, i32, i32, i32) {
    let (mut xs, mut ys) = (Vec::new(), Vec::new());
    for y in -26..26 {
        for x in -26..26 {
            if ink(frame.rgb(cx + x as f32, cy + y as f32)) {
                xs.push(x);
                ys.push(y);
            }
        }
    }
    let ends = |v: &[i32]| {
        let lo = v.iter().min().copied().expect("no ink");
        (lo, v.iter().max().copied().expect("no ink"))
    };
    let ((x0, x1), (y0, y1)) = (ends(&xs), ends(&ys));
    (x0, x1, y0, y1)
}

// Glyph ink boxes in px at u = 2, about the circle centre (x min, x max,
// y min, y max), from the component shapes.
const MENU_INK: [f32; 4] = [-22.0, 21.0, -20.0, 19.0];
const SKIP_INK: [f32; 4] = [-16.0, 15.0, -14.0, 13.0];
const PAUSE_REST_INK: [f32; 4] = [-17.0, 16.0, -16.0, 15.0];
const PAUSE_FOCUS_INK: [f32; 4] = [-18.0, 17.0, -18.0, 17.0];

/// The glyph about `centre` has the design's ink box, every bound times
/// `scale` (±1.5 px).
fn assert_ink(
    frame: &Frame,
    what: &str,
    (cx, cy): (f32, f32),
    dark: bool,
    want: [f32; 4],
    scale: f32,
) {
    let ink = |p| {
        if dark {
            luma(p) < 95.0
        } else {
            luma(p) > 140.0
        }
    };
    let (x0, x1, y0, y1) = ink_box(frame, cx, cy, ink);
    let got = [x0, x1, y0, y1];
    assert!(
        got.iter()
            .zip(want)
            .all(|(&g, w)| (g as f32 - w * scale).abs() <= 1.5),
        "{what}: ink box {got:?}, want {want:?} times {scale}"
    );
}

/// Previous and next are mirror images, with equal ink boxes: 8 px (times
/// `scale`) from the centre, previous has ink only on the right (its triangle,
/// past the gap to its bar) and next only on the left.
fn assert_skip_sides(frame: &Frame, what: &str, centres: [(f32, f32); 3], scale: f32) {
    let light = |i: usize, dx: f32| {
        let (x, y) = centres[i];
        luma(frame.rgb(x + dx * scale, y)) > 140.0
    };
    assert!(!light(0, -8.0) && light(0, 8.0), "{what}: previous glyph");
    assert!(light(2, -8.0) && !light(2, 8.0), "{what}: next glyph");
}

/// No live shadow 3 px below a button that does not have focus. `below` holds
/// each button's centre x and the y of that point.
fn assert_no_focus_shadow(app: &App, what: &str, below: &[(f32, f32)]) {
    let on = app.render();
    let off = app.render_without_shadows(false);
    for &(x, y) in below {
        assert_eq!(
            on.rgb(x, y),
            off.rgb(x, y),
            "{what}: shadow under an unfocused button at {x},{y}"
        );
    }
}

/// The live shadow of the focused button at `(cx, cy)` first and last shows,
/// in the column through its centre, at the `want` offsets in px (±3).
fn assert_shadow_extent(on: &Frame, off: &Frame, what: &str, (cx, cy): (f32, f32), want: [i32; 2]) {
    let rows: Vec<i32> = (-130..=130)
        .filter(|&dy| on.rgb(cx, cy + dy as f32) != off.rgb(cx, cy + dy as f32))
        .collect();
    let got = [rows.first(), rows.last()].map(|dy| *dy.expect("no focus shadow"));
    assert!(
        got.iter().zip(want).all(|(&g, w)| (g - w).abs() <= 3),
        "{what}: shadow spans {got:?}, want {want:?}"
    );
}

#[test]
fn round_button_exports_are_committed() {
    slint::platform::set_platform(Box::new(TestPlatform)).unwrap();
    // name, size, circle centre in source px, alpha there.
    for (name, side, (x, y), alpha) in [
        ("menu-rest.png", 112, (56, 56), 204),
        ("lg-focus.png", 112, (56, 56), 255),
        ("sm-rest.png", 88, (44, 44), 255),
        ("sm-focus.png", 88, (44, 44), 255),
        ("md-rest.png", 104, (52, 52), 255),
        ("md-focus.png", 104, (52, 52), 255),
    ] {
        let (w, h, rgba) = button(name);
        assert_eq!((w, h), (side, side), "{name}");
        assert_eq!(rgba[0][3], 0, "{name}: corner");
        assert_eq!(rgba[y * w + x][3], alpha, "{name}: centre");
    }
}

#[test]
fn round_buttons_draw_the_exports() {
    // u = 2: each export pixel is one physical pixel at the end states.
    let app = start(3840, 2160, 20);
    let ui = &app.ui;
    let u = ui.get_u();
    let (mx, my) = (
        ui.get_hamburger_x() + 28.0 * u,
        ui.get_hamburger_y() + 28.0 * u,
    );
    let shade = |a: &Frame, b: &Frame, x: f32, y: f32| -> u32 {
        a.rgb(x, y)
            .iter()
            .zip(b.rgb(x, y))
            .map(|(p, q)| u32::from(p.abs_diff(q)))
            .sum()
    };

    // Menu rest: with shadows off, its export over the wallpaper.
    let frame = app.render();
    let bare = app.render_without_shadows(true);
    assert_over_wallpaper(&bare, "menu-rest.png", (mx - 56.0, my - 56.0), 48.0);
    assert_ink(&frame, "menu rest", (mx, my), false, MENU_INK, 1.0);

    // Media rest: the circles 1:1 and the light glyphs.
    let rest_y = ui.get_card_y() + 498.0 * u;
    let rest_centres = [200.0, 288.0, 376.0].map(|k| (ui.get_card_x() + k * u, rest_y));
    let names = ["previous", "pause", "next"];
    let inks = [SKIP_INK, PAUSE_REST_INK, SKIP_INK];
    let circles = [
        ("sm-rest.png", 44.0),
        ("md-rest.png", 52.0),
        ("sm-rest.png", 44.0),
    ];
    for (i, (name, radius)) in circles.into_iter().enumerate() {
        let (cx, cy) = rest_centres[i];
        assert_drawn(&frame, name, (cx - radius, cy - radius), (cx, cy), 40.0);
        assert_ink(&frame, names[i], (cx, cy), false, inks[i], 1.0);
    }
    assert_skip_sides(&frame, "rest", rest_centres, 1.0);
    let menu_below = (mx, my + 56.0 + 3.0);
    // The point 3 px below media button `i` at `centre`, scaled by `scale`.
    let under =
        |i: usize, (x, y): (f32, f32), scale: f32| (x, y + [44.0, 52.0, 44.0][i] * scale + 3.0);
    let [a, b, c] = [0, 1, 2].map(|i| under(i, rest_centres[i], 1.0));
    assert_no_focus_shadow(&app, "rest", &[menu_below, a, b, c]);

    // Level 1: the card does not scale; the circles keep their rest look.
    let k = 1.0;
    app.key(Key::UpArrow);
    let (ox, oy) = (ui.get_card_x(), ui.get_card_y());
    let cy = oy + k * 498.0 * u;
    let level1 = app.render();
    for (i, across) in [(0, 17.0), (1, 20.0), (2, 17.0)] {
        let got = level1.rgb(ox + k * ([200.0, 288.0, 376.0][i] + across) * u, cy);
        let want = frame.rgb(rest_centres[i].0 + across * u, rest_centres[i].1);
        assert!(
            got.iter().zip(want).all(|(p, q)| p.abs_diff(q) <= 4),
            "button {i} changed its circle: {got:?}, rest {want:?}"
        );
    }
    let centres = [200.0, 288.0, 376.0].map(|x| (ox + k * x * u, cy));
    for i in 0..3 {
        assert_ink(&level1, names[i], centres[i], false, inks[i], k);
    }
    assert_skip_sides(&level1, "level 1", centres, k);
    let below = [0, 1, 2].map(|i| under(i, centres[i], k));
    let [a, b, c] = below;
    assert_no_focus_shadow(&app, "level 1", &[menu_below, a, b, c]);

    // Level 2, one control at a time: amber circle at its own size, dark
    // glyph, the others unchanged, and a live shadow under it.
    let level2 = |control: usize| {
        assert_eq!(ui.get_widget_control(), control as i32);
        let frame = app.render_without_shadows(false);
        let (x, y) = centres[control];
        let r = [44.0, 52.0, 44.0][control];
        for side in [-1.0, 1.0] {
            let p = frame.rgb(x + side * (r * k - 6.0), y);
            assert!(amber(p), "focused {}: {p:?}", names[control]);
            let p = frame.rgb(x + side * (r * k - 1.0), y);
            assert!(!amber(p), "focused {} too big: {p:?}", names[control]);
        }
        for i in 0..3 {
            let focused = i == control;
            let want = if focused && i == 1 {
                PAUSE_FOCUS_INK
            } else {
                inks[i]
            };
            assert_ink(&frame, names[i], centres[i], focused, want, k);
        }
        if control != 1 {
            let dark = |dx: f32| luma(frame.rgb(x + dx * k, y)) < 95.0;
            let prev = control == 0;
            assert!(
                dark(8.0) == prev && dark(-8.0) != prev,
                "focused {}: glyph",
                names[control]
            );
        }
        let on = app.render();
        let extent = [[-66, 86], [-76, 91], [-66, 86]][control];
        assert_shadow_extent(&on, &frame, names[control], (x, y), extent);
        let d = shade(&on, &frame, x, y + r * k + 3.0);
        // The strength 3 px below the circle tells the sm mask from the md one.
        assert!(
            d.abs_diff(47) <= 5,
            "wrong shadow under the focused {}: {d}",
            names[control]
        );
        let mut others = vec![menu_below];
        others.extend((0..3).filter(|&i| i != control).map(|i| below[i]));
        assert_no_focus_shadow(&app, names[control], &others);
    };
    app.key(Key::Return);
    level2(1);
    app.key(Key::RightArrow);
    level2(2);
    app.key(Key::LeftArrow);
    app.key(Key::LeftArrow);
    level2(0);

    // Menu focused: the amber circle 1:1 (so any growth fails), dark bars and
    // the live shadow.
    app.key(Key::Escape);
    app.key(Key::UpArrow);
    assert_eq!(ui.get_focus_zone(), 0);
    let frame = app.render();
    assert_drawn(
        &frame,
        "lg-focus.png",
        (mx - 56.0, my - 56.0),
        (mx, my),
        48.0,
    );
    assert_ink(&frame, "menu focus", (mx, my), true, MENU_INK, 1.0);
    let off = app.render_without_shadows(false);
    let d = shade(&frame, &off, mx, my + 56.0 + 3.0);
    assert!(d > 15, "no shadow under the focused menu button: {d}");
    assert_shadow_extent(&frame, &off, "menu", (mx, my), [-80, 75]);
}

/// One scene three ways: all shadows, without the live ones, without any.
struct Lit {
    on: Frame,
    still: Frame,
    off: Frame,
}

fn lit(app: &App) -> Lit {
    Lit {
        on: app.render(),
        still: app.render_without_shadows(false),
        off: app.render_without_shadows(true),
    }
}

/// 2u below the bottom edge of the tile whose rest top left is (x, y).
fn under_tile(x: f32, y: f32) -> [(f32, f32); 3] {
    [60.0, 136.0, 212.0].map(|dx| (x + dx, y + 156.0))
}

fn alpha(a: &Frame, off: &Frame, x: f32, y: f32) -> f32 {
    1.0 - a.luma(x, y) / off.luma(x, y)
}

/// The visible probe point with the brightest background, if bright enough to measure.
fn pick(lit: &Lit, points: &[(f32, f32)]) -> Option<(f32, f32)> {
    points
        .iter()
        .copied()
        .max_by(|a, b| lit.off.luma(a.0, a.1).total_cmp(&lit.off.luma(b.0, b.1)))
        .filter(|&(x, y)| lit.off.luma(x, y) >= 40.0)
}

/// Alpha range a single tile rest ring of the committed mask may show at the
/// pixel, for a tile at (x, y) at u = 1: any sample within 1px of its centre,
/// as the renderer snaps the ring to whole pixels, +-0.025 for 8-bit rounding.
fn ring_alpha(x: f32, y: f32, (px, py): (f32, f32)) -> (f32, f32) {
    let (width, height, data) = mask("tile-rest.png");
    let at = |v: f32, size: usize| ((v / 2.0).max(0.0) as usize).min(size - 1);
    let (mut low, mut high) = (1.0f32, 0.0f32);
    for dx in [-1.0, 0.0, 1.0] {
        for dy in [-1.0, 0.0, 1.0] {
            let column = at(px.floor() + 0.5 + dx - (x - 16.0), width);
            let row = at(py.floor() + 0.5 + dy - (y - 12.0), height);
            let a = f32::from(data[row * width + column]) / 255.0;
            low = low.min(a);
            high = high.max(a);
        }
    }
    (low - 0.025, high + 0.025)
}

/// Exactly one rest ring around the tile at (x, y), at the single-ring alpha
/// below it and on both sides: its alpha below, and whether it is the cached
/// one. `None` if no point below the tile can be measured.
fn one_ring(
    lit: &Lit,
    (x, y): (f32, f32),
    visible: &dyn Fn(f32, f32) -> bool,
    what: &str,
) -> Option<(f32, bool)> {
    let seen = |points: &[(f32, f32)]| -> Vec<(f32, f32)> {
        let points = points.iter().copied();
        points.filter(|&(px, py)| visible(px, py)).collect()
    };
    let below = seen(&under_tile(x, y));
    let (px, py) = pick(lit, &below)?;
    let a_on = alpha(&lit.on, &lit.off, px, py);
    let a_st = alpha(&lit.still, &lit.off, px, py);
    let cached = (a_on - a_st).abs() <= 0.01;
    let live = a_st <= 0.01;
    let class = if cached { "cached" } else { "live" };
    println!("{what} at {px},{py}: a_on={a_on:.3} a_st={a_st:.3} {class}");
    assert!(
        a_on >= 0.05,
        "{what}: no rest shadow, a_on={a_on} a_st={a_st}"
    );
    assert!(
        cached != live,
        "{what}: not one ring, a_on={a_on} a_st={a_st}"
    );
    // The cached ring is read without the live shadows, which a focused
    // neighbour casts onto these points.
    let frame = if cached { &lit.still } else { &lit.on };
    let sides = seen(&[(x - 3.0, y + 100.0), (x + 274.0, y + 100.0)]);
    for point in below.into_iter().chain(sides) {
        if lit.off.luma(point.0, point.1) < 40.0 {
            continue;
        }
        let a = alpha(frame, &lit.off, point.0, point.1);
        let (low, high) = ring_alpha(x, y, point);
        assert!(
            (low..=high).contains(&a),
            "{what}: alpha {a:.3} at {point:?}, one ring gives {low:.3}..{high:.3}"
        );
    }
    Some((a_on, cached))
}

fn assert_cached_rest_shadow(lit: &Lit, x: f32, y: f32, what: &str) {
    let (_, cached) = one_ring(lit, (x, y), &|_, _| true, what)
        .unwrap_or_else(|| panic!("{what}: no probe point to measure"));
    assert!(cached, "{what}: drawn per frame");
}

fn assert_no_rest_shadow(lit: &Lit, x: f32, y: f32, what: &str) {
    for (px, py) in under_tile(x, y) {
        assert_eq!(
            lit.on.rgb(px, py),
            lit.off.rgb(px, py),
            "{what}: shadow at {px},{py}"
        );
    }
}

/// Right of this the drawer and its edge shadow cover nothing.
fn drawer_edge(ui: &MainWindow) -> f32 {
    if ui.get_drawer_t() > 0.0 {
        ui.get_drawer_x() + 546.0
    } else {
        0.0
    }
}

#[test]
fn home_tiles_have_one_cached_rest_shadow_each() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;
    assert_eq!(ui.get_u(), 1.0);
    let x = |k: usize| ui.get_row_x() + 304.0 * k as f32;

    app.tap(Key::RightArrow);
    advance(100);
    let frames = lit(&app);
    for k in 2..6 {
        assert_cached_rest_shadow(&frames, x(k), ui.get_row_y(), &format!("moving, tile {k}"));
    }
    settle();

    app.key(Key::UpArrow);
    let frames = lit(&app);
    for k in 0..6 {
        assert_cached_rest_shadow(&frames, x(k), ui.get_row_y(), &format!("row, tile {k}"));
    }

    app.key(Key::DownArrow);
    for _ in 0..8 {
        app.key(Key::RightArrow);
    }
    assert_eq!(ui.get_focused_index(), 5);
    app.snapshot(2);
    settle();
    assert_eq!(ui.get_focused_index(), 1);
    app.key(Key::UpArrow);
    assert!(ui.get_widgets_focused());
    let frames = lit(&app);
    for k in 0..2 {
        assert_cached_rest_shadow(
            &frames,
            x(k),
            ui.get_row_y(),
            &format!("two apps, tile {k}"),
        );
    }
    for k in 2..6 {
        assert_no_rest_shadow(
            &frames,
            x(k),
            ui.get_row_y(),
            &format!("two apps, empty {k}"),
        );
    }

    app.open_grid_by_keys();
    advance(1);
    let frames = lit(&app);
    let y = ui.get_quick_y();
    let mut checked = 0;
    for k in 2..6 {
        let points = under_tile(x(k), y);
        if points
            .iter()
            .all(|&(px, py)| px >= drawer_edge(ui) && px < 1920.0 && (0.0..1080.0).contains(&py))
        {
            assert_no_rest_shadow(&frames, x(k), y, &format!("change, empty {k}"));
            checked += 1;
        }
    }
    assert_eq!(checked, 4, "empty places checked");
}

#[test]
fn grid_tiles_have_one_cached_rest_shadow_each() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;
    assert_eq!(ui.get_u(), 1.0);
    app.open_grid_by_keys();
    settle();
    let quick = |lit: &Lit, k: usize, shown: bool| {
        let x = ui.get_row_x() + 304.0 * k as f32;
        let what = format!("quick {k}");
        if shown {
            assert_cached_rest_shadow(lit, x, ui.get_grid_quick_y(), &what);
        } else {
            assert_no_rest_shadow(lit, x, ui.get_grid_quick_y(), &what);
        }
    };
    let all = |lit: &Lit, i: usize, shown: bool| {
        let (x, y) = (ui.invoke_tile_x(i as i32), ui.invoke_tile_y(i as i32));
        let what = format!("all apps {i}");
        if shown {
            assert_cached_rest_shadow(lit, x, y, &what);
        } else {
            assert_no_rest_shadow(lit, x, y, &what);
        }
    };

    app.tap(Key::RightArrow);
    advance(100);
    let frames = lit(&app);
    (2..6).for_each(|k| quick(&frames, k, true));
    (0..18).for_each(|i| all(&frames, i, true));
    settle();

    app.key(Key::UpArrow);
    assert_eq!(ui.get_focus_zone(), 0);
    let frames = lit(&app);
    (0..6).for_each(|k| quick(&frames, k, true));
    (0..18).for_each(|i| all(&frames, i, true));

    app.key(Key::DownArrow);
    for _ in 0..4 {
        app.key(Key::DownArrow);
    }
    assert_eq!(
        (
            ui.get_quick_focused(),
            ui.get_focused_index(),
            ui.get_grid_scroll_row()
        ),
        (false, 19, 1)
    );
    let frames = lit(&app);
    (6..19).for_each(|i| all(&frames, i, true));
    (20..24).for_each(|i| all(&frames, i, false));
    // Nor where row 0, scrolled out above the view, would be.
    (0..6).for_each(|i| all(&frames, i, false));

    app.snapshot(4);
    settle();
    for _ in 0..3 {
        if ui.get_focus_zone() == 0 {
            break;
        }
        app.key(Key::UpArrow);
    }
    assert_eq!(ui.get_focus_zone(), 0);
    let frames = lit(&app);
    (0..4).for_each(|k| quick(&frames, k, true));
    (0..4).for_each(|i| all(&frames, i, true));
    (4..6).for_each(|k| quick(&frames, k, false));
    (4..6).for_each(|i| all(&frames, i, false));
}

fn assert_same_frame(a: &Frame, b: &Frame, time: u64) {
    let rgb = |p: &PremultipliedRgbaColor| (p.red, p.green, p.blue);
    let pairs = a.pixels.iter().zip(&b.pixels);
    let differ = pairs.filter(|(a, b)| rgb(a) != rgb(b)).count();
    assert_eq!(
        differ, 0,
        "{time} ms: pixels differ at the live/cached switch"
    );
}

/// One ring on every visible tile of the home row, Quick access and All apps,
/// and how many tiles of each could be measured.
fn pushed_rest_shadows(app: &App, lit: &Lit, time: &str) -> [usize; 2] {
    let ui = &app.ui;
    let edge = drawer_edge(ui);
    let visible = |x: f32, y: f32| {
        let status = x >= ui.get_status_x() && (44.0..100.0).contains(&y);
        let button = (64.0..120.0).contains(&x) && (44.0..100.0).contains(&y);
        // The focused first column casts its live shadow into the gap right of it.
        let gap = (ui.get_row_x() + 272.0..ui.get_row_x() + 304.0).contains(&x);
        let on_canvas = (0.0..1920.0).contains(&x) && (0.0..1080.0).contains(&y);
        on_canvas && x >= edge && !status && !button && !gap
    };
    let mut counts = [0; 2];
    let (mut low, mut high) = (1.0f32, 0.0f32);
    let mut probe = |group: usize, x: f32, y: f32, k: usize| {
        let what = format!("{time}, group {group}, tile {k}");
        if let Some((a_on, _)) = one_ring(lit, (x, y), &visible, &what) {
            counts[group] += 1;
            low = low.min(a_on);
            high = high.max(a_on);
        }
    };
    for k in 1..6 {
        let x = ui.get_row_x() + 304.0 * k as f32;
        probe(0, x, ui.get_quick_y(), k);
    }
    for i in 0..18 {
        probe(1, ui.invoke_tile_x(i as i32), ui.invoke_tile_y(i as i32), i);
    }
    println!("{time} counts (row, all): {counts:?} a_on {low:.3}..{high:.3}");
    counts
}

#[test]
fn cached_rest_shadows_take_over_without_a_step() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;
    // No side menu closing over the two frames.
    ui.invoke_side_menu_clicked(1);
    app.render();
    // The slide is a hair from its end: the rings are still drawn per frame.
    advance(290);
    assert!(ui.get_grid_t() < 1.0);
    let frames = lit(&app);
    let mut live = 0;
    for i in 0..6 {
        let (x, y) = (ui.invoke_tile_x(i), ui.invoke_tile_y(i));
        if let Some((_, cached)) = one_ring(&frames, (x, y), &|_, _| true, &format!("moving {i}")) {
            assert!(!cached, "tile {i}: cached before the end");
            live += 1;
        }
    }
    assert!(live >= 4, "{live} live rings");
    advance(410);
    assert_eq!(ui.get_grid_t(), 1.0);
    // Exact, apart from the focused tile's shadow on the left: it moves by
    // one level with the last fraction of the slide.
    let end = app.render();
    for y in 0..1080 {
        for x in 390..1920 {
            let (a, b) = (
                frames.on.rgb(x as f32, y as f32),
                end.rgb(x as f32, y as f32),
            );
            assert_eq!(a, b, "({x}, {y}) at the switch");
        }
    }
}

#[test]
fn tile_rest_shadows_follow_the_push_once() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;
    assert_eq!(ui.get_u(), 1.0);

    app.open_grid_by_keys();
    let mut at = 0;
    // All apps rises with the row, from below the canvas.
    for time in [1, 30, 100, 150, 299, 300, 700] {
        advance(time - at);
        at = time;
        let frames = lit(&app);
        // At 30 ms the row crosses the fading card's shadow: only the ghosts.
        if time != 30 {
            let [row, all] = pushed_rest_shadows(&app, &frames, &format!("open {time}"));
            match time {
                1 => assert!(row >= 3 && all == 0),
                100 => assert!(row >= 3),
                _ => assert!(row >= 4 && all >= 15),
            }
        }
        if time == 30 {
            // No ghost of the cached rings at the settled All apps row 1.
            let mut checked = 0;
            for i in 0..6 {
                let (x, y) = (ui.invoke_tile_x(i), ui.get_grid_row1_y());
                if under_tile(x, y).iter().all(|p| p.0 >= drawer_edge(ui)) {
                    assert_no_rest_shadow(&frames, x, y, &format!("ghost {i}"));
                    checked += 1;
                }
            }
            assert!(checked >= 3, "{checked} ghost places checked");
        }
    }

    advance(70);
    app.render();
    app.tap(Key::Home);
    let mut at = 0;
    for time in [0, 1, 100, 299, 300, 700] {
        advance(time - at);
        at = time;
        let frames = lit(&app);
        let [row, all] = pushed_rest_shadows(&app, &frames, &format!("close {time}"));
        match time {
            0 | 1 => assert!(row >= 4 && all >= 15),
            100 => assert!(row >= 3),
            _ => assert!(row >= 4 && all == 0),
        }
    }
}

/// Progress of the guide's cubic-bezier(0.22, 1, 0.36, 1) at time fraction `x`.
fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let at = |a: f32, b: f32, s: f32| {
        3.0 * (1.0 - s) * (1.0 - s) * s * a + 3.0 * (1.0 - s) * s * s * b + s * s * s
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..40 {
        let mid = (lo + hi) / 2.0;
        if at(0.22, 0.36, mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    at(1.0, 1.0, lo)
}

/// widget-alpha, quick-y, quick-label-y and all-shift `ms` after a change from a
/// settled Home (`open`) or grid, at u 1 with the canvas at the origin.
fn motion(ui: &MainWindow, ms: f32, open: bool) -> (f32, f32, f32, f32) {
    let motion = ui.global::<Motion<'_>>();
    let slid = ease(ms / motion.get_slide() as f32);
    let fade = motion.get_fade() as f32;
    let (alpha, p) = if open {
        (1.0 - ease(ms / fade), slid)
    } else {
        let delay = motion.get_fade_in_delay() as f32;
        (ease((ms - delay) / fade), 1.0 - slid)
    };
    (
        alpha,
        868.0 + (182.0 - 868.0) * p,
        812.0 + (132.0 - 812.0) * p,
        (1080.0 - 388.0) * (1.0 - p),
    )
}

fn assert_motion(ui: &MainWindow, ms: f32, open: bool, what: &str) {
    let (alpha, quick_y, label_y, all_shift) = motion(ui, ms, open);
    let got = ui.get_widget_alpha();
    assert!(
        (got - alpha).abs() < 0.02,
        "{what}: widget-alpha {got}, expected {alpha}"
    );
    for (name, got, expected) in [
        ("quick-y", ui.get_quick_y(), quick_y),
        ("quick-label-y", ui.get_quick_label_y(), label_y),
        ("all-shift", ui.get_all_shift(), all_shift),
    ] {
        assert!(
            (got - expected).abs() < 0.5,
            "{what}: {name} {got}, expected {expected}"
        );
    }
}

/// The menu button's and the status bar's pixels.
fn chrome(ui: &MainWindow, frame: &Frame) -> Vec<[u8; 3]> {
    let mut pixels = Vec::new();
    for (x0, y0, w, h) in [
        (64.0, 44.0, 56.0, 56.0),
        (
            ui.get_status_x(),
            ui.get_status_y(),
            ui.get_status_width(),
            ui.get_status_height(),
        ),
    ] {
        for y in 0..h as usize {
            for x in 0..w as usize {
                pixels.push(frame.rgb(x0 + x as f32, y0 + y as f32));
            }
        }
    }
    pixels
}

/// Columns 64..300 with label ink in the 24 lines from `top`.
fn label_ink(frame: &Frame, top: usize) -> Vec<usize> {
    (64..300)
        .filter(|&x| {
            (top..top + 24).any(|y| frame.rgb(x as f32, y as f32).into_iter().min().unwrap() >= 225)
        })
        .collect()
}

fn ink_span(columns: &[usize]) -> usize {
    columns.last().map_or(0, |last| last - columns[0])
}

#[test]
fn motion_block_holds_the_proposal() {
    let app = start(1920, 1080, 6);
    let motion = app.ui.global::<Motion<'_>>();
    assert_eq!(motion.get_slide(), 300);
    assert_eq!(motion.get_fade(), 220);
    assert_eq!(motion.get_fade_in_delay(), 40);
}

#[test]
fn home_shows_quick_access_over_its_six_apps() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;
    assert_eq!(ui.get_quick_label(), "Quick access");
    let columns = label_ink(&app.render(), 814);
    assert!(columns[0] >= 63, "{columns:?}");
    assert!(ink_span(&columns) >= 110, "{columns:?}");
    for _ in 0..8 {
        app.key(Key::RightArrow);
    }
    assert_eq!(ui.get_focused_index(), 5);
    assert_eq!(
        app.render().rgb(64.0 + 304.0 * 5.0 + 136.0, 868.0 + 27.0),
        fill(5)
    );
    for _ in 0..8 {
        app.key(Key::LeftArrow);
    }
    assert_eq!(ui.get_focused_index(), 0);
}

#[test]
fn home_to_grid_slides_and_fades_per_the_guide() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;
    // Plain card background between the track text and the buttons.
    let home = app.render().luma(364.0, 600.0);
    app.open_grid_by_keys();
    let mut at = 0;
    let (mut early, mut late) = (0.0, 0.0);
    for ms in [0u64, 20, 60, 120, 180, 240, 300] {
        advance(ms - at);
        at = ms;
        assert_motion(ui, ms as f32, true, &format!("open {ms} ms"));
        // All apps moves by the same fraction as Quick access.
        let row = (868.0 - ui.get_quick_y()) / (868.0 - 182.0);
        let all = 1.0 - ui.get_all_shift() / 692.0;
        assert!((row - all).abs() < 0.001, "open {ms} ms: {row} {all}");
        let frame = app.render();
        match ms {
            60 => {
                early = frame.luma(364.0, 600.0);
                for k in 1..6usize {
                    let x = 64.0 + 304.0 * k as f32 + 136.0;
                    assert_eq!(frame.rgb(x, ui.get_quick_y() + 27.0), fill(k), "row {k}");
                    assert_ne!(frame.rgb(x, 895.0), fill(k), "row {k} left behind");
                    assert_ne!(frame.rgb(x, 209.0), fill(k), "row {k} already there");
                }
            }
            240 => {
                late = frame.luma(364.0, 600.0);
                assert_eq!(frame.rgb(200.0, ui.invoke_tile_y(0) + 27.0), fill(0));
            }
            _ => {}
        }
    }
    println!("widget luma: home {home:.1}, 60 ms {early:.1}, 240 ms {late:.1}");
    assert!((home - late).abs() >= 10.0, "the probe point shows no card");
    assert!(
        (home.min(late) + 2.0..=home.max(late) - 2.0).contains(&early),
        "no fade: {home} {early} {late}"
    );
}

#[test]
fn menu_button_and_status_bar_never_move() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;
    let rest = chrome(ui, &app.render());
    for open in [true, false] {
        if open {
            ui.invoke_side_menu_clicked(1);
        } else {
            app.tap(Key::Escape);
        }
        for step in 0..=20 {
            assert!(
                chrome(ui, &app.render()) == rest,
                "open {open}, {} ms: chrome changed",
                step * 20
            );
            advance(20);
        }
        assert_eq!(ui.get_grid_view(), open);
    }
}

#[test]
fn the_focused_tile_keeps_its_shadow_into_the_grid() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;
    app.open_grid_by_keys();
    settle();
    for _ in 0..4 {
        app.key(Key::RightArrow);
    }
    let grid = app.render();
    app.key(Key::Escape);
    assert_eq!((ui.get_focus_zone(), ui.get_focused_index()), (3, 0));
    for _ in 0..4 {
        app.key(Key::RightArrow);
    }
    tap(&app.window, Key::Menu);
    advance(400);
    press(&app.window, Key::DownArrow);
    // Strength of the shadows 8u under the focused tile, wherever the row is.
    let shade_under = || {
        let y = ui.get_quick_y() + 176.0;
        let (on, off) = (app.render(), app.render_without_shadows(true));
        [1376.0, 1416.0, 1456.0].map(|x| 1.0 - on.luma(x, y) / off.luma(x, y))
    };
    let home = shade_under();
    tap(&app.window, Key::Return);
    app.render();
    advance(1);
    let first = shade_under();
    for (a, b) in first.iter().zip(home) {
        assert!(b > 0.1 && (a - b).abs() <= 0.05, "{first:?} was {home:?}");
    }
    let mut at = 1;
    for ms in [1, 76, 152, 228, 304] {
        advance(ms - at);
        at = ms;
        assert_eq!(
            (ui.get_focus_zone(), ui.get_focused_index()),
            (4, 4),
            "{ms} ms"
        );
    }
    advance(400 - at);
    assert_same_frame(&grid, &app.render(), 400);
}

#[test]
fn grid_to_home_runs_in_reverse() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;
    app.key(Key::RightArrow);
    app.key(Key::RightArrow);
    let rest = app.render();
    app.open_grid_by_keys();
    settle();
    // A frame at rest, or the fade would start from the value last read.
    app.render();
    app.tap(Key::Escape);
    advance(1);
    assert!(ui.get_has_more_below(), "the pill left at once");
    advance(4);
    let y = 1012.0 + ui.get_all_shift() + 12.0;
    assert_ne!(app.render().rgb(940.0, y), rest.rgb(940.0, y), "no pill");
    let mut at = 5;
    for ms in [20u64, 39, 60, 120, 180, 240, 300] {
        advance(ms - at);
        at = ms;
        assert_motion(ui, ms as f32, false, &format!("close {ms} ms"));
        if ms < 40 {
            assert_eq!(ui.get_widget_alpha(), 0.0, "{ms} ms: no stagger");
        }
        if ms == 60 {
            assert!(ui.get_widget_alpha() > 0.0);
            let frame = app.render();
            let columns = label_ink(&frame, ui.get_quick_label_y() as usize + 2);
            assert!(ink_span(&columns) >= 110, "{columns:?}");
            assert!(label_ink(&frame, 814).is_empty());
        }
    }
    advance(400 - at);
    assert_eq!((ui.get_focus_zone(), ui.get_focused_index()), (3, 2));
    let frame = app.render();
    assert_eq!(frame.rgb(964.0, 945.0), fill(2));
    assert_ne!(frame.rgb(356.0, 945.0), fill(0));
    assert_same_frame(&rest, &frame, 400);
}

/// Sample every 20 ms until the change ends: the row and All apps only go one
/// way (`up` is towards the grid).
fn run_on(app: &App, up: bool, what: &str) {
    let ui = &app.ui;
    let end = if up { 1.0 } else { 0.0 };
    let (mut y, mut alpha, mut shift) =
        (ui.get_quick_y(), ui.get_widget_alpha(), ui.get_all_shift());
    for step in 1..=20 {
        advance(20);
        let now = (ui.get_quick_y(), ui.get_widget_alpha(), ui.get_all_shift());
        if up {
            assert!(
                now.0 <= y + 0.01,
                "{what} {step}: row went back, {y} {}",
                now.0
            );
            assert!(now.2 <= shift + 0.01, "{what} {step}: All apps went back");
            assert!(now.1 <= alpha + 0.001, "{what} {step}: widgets went back");
        } else {
            assert!(
                now.0 >= y - 0.01,
                "{what} {step}: row went back, {y} {}",
                now.0
            );
            assert!(now.1 >= alpha - 0.001, "{what} {step}: widgets went back");
            assert!(now.2 >= shift - 0.01, "{what} {step}: All apps went back");
        }
        (y, alpha, shift) = now;
    }
    assert_eq!(ui.get_grid_t(), end, "{what}: not finished in 400 ms");
}

fn assert_home_at(app: &App, index: i32, what: &str) {
    let ui = &app.ui;
    assert!(!ui.get_grid_view(), "{what}");
    assert_approx(what, ui.get_quick_y(), 868.0);
    assert_approx(what, ui.get_widget_alpha(), 1.0);
    assert_eq!(
        (ui.get_focus_zone(), ui.get_focused_index()),
        (3, index),
        "{what}"
    );
}

#[test]
fn interrupted_change_ends_in_place() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;

    app.open_grid_by_keys();
    advance(114);
    let held = ui.get_widget_alpha();
    assert!(held > 0.0 && held < 1.0, "{held}");
    app.tap(Key::Escape);
    advance(39);
    assert_eq!(ui.get_widget_alpha(), held);
    run_on(&app, false, "Back while opening");
    assert_home_at(&app, 0, "Back while opening");

    app.key(Key::RightArrow);
    app.key(Key::RightArrow);
    app.open_grid_by_keys();
    advance(114);
    app.tap(Key::Home);
    run_on(&app, false, "Home while opening");
    assert_home_at(&app, 0, "Home while opening");

    app.open_grid_by_keys();
    settle();
    app.render();
    app.tap(Key::Escape);
    app.render();
    advance(114);
    app.render();
    ui.invoke_side_menu_clicked(1);
    run_on(&app, true, "Apps while closing");
    assert!(ui.get_grid_view());
    assert_eq!((ui.get_focus_zone(), ui.get_focused_index()), (4, 0));
}

#[test]
fn default_focus_follows_the_app_list() {
    let app = wired(1920, 1080);
    let ui = &app.ui;
    let at = || (ui.get_focus_zone(), ui.get_focused_index());
    assert_eq!(ui.get_focus_zone(), 3);
    assert_eq!(ui.get_tiles().row_count(), 0);
    app.handles.apply(ui, Update::Unavailable);
    assert_eq!(ui.get_focus_zone(), 3);
    assert!(!ui.get_widgets_focused());
    app.snapshot(5);
    assert_eq!(at(), (3, 0));
    app.snapshot(3);
    assert_eq!(at(), (3, 0));
    app.tap(Key::RightArrow);
    assert_eq!(at(), (3, 1));
    app.snapshot(7);
    assert_eq!(at(), (3, 1));
    app.snapshot(0);
    assert_eq!(ui.get_focus_zone(), 1);
    app.snapshot(4);
    assert_eq!(at(), (3, 0));
}

fn assert_default_focus(app: &App, what: &str) {
    let ui = &app.ui;
    assert!(!ui.get_side_menu_open(), "{what}: side menu");
    assert_eq!(app.menu_rows(), 0, "{what}: context menu");
    assert_eq!(ui.get_widget_control(), -1, "{what}: media control");
    assert_home_at(app, 0, what);
}

#[test]
fn home_key_from_every_screen() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;
    let home = |what: &str| {
        app.tap(Key::Home);
        advance(400);
        assert_default_focus(&app, what);
    };
    let keys = |list: &[Key]| {
        for &k in list {
            app.key(k);
        }
    };
    let grid = || {
        app.open_grid_by_keys();
        settle();
    };
    use Key::{DownArrow as Down, Menu, Return, RightArrow as Right, UpArrow as Up};

    grid();
    keys(&[Right, Right, Right]);
    home("Quick access");

    grid();
    keys(&[Down, Down, Down, Down, Right]);
    assert_eq!((ui.get_focused_index(), ui.get_grid_scroll_row()), (19, 1));
    home("All apps, scrolled");
    ui.invoke_side_menu_clicked(1);
    settle();
    assert_eq!(
        (
            ui.get_quick_focused(),
            ui.get_focused_index(),
            ui.get_grid_scroll_row()
        ),
        (false, 19, 1),
        "grid memory"
    );
    home("All apps again");

    keys(&[Right, Right, Menu]);
    home("side menu on Home");

    grid();
    keys(&[Menu]);
    home("side menu in the grid");

    keys(&[Right, Right]);
    ui.invoke_tile_context_menu(2);
    assert_eq!(app.menu_rows(), 0, "no menu on Home");
    home("tile on Home");

    grid();
    ui.invoke_quick_context_menu(1);
    assert_eq!(app.menu_rows(), 3);
    home("context menu in the grid");

    keys(&[Up, Return, Right]);
    assert_eq!(ui.get_widget_control(), 2);
    home("media controls");

    keys(&[Up]);
    home("media card");

    keys(&[Up, Up]);
    assert_eq!(ui.get_focus_zone(), 0);
    home("menu button");

    keys(&[Right, Right, Right, Right]);
    home("Home itself");

    app.open_grid_by_keys();
    advance(114);
    home("during the change");

    grid();
    keys(&[Menu]);
    ui.invoke_side_menu_clicked(0);
    advance(400);
    assert_default_focus(&app, "menu Home from the grid");

    keys(&[Right, Right, Right, Menu]);
    ui.invoke_side_menu_clicked(0);
    advance(400);
    assert_default_focus(&app, "menu Home from Home");

    app.snapshot(0);
    app.key(Up);
    assert_eq!(ui.get_focus_zone(), 0);
    app.key(Key::Home);
    assert_eq!(ui.get_focus_zone(), 1);
}

#[test]
fn widget_back_returns_to_the_app_row() {
    let app = start(1920, 1080, 20);
    app.key(Key::RightArrow);
    app.key(Key::RightArrow);
    app.key(Key::UpArrow);
    app.key(Key::Escape);
    assert_eq!(
        (app.ui.get_focus_zone(), app.ui.get_focused_index()),
        (3, 2)
    );
}

#[test]
fn widget_back_without_apps_stays() {
    let app = start(1920, 1080, 0);
    assert_eq!(app.ui.get_focus_zone(), 1);
    app.key(Key::Escape);
    assert_eq!(app.ui.get_focus_zone(), 1);
}

#[test]
fn empty_slots_fade_and_grid_parts_rise() {
    let app = start(1920, 1080, 30);
    let ui = &app.ui;
    let col = |f: &Frame| {
        (200..700)
            .step_by(20)
            .map(|y| f.luma(960.0, y as f32))
            .collect::<Vec<_>>()
    };
    let home = col(&app.render());
    // No side menu over the heading.
    ui.invoke_side_menu_clicked(1);
    app.render();
    advance(25);
    let f = app.render();
    let mid = col(&f);
    // All apps heading on its way up.
    let top_now = 388.0 + ui.get_all_shift();
    advance(205);
    let gone = col(&app.render());
    let sum = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| (a - b).abs()).sum::<f32>();
    let r = sum(&mid, &gone) / sum(&home, &gone);
    assert!((r - 0.5).abs() < 0.2, "empty slots do not fade: {r}");
    let ink = |f: &Frame, x: std::ops::Range<usize>, y: f32| {
        (y as usize..y as usize + 30).any(|y| {
            x.clone()
                .any(|x| f.rgb(x as f32, y as f32).iter().all(|&c| c >= 225))
        })
    };
    let top = top_now;
    assert!(ink(&f, 64..150, top), "no All apps heading at {top}");
    assert!(!ink(&f, 64..150, 388.0), "heading already at its place");
    settle();
    app.key(Key::Escape);
    let rest = app.render();
    app.open_grid_by_keys();
    settle();
    app.tap(Key::Escape);
    advance(100);
    let f = app.render();
    // Between two tile columns, where the settled pill sat.
    for x in 950..971 {
        let (a, b) = (f.rgb(x as f32, 1024.0), rest.rgb(x as f32, 1024.0));
        assert!(
            a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 8),
            "pill stayed: {a:?} {b:?}"
        );
    }
}

#[test]
fn grid_quick_tile_has_the_grid_focus_shadow() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;
    app.open_grid_by_keys();
    settle();
    // Rows the live focus shadow reaches, about the focused tile's own top.
    let extent = |top: f32| {
        let on = app.render();
        let off = app.render_without_shadows(false);
        let rows: Vec<i32> = (-60..220)
            .filter(|&dy| on.rgb(200.0, top + dy as f32) != off.rgb(200.0, top + dy as f32))
            .collect();
        (rows.first().copied(), rows.last().copied())
    };
    let quick = extent(ui.get_grid_quick_y());
    app.key(Key::DownArrow);
    let all = extent(ui.invoke_tile_y(0));
    let near = |a: Option<i32>, b: Option<i32>| (a.unwrap() - b.unwrap()).abs() <= 3;
    assert!(
        near(quick.0, all.0) && near(quick.1, all.1),
        "the grid Quick access tile has another focus shadow"
    );
}

#[test]
fn wheel_is_a_no_op_on_home() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;
    app.key(Key::RightArrow);
    for delta in [120.0, -120.0] {
        ui.invoke_tile_scrolled(delta);
        assert_eq!(
            (ui.get_focus_zone(), ui.get_focused_index()),
            (3, 1),
            "wheel moved Home focus"
        );
    }
}

#[test]
fn home_focus_stays_on_the_row_after_a_reorder() {
    let app = wired(1920, 1080);
    let ui = &app.ui;
    let tiles = |order: &[usize]| {
        let all = sample_catalog(20);
        Update::Snapshot {
            tiles: order.iter().map(|&i| all[i].clone()).collect(),
            running: HashSet::new(),
        }
    };
    let order: Vec<usize> = (0..20).collect();
    app.handles.apply(ui, tiles(&order));
    app.tap(Key::RightArrow);
    let mut moved = order.clone();
    moved.swap(1, 10);
    app.handles.apply(ui, tiles(&moved));
    assert!(
        ui.get_focused_index() < 6,
        "focus off the row: {}",
        ui.get_focused_index()
    );
}

#[test]
fn pointer_focus_and_widget_ok_leave_the_default() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;
    hover(&app.window, 64.0 + 304.0 * 3.0 + 136.0, 945.0);
    advance(400);
    assert_eq!(ui.get_focused_index(), 3);
    app.snapshot(20);
    assert_eq!(
        ui.get_focused_index(),
        3,
        "a list update stole pointer focus"
    );
    app.tap(Key::Home);
    app.snapshot(0);
    app.tap(Key::Return);
    assert_eq!(ui.get_focus_zone(), 2);
    app.snapshot(5);
    assert_eq!(
        ui.get_focus_zone(),
        1,
        "a list update left the widget after OK"
    );
}

#[test]
fn no_apps_message_is_centred() {
    let app = start(1920, 1080, 0);
    let empty = app.render();
    // One app draws one tile at the left and no message.
    app.snapshot(1);
    settle();
    let one = app.render();
    let columns: Vec<usize> = (500..1856)
        .filter(|&x| {
            (868..900).any(|y| empty.rgb(x as f32, y as f32) != one.rgb(x as f32, y as f32))
        })
        .collect();
    assert!(!columns.is_empty(), "no message right of the first tile");
    let (first, last) = (columns[0], *columns.last().unwrap());
    println!("message ink {first}..{last}");
    assert!(
        last - first > 100 && ((first + last) / 2).abs_diff(960) <= 6,
        "message off centre: {first}..{last}"
    );
}

#[test]
fn widget_rest_shadow_fades_with_the_card() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;
    // Just right of the card, above where the row is by 25 ms.
    let (x, y) = (ui.get_card_x() + 588.0, ui.get_card_y() + 200.0);
    let darkening = || app.render_without_shadows(true).luma(x, y) - app.render().luma(x, y);
    // No side menu over the probe.
    ui.invoke_side_menu_clicked(1);
    app.render();
    advance(1);
    let full = darkening();
    advance(24);
    let half = darkening();
    advance(205);
    let gone = darkening();
    assert!(full >= 4.0, "no shadow as the change starts: {full}");
    assert!(
        half >= 1.0 && half <= full - 1.0,
        "the shadow does not fade: {full} {half}"
    );
    assert!(gone.abs() < 1.0, "the shadow stayed: {gone}");
}

#[test]
fn all_apps_tile_keeps_its_focus_while_it_rises() {
    let app = start(1920, 1080, 20);
    let ui = &app.ui;
    app.open_grid_by_keys();
    settle();
    app.key(Key::DownArrow);
    app.key(Key::RightArrow);
    app.key(Key::Escape);
    app.open_grid_by_keys();
    advance(228);
    assert_eq!((ui.get_focus_zone(), ui.get_focused_index()), (5, 1));
    // Left of the rest rect, inside the grown body.
    let (x, y) = (ui.invoke_tile_x(1) - 18.0, ui.invoke_tile_y(1) + 27.0);
    assert_eq!(app.render().rgb(x, y), fill(1), "no grown tile at {x},{y}");
}
