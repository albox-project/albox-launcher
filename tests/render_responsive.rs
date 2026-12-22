#![cfg(feature = "renderer-software")]
use albox_launcher::dispatcher::{Command, Update};
use albox_launcher::model::{Tile, TileAction, TileKind};
use albox_launcher::MainWindow;
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Key, Platform, WindowAdapter, WindowEvent};
use slint::ComponentHandle;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
static FAKE_TIME_MS: AtomicU64 = AtomicU64::new(0);
#[allow(dead_code)]
mod controller {
    include!("../src/main.rs");
}
struct TestPlatform(Rc<MinimalSoftwareWindow>);
impl Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(FAKE_TIME_MS.load(Ordering::SeqCst))
    }
}
fn settle() {
    FAKE_TIME_MS.fetch_add(400, Ordering::SeqCst);
    slint::platform::update_timers_and_animations();
}
#[test]
fn fourteen_tiles_page_and_resize_without_losing_focus() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
    let ui = MainWindow::new().unwrap();
    ui.show().unwrap();
    let (tx, _rx) = std::sync::mpsc::sync_channel::<Command>(8);
    let handles = controller::wire_window(&ui, tx);
    let tiles = (0..14)
        .map(|i| Tile {
            id: format!("app-{i:02}"),
            label: format!("App {i}"),
            icon: "X".into(),
            color: "#ff0000".into(),
            kind: TileKind::App,
            action: TileAction::Builtin,
            icon_path: None,
        })
        .collect();
    handles.apply(
        &ui,
        Update::Snapshot {
            tiles,
            running: HashSet::new(),
        },
    );
    for _ in 0..7 {
        let _ = ui.get_ring_x();
        window.dispatch_event(WindowEvent::KeyPressed {
            text: Key::RightArrow.into(),
        });
    }
    let _ = ui.get_ring_x();
    assert_eq!(ui.get_focused_index(), 7);
    settle();
    let _ = ui.get_ring_x();
    for (w, h) in [
        (1920usize, 1080usize),
        (1720, 1440),
        (900, 720),
        (3840, 2160),
    ] {
        window.set_size(slint::PhysicalSize::new(w as u32, h as u32));
        assert!(
            !window.has_active_animations(),
            "{w}x{h}: resize started an animation"
        );
        assert_eq!(ui.get_page_start(), 5);
        assert_eq!(ui.get_focused_index(), 7);
        assert!(ui.get_row_x() + ui.get_row_width() <= w as f32 + 0.1);
        let mut pixels = vec![PremultipliedRgbaColor::default(); w * h];
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, w);
        });
        let u = ui.get_u();
        let x = (ui.get_row_x() + 2.0 * 372.0 * u + 30.0 * u) as usize;
        let y = (ui.get_row_y() + 30.0 * u) as usize;
        let p = pixels[y * w + x];
        assert!(
            p.red > 150 && p.green < 120,
            "{w}x{h}: selected tile missing"
        );
    }
    println!("RESPONSIVE_LAYOUT_OK 1920x1080 1720x1440 900x720 3840x2160");
}
