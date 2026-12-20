#![cfg(feature = "renderer-software")]
use albox_launcher::MainWindow;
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
fn wallpaper_is_static_across_launch_mode() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
    window.set_size(slint::PhysicalSize::new(1280, 720));
    let ui = MainWindow::new().unwrap();
    ui.show().unwrap();
    let draw = || {
        let mut pixels = vec![PremultipliedRgbaColor::default(); 1280 * 720];
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, 1280);
        });
        pixels
    };
    let idle = draw();
    let wallpaper = idle[200 * 1280 + 700];
    assert!(wallpaper.blue > wallpaper.red, "wallpaper did not load");
    ui.set_mode(1);
    let launching = draw();
    assert!(
        launching.iter().all(|p| p.alpha == 0),
        "launch mode caused an unnecessary redraw"
    );
}
