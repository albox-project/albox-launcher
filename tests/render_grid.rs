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
fn five_tiles_render_with_solid_focus_without_animation() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
    let ui = MainWindow::new().unwrap();
    ui.show().unwrap();
    let tiles: Vec<_> = (0..5)
        .map(|i| {
            tile_view(&Tile {
                id: format!("app-{i}"),
                label: format!("App {i}"),
                icon: "X".into(),
                color: "#ff0000".into(),
                kind: TileKind::App,
                action: TileAction::Builtin,
                icon_path: None,
            })
        })
        .collect();
    ui.set_tiles(Rc::new(slint::VecModel::from(tiles)).into());
    for (w, h) in [(1280usize, 720usize), (1920, 1080)] {
        window.set_size(slint::PhysicalSize::new(w as u32, h as u32));
        assert!(
            !window.has_active_animations(),
            "{w}x{h}: resize started an animation"
        );
        let _ = ui.get_ring_x();
        ui.set_focused_index(1);
        let _ = ui.get_ring_x();
        settle();
        let mut pixels = vec![PremultipliedRgbaColor::default(); w * h];
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, w);
        });
        let u = ui.get_u();
        let x = (ui.get_row_x() + 372.0 * u + 170.0 * u) as usize;
        let top = (ui.get_row_y() - 14.0 * u) as usize;
        let ring = (0..14).any(|dy| {
            let p = pixels[(top + dy) * w + x];
            p.red > 220 && p.green > 220 && p.blue > 220
        });
        assert!(ring, "{w}x{h}: second focus ring not painted");
        let first_x = (ui.get_row_x() + 170.0 * u) as usize;
        assert!(
            !(0..14).any(|dy| {
                let p = pixels[(top + dy) * w + first_x];
                p.red > 220 && p.green > 220 && p.blue > 220
            }),
            "{w}x{h}: first tile retained focus ring"
        );
        assert_eq!(ui.get_page_start(), 0);
    }
}
