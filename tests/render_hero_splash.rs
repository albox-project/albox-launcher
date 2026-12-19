// Adapted from RustTV (damienmiheev/rusttv, commit 1247e22), licensed MIT.
// See THIRD_PARTY and LICENSE-MIT.
#![cfg(feature = "renderer-software")]

use albox_launcher::model::{Tile, TileAction, TileKind};
use albox_launcher::{hero_glow, tile_view, MainWindow};
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Platform, WindowAdapter};
use slint::ComponentHandle;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static MOCK_MILLIS: AtomicU64 = AtomicU64::new(0);

struct SwPlatform {
    window: Rc<MinimalSoftwareWindow>,
}

impl Platform for SwPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.window.clone())
    }

    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(MOCK_MILLIS.load(Ordering::Relaxed))
    }
}

fn tile() -> Tile {
    Tile {
        id: "hero".into(),
        label: "Hero App".into(),
        icon: "H".into(),
        color: "#315c9b".into(),
        kind: TileKind::App,
        action: TileAction::Builtin,
        icon_path: None,
    }
}

fn advance(millis: u64) {
    slint::platform::update_timers_and_animations();
    MOCK_MILLIS.fetch_add(millis, Ordering::Relaxed);
    slint::platform::update_timers_and_animations();
}

fn draw(
    window: &MinimalSoftwareWindow,
    width: usize,
    height: usize,
) -> Vec<PremultipliedRgbaColor> {
    let mut buffer = vec![PremultipliedRgbaColor::default(); width * height];
    window.draw_if_needed(|renderer| {
        renderer.render(&mut buffer, width);
    });
    buffer
}

fn save_ppm(buffer: &[PremultipliedRgbaColor], width: usize, height: usize, path: &str) {
    let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
    for pixel in buffer {
        ppm.push(pixel.red);
        ppm.push(pixel.green);
        ppm.push(pixel.blue);
    }
    std::fs::write(path, ppm).unwrap();
}

fn accent_pixels(buffer: &[PremultipliedRgbaColor], width: usize, height: usize) -> usize {
    (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let pixel = &buffer[y * width + x];
            pixel.red > 150 && pixel.green > 100 && pixel.green < 200 && pixel.blue < 100
        })
        .count()
}

fn header_pixels(buffer: &[PremultipliedRgbaColor], width: usize) -> usize {
    buffer[..width * 130]
        .iter()
        .filter(|pixel| pixel.alpha == 255 && pixel.red > 120 && pixel.green > 120)
        .count()
}

#[test]
fn hero_backdrop_and_launch_splash_render_only_in_launching_mode() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(SwPlatform {
        window: window.clone(),
    }))
    .unwrap();
    let (width, height) = (1280usize, 720usize);
    window.set_size(slint::PhysicalSize::new(width as u32, height as u32));

    let ui = MainWindow::new().unwrap();
    let model_tile = tile();
    let view = tile_view(&model_tile);
    let glow = hero_glow(&model_tile, &view);
    ui.set_hero_a(view.clone());
    ui.set_hero_b(view.clone());
    ui.set_hero_a_glow(glow.clone());
    ui.set_hero_b_glow(glow);
    ui.set_splash_data(view.clone());
    ui.set_tiles(std::rc::Rc::new(slint::VecModel::from(vec![view])).into());
    ui.show().unwrap();
    advance(400);

    let idle = draw(&window, width, height);
    let backdrop = &idle[150 * width + 300];
    assert!(
        backdrop.red != 14 || backdrop.green != 16 || backdrop.blue != 20,
        "hero backdrop is still #0E1014"
    );
    let bg_pixels = |buffer: &[PremultipliedRgbaColor]| {
        buffer
            .iter()
            .filter(|pixel| pixel.red == 14 && pixel.green == 16 && pixel.blue == 20)
            .count()
    };
    let idle_bg = bg_pixels(&idle);
    let idle_dots = accent_pixels(&idle, width, height);
    let idle_header = header_pixels(&idle, width);
    assert!(
        idle_header > 250,
        "hero backdrop hid the header ({idle_header} pixels)"
    );
    save_ppm(&idle, width, height, "/home/kiewn/scratch/t698-idle.ppm");

    ui.set_mode(1);
    advance(450);
    let launching = draw(&window, width, height);
    let launch_dots = accent_pixels(&launching, width, height);
    save_ppm(
        &launching,
        width,
        height,
        "/home/kiewn/scratch/t698-launching.ppm",
    );
    assert!(
        launch_dots > idle_dots && bg_pixels(&launching) > idle_bg,
        "splash did not cover the home screen ({launch_dots} vs {idle_dots} dots)"
    );

    ui.set_mode(0);
    advance(150);
    let returned = draw(&window, width, height);
    save_ppm(
        &returned,
        width,
        height,
        "/home/kiewn/scratch/t698-returned.ppm",
    );
    assert_eq!(
        accent_pixels(&returned, width, height),
        idle_dots,
        "splash stayed visible after leaving launching mode"
    );
    assert!(
        header_pixels(&returned, width) > 250,
        "header did not return after leaving launching mode"
    );
}
