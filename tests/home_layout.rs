#![cfg(feature = "renderer-software")]
use albox_launcher::dispatcher::{Command, Operation, Update};
use albox_launcher::model::catalog_tiles;
use albox_launcher::MainWindow;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::ComponentHandle;
use slint::LogicalPosition;
use std::collections::HashSet;
use std::rc::Rc;

#[allow(dead_code)]
mod controller {
    include!("../src/main.rs");
}
struct TestPlatform(Rc<MinimalSoftwareWindow>);
impl Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}
fn key(w: &MinimalSoftwareWindow, k: Key) {
    w.dispatch_event(WindowEvent::KeyPressed { text: k.into() });
}
fn release(w: &MinimalSoftwareWindow, k: Key) {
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
fn sample(
    pixels: &[slint::platform::software_renderer::PremultipliedRgbaColor],
    width: usize,
    x: f32,
    y: f32,
) -> (u8, u8, u8) {
    let p = pixels[y as usize * width + x as usize];
    (p.red, p.green, p.blue)
}
fn inside(x: f32, y: f32, width: f32, height: f32, cx: f32, cy: f32, u: f32) {
    assert!(
        x >= cx
            && y >= cy
            && x + width <= cx + 1920.0 * u + 0.1
            && y + height <= cy + 1080.0 * u + 0.1
    );
}
#[test]
fn figma_home_catalog_menu_and_geometry() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
    let ui = MainWindow::new().unwrap();
    ui.show().unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel::<Command>(16);
    let handles = controller::wire_window(&ui, tx);
    let tiles = catalog_tiles(&serde_json::json!([
        {"id":"com.albox.app.one","name":"One"}, {"id":"com.albox.app.two","name":"Two"},
        {"id":"com.albox.app.three","name":"Three"}, {"id":"com.albox.app.four","name":"Four"},
        {"id":"com.albox.app.five","name":"Five"}
    ]))
    .unwrap();
    handles.apply(
        &ui,
        Update::Snapshot {
            tiles,
            running: HashSet::new(),
        },
    );
    for (w, h) in [(1920, 1080), (3840, 2160), (1720, 1440)] {
        window.set_size(slint::PhysicalSize::new(w, h));
        let u = (w as f32 / 1920.0).min(h as f32 / 1080.0);
        let (cx, cy) = ((w as f32 - 1920.0 * u) / 2.0, (h as f32 - 1080.0 * u) / 2.0);
        assert!((ui.get_u() - u).abs() < 0.001);
        assert!((ui.get_canvas_x() - cx).abs() < 0.1 && (ui.get_canvas_y() - cy).abs() < 0.1);
        // Normalized design rectangles: hamburger (100,50,66,66), status
        // (1440,50,380,66), app row (100,438,1720,210), cards
        // (100+587*k,710,546,245), menu (70,140,400,520).
        for (x, y, ww, hh) in [
            (
                ui.get_hamburger_x(),
                ui.get_hamburger_y(),
                66.0 * u,
                66.0 * u,
            ),
            (
                ui.get_status_x(),
                ui.get_status_y(),
                ui.get_status_width(),
                ui.get_status_height(),
            ),
            (
                ui.get_row_x(),
                ui.get_row_y(),
                ui.get_row_width(),
                ui.get_row_height(),
            ),
            (
                ui.get_menu_x(),
                ui.get_menu_y(),
                ui.get_menu_width(),
                ui.get_menu_height(),
            ),
        ] {
            inside(x, y, ww, hh, cx, cy, u);
        }
        assert!((ui.get_row_x() - cx - 100.0 * u).abs() < 0.1);
        assert!((ui.get_status_x() - cx - 1440.0 * u).abs() < 0.1);
        assert!(ui.get_row_y() + ui.get_row_height() < ui.get_card_y());
        assert!(ui.get_card_x() + 3.0 * ui.get_card_width() + 2.0 * 41.0 * u <= cx + 1920.0 * u);
        inside(
            ui.get_card_x(),
            ui.get_card_y(),
            ui.get_card_width(),
            ui.get_card_height(),
            cx,
            cy,
            u,
        );
        assert!(ui.get_hamburger_x() + 66.0 * u < ui.get_status_x());
        // Paint every resolution, including the 4K frame; sample each visible
        // layer rather than accepting merely allocated geometry.
        let mut pixels = vec![
            slint::platform::software_renderer::PremultipliedRgbaColor::default();
            w as usize * h as usize
        ];
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, w as usize);
        });
        let near = |actual: (u8, u8, u8), expected: (u8, u8, u8)| {
            actual.0.abs_diff(expected.0) <= 12
                && actual.1.abs_diff(expected.1) <= 12
                && actual.2.abs_diff(expected.2) <= 12
        };
        let wallpaper = sample(&pixels, w as usize, cx + 960.0 * u, cy + 120.0 * u);
        let pebbles = sample(&pixels, w as usize, cx + 960.0 * u, cy + 1055.0 * u);
        assert!(
            near(wallpaper, (128, 134, 156)),
            "{w}x{h}: sky wallpaper sample mismatch: {wallpaper:?}"
        );
        assert!(
            near(pebbles, (63, 67, 70)),
            "{w}x{h}: pebbles wallpaper sample mismatch: {pebbles:?}"
        );
        let status = sample(
            &pixels,
            w as usize,
            ui.get_status_x() + 20.0 * u,
            ui.get_status_y() + 30.0 * u,
        );
        assert_ne!(status, wallpaper, "{w}x{h}: status pill absent");
        for k in 0..3 {
            let x = ui.get_card_x() + (k as f32 * 587.0 + 40.0) * u;
            let y = ui.get_card_y() + 150.0 * u;
            let card = sample(&pixels, w as usize, x, y);
            let background = sample(&pixels, w as usize, x, ui.get_card_y() - 20.0 * u);
            assert_ne!(card, background, "{w}x{h}: card {k} absent");
        }
    }
    window.set_size(slint::PhysicalSize::new(1920, 1080));
    key(&window, Key::RightArrow);
    assert_eq!(ui.get_focused_index(), 1); // solid focus ring follows second tile
    key(&window, Key::Return);
    release(&window, Key::Return);
    let cmd = rx.try_recv().unwrap();
    assert_eq!(cmd.op, Operation::Launch);
    assert_eq!(cmd.id, "com.albox.app.four"); // catalog is sorted by name
                                              // A real hamburger pointer click opens the inert menu. A tile click
                                              // behind it must not reach the dispatcher.
    click(
        &window,
        ui.get_hamburger_x() + 33.0,
        ui.get_hamburger_y() + 33.0,
    );
    assert!(ui.get_side_menu_open());
    click(
        &window,
        ui.get_row_x() + ui.get_row_width() - 40.0,
        ui.get_row_y() + 50.0,
    );
    assert!(
        rx.try_recv().is_err(),
        "tile click leaked through side menu"
    );
    click(
        &window,
        ui.get_hamburger_x() + 33.0,
        ui.get_hamburger_y() + 33.0,
    );
    assert!(!ui.get_side_menu_open());
    window.dispatch_event(WindowEvent::KeyPressed { text: "m".into() });
    assert!(ui.get_side_menu_open());
    assert_eq!(ui.get_menu_selected(), 0);
    key(&window, Key::DownArrow);
    assert_eq!(ui.get_menu_selected(), 1);
    key(&window, Key::Return);
    release(&window, Key::Return);
    assert!(!ui.get_side_menu_open());
    assert!(rx.try_recv().is_err());
    window.dispatch_event(WindowEvent::KeyPressed { text: "m".into() });
    key(&window, Key::Return);
    handles.apply(
        &ui,
        Update::Snapshot {
            tiles: catalog_tiles(&serde_json::json!([
                {"id":"com.albox.app.four","name":"Four"}, {"id":"com.albox.app.five","name":"Five"}
            ]))
            .unwrap(),
            running: HashSet::new(),
        },
    );
    release(&window, Key::Return);
    assert!(rx.try_recv().is_err());
    // A tile press interrupted by opening and closing the side menu cannot launch.
    key(&window, Key::Return);
    window.dispatch_event(WindowEvent::KeyPressed { text: "m".into() });
    window.dispatch_event(WindowEvent::KeyPressed { text: "m".into() });
    release(&window, Key::Return);
    assert!(rx.try_recv().is_err());
    window.dispatch_event(WindowEvent::KeyPressed { text: "m".into() });
    ui.invoke_side_menu_clicked(0);
    assert!(!ui.get_side_menu_open());
    println!("FIGMA_HOME_LAYOUT PASS 1920x1080 3840x2160");
}
