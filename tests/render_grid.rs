#![cfg(feature = "renderer-software")]
use albox_launcher::model::{Tile, TileAction, TileKind};
use albox_launcher::{tile_view, MainWindow};
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Platform, WindowAdapter};
use slint::ComponentHandle;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static FAKE_TIME_MS: AtomicU64 = AtomicU64::new(0);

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
fn six_tiles_render_with_center_scale_focus_without_resize_animation() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
    let ui = MainWindow::new().unwrap();
    ui.show().unwrap();
    let tiles: Vec<_> = (0..6)
        .map(|i| {
            tile_view(&Tile {
                id: format!("app-{i}"),
                label: format!("App {i}"),
                icon: "X".into(),
                color: "#2e6da4".into(),
                kind: TileKind::App,
                action: TileAction::Builtin,
                icon_path: None,
            })
        })
        .collect();
    ui.set_tiles(Rc::new(slint::VecModel::from(tiles)).into());
    ui.set_quick_apps(Rc::new(slint::VecModel::from(vec![0, 1, 2, 3, 4, 5])).into());
    for (w, h) in [(1280usize, 720usize), (1920, 1080)] {
        window.set_size(slint::PhysicalSize::new(w as u32, h as u32));
        assert!(
            !window.has_active_animations(),
            "{w}x{h}: resize started an animation"
        );
        ui.set_focused_index(1);
        settle();
        let mut pixels = vec![PremultipliedRgbaColor::default(); w * h];
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, w);
        });
        let u = ui.get_u();
        // Focused tile #1 expands 14u above the rest-state row top (row_y - 14u).
        let x_focused = (ui.get_row_x() + 304.0 * u + 136.0 * u) as usize;
        let x_rest = (ui.get_row_x() + 136.0 * u) as usize;
        let above_row_y = (ui.get_row_y() - 8.0 * u) as usize;
        let p_focused = pixels[above_row_y * w + x_focused];
        let p_rest = pixels[above_row_y * w + x_rest];
        assert!(
            p_focused.blue > p_focused.red + 40,
            "{w}x{h}: focused tile did not scale above rest row: {p_focused:?}"
        );
        assert!(
            p_focused.blue > p_rest.blue + 20,
            "{w}x{h}: unfocused tile unexpectedly extended above row: {p_rest:?}"
        );
        assert_eq!(ui.get_columns(), 6);
    }
}
