#![cfg(feature = "renderer-software")]
use albox_launcher::model::{Tile, TileAction, TileKind};
use albox_launcher::{tile_view, MainWindow};
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Platform, WindowAdapter};
use slint::ComponentHandle;
use std::rc::Rc;
struct TestPlatform(Rc<MinimalSoftwareWindow>);
impl Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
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
        ui.set_focused_index(1);
        let mut pixels = vec![PremultipliedRgbaColor::default(); w * h];
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, w);
        });
        let u = ui.get_u();
        let x = (ui.get_row_x() + 355.0 * u + 150.0 * u) as usize;
        let ring = (0..26).any(|dy| {
            let p = pixels[(ui.get_row_y() as usize + dy) * w + x];
            p.red > 200 && p.green > 120 && p.green < 210 && p.blue < 100
        });
        assert!(ring, "{w}x{h}: second focus ring not painted");
        let first_x = (ui.get_row_x() + 150.0 * u) as usize;
        assert!(
            !(0..26).any(|dy| {
                let p = pixels[(ui.get_row_y() as usize + dy) * w + first_x];
                p.red > 200 && p.green > 120 && p.green < 210 && p.blue < 100
            }),
            "{w}x{h}: first tile retained focus ring"
        );
        assert_eq!(ui.get_page_start(), 0);
    }
}
