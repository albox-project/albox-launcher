#![cfg(feature = "renderer-software")]
use albox_launcher::controller;
use albox_launcher::debug::{self, DebugSink};
use albox_launcher::dispatcher::{Command, Operation, Update};
use albox_launcher::model::catalog_tiles;
use albox_launcher::MainWindow;
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

thread_local! {
    static FAKE_TIME_MS: Cell<u64> = const { Cell::new(0) };
}

struct TestPlatform(Rc<MinimalSoftwareWindow>);
impl Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(FAKE_TIME_MS.get())
    }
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

fn tap(w: &MinimalSoftwareWindow, k: Key) {
    press(w, k);
    w.dispatch_event(WindowEvent::KeyReleased { text: k.into() });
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

fn sample_catalog(count: usize) -> Vec<albox_launcher::model::Tile> {
    let entries: Vec<_> = (0..count)
        .map(|i| {
            serde_json::json!({
                "id": format!("com.albox.app.a{i:02}"),
                "name": format!("App {i}"),
            })
        })
        .collect();
    catalog_tiles(&serde_json::Value::Array(entries)).unwrap()
}

fn draw(window: &MinimalSoftwareWindow, w: usize, h: usize) -> Vec<PremultipliedRgbaColor> {
    let mut pixels = vec![PremultipliedRgbaColor::default(); w * h];
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, w);
    });
    pixels
}

fn assert_approx(name: &str, actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 0.25,
        "{name}: got {actual}, expected {expected}"
    );
}

#[test]
fn albox_4k_six_column_layout_and_navigation() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
    let ui = MainWindow::new().unwrap();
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
        assert_approx("status-x", ui.get_status_x(), cx + 1536.0 * u);
        assert_approx("status-y", ui.get_status_y(), cy + 44.0 * u);
        assert_approx("status-w", ui.get_status_width(), 320.0 * u);
        assert_approx("status-h", ui.get_status_height(), 58.0 * u);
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
            running: HashSet::from(["com.albox.app.a00".into()]),
        },
    );
    settle();

    // 3. Home row: 6-column paging & Down is a no-op.
    assert_eq!(ui.get_focused_index(), 0);
    assert_eq!(ui.get_page_start(), 0);
    press(&window, Key::DownArrow);
    assert!(
        !ui.get_grid_view(),
        "Down on Home row must not enter Grid (T996)"
    );
    assert_eq!(ui.get_focused_index(), 0);
    for _ in 0..6 {
        press(&window, Key::RightArrow);
    }
    assert_eq!(ui.get_focused_index(), 6);
    assert_eq!(ui.get_page_start(), 6);

    // 4. Home Up -> MediaWidget (slot 0); empty slots 1 & 2 are skipped.
    press(&window, Key::UpArrow);
    assert!(ui.get_widgets_focused());
    assert_eq!(ui.get_widget_focused_index(), 0);
    press(&window, Key::RightArrow);
    assert_eq!(ui.get_widget_focused_index(), 0);
    press(&window, Key::LeftArrow);
    assert_eq!(ui.get_widget_focused_index(), 0);

    // 5. Up from MediaWidget -> MenuButton (highlighted in Amber Signal #F5A524).
    press(&window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    settle();
    let u = ui.get_u();
    let pixels = draw(&window, 1280, 720);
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

    // Grid navigation: Down moves by 6 columns, Up on row 0 focuses MenuButton.
    press(&window, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 6);
    press(&window, Key::UpArrow);
    assert_eq!(ui.get_focused_index(), 0);
    press(&window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    press(&window, Key::DownArrow);
    assert!(!ui.get_hamburger_focused());
    assert!(ui.get_grid_view());

    // 7. Launch, context menu, status toast, and Back -> Home.
    tap(&window, Key::Return);
    let cmd = rx.try_recv().unwrap();
    assert_eq!(cmd.op, Operation::Launch);
    assert_eq!(cmd.id, "com.albox.app.a00");

    ui.invoke_tile_context_menu(0);
    assert_eq!(ui.get_menu_items().row_count(), 4);
    ui.invoke_menu_clicked(3);
    assert!(ui.get_toast().contains("Running"));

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
    assert_eq!(ui.get_widget_focused_index(), 0);

    // Debug sink recorded focus/drawer events.
    let recorded = debug_lines.borrow();
    assert!(recorded.iter().any(|l| l.starts_with("LAUNCHER_FOCUS")));
    assert!(recorded.iter().any(|l| l.starts_with("LAUNCHER_DRAWER")));
    debug::set_debug_sink(None);
}
