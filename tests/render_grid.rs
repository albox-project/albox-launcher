// Adapted from RustTV (damienmiheev/rusttv, commit 1247e22), licensed MIT.
// See THIRD_PARTY and LICENSE-MIT.
#![cfg(feature = "renderer-software")]

use albox_launcher::{tile_view, MainWindow, TileView};
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, ModelRc, VecModel};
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

const COLORS: [&str; 6] = [
    "#ff0000", "#00ff00", "#0000ff", "#ffff00", "#00ffff", "#ff00ff",
];

fn tiles() -> ModelRc<TileView> {
    let views: Vec<TileView> = COLORS
        .iter()
        .enumerate()
        .map(|(index, color)| {
            let mut view = tile_view(&albox_launcher::model::Tile {
                id: format!("tile-{index}"),
                label: format!("Tile {index}"),
                icon: "X".into(),
                color: (*color).into(),
                kind: albox_launcher::model::TileKind::App,
                action: albox_launcher::model::TileAction::Builtin,
                icon_path: None,
            });
            view.has_icon_image = false;
            view
        })
        .collect();
    Rc::new(VecModel::from(views)).into()
}

fn draw_step(
    window: &MinimalSoftwareWindow,
    width: usize,
    height: usize,
    step_ms: u64,
) -> Vec<PremultipliedRgbaColor> {
    slint::platform::update_timers_and_animations();
    MOCK_MILLIS.fetch_add(step_ms, Ordering::Relaxed);
    slint::platform::update_timers_and_animations();
    let mut buffer = vec![PremultipliedRgbaColor::default(); width * height];
    window.draw_if_needed(|renderer| {
        renderer.render(&mut buffer, width);
    });
    buffer
}

fn draw(
    window: &MinimalSoftwareWindow,
    width: usize,
    height: usize,
) -> Vec<PremultipliedRgbaColor> {
    draw_step(window, width, height, 400)
}

fn is_color(pixel: &PremultipliedRgbaColor, rgb: (u8, u8, u8)) -> bool {
    pixel.alpha == 255 && pixel.red == rgb.0 && pixel.green == rgb.1 && pixel.blue == rgb.2
}

fn tile_width(
    buffer: &[PremultipliedRgbaColor],
    width: usize,
    height: usize,
    row_y: usize,
    rgb: (u8, u8, u8),
) -> usize {
    let mut best = 0;
    for y in row_y.saturating_sub(20)..=(row_y + 20).min(height - 1) {
        let mut min = width;
        let mut max = 0;
        for x in 0..width {
            if is_color(&buffer[y * width + x], rgb) {
                min = min.min(x);
                max = max.max(x + 1);
            }
        }
        best = best.max(max.saturating_sub(min));
    }
    best
}

#[test]
fn renders_rusttv_grid_at_720p_and_1080p() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(SwPlatform {
        window: window.clone(),
    }))
    .unwrap();

    let ui = MainWindow::new().unwrap();
    ui.set_tiles(tiles());
    ui.show().unwrap();

    for (width, height) in [(1280usize, 720usize), (1920usize, 1080usize)] {
        window.set_size(slint::PhysicalSize::new(width as u32, height as u32));

        ui.set_focused_index(-1);
        ui.set_pressed(false);
        let resting = draw(&window, width, height);

        ui.set_focused_index(0);
        ui.set_pressed(false);
        ui.set_idle_phase(1);
        let focused = draw(&window, width, height);
        let focused_next_tick = draw_step(&window, width, height, 100);
        assert!(
            focused.iter().zip(&focused_next_tick).all(|(a, b)| {
                a.alpha == b.alpha && a.red == b.red && a.green == b.green && a.blue == b.blue
            }),
            "{width}x{height}: focused tile changed between animation ticks"
        );

        let u = ui.get_u() as f64;
        let gx = ui.get_grid_x() as f64;
        let dy = ui.get_bottom_dy() as f64;
        let interior_y = (805.0 * u + dy) as usize;
        for frame in [&focused, &focused_next_tick] {
            for x in (gx - 6.0 * u) as usize..=(gx + 256.0 * u) as usize {
                assert!(
                    is_color(&frame[interior_y * width + x], (255, 0, 0)),
                    "{width}x{height}: white stripe at x={x} in focused tile interior"
                );
            }
        }

        ui.set_pressed(true);
        assert!(ui.get_pressed(), "pressed property did not stick");
        let pressed = draw(&window, width, height);

        let row_y = (870.0 * u + dy) as usize;
        let ring = 8.0 * u;
        let rest_w = tile_width(&resting, width, height, row_y, (255, 0, 0));
        let focus_w = tile_width(&focused, width, height, row_y, (255, 0, 0)) as f64 + ring;
        let press_w = tile_width(&pressed, width, height, row_y, (255, 0, 0)) as f64 + ring;
        eprintln!("{width}x{height}: rest={rest_w} focus={focus_w} press={press_w}");

        assert!(
            (rest_w as f64 - 250.0 * u).abs() <= 4.0 * u + 2.0,
            "{width}x{height}: resting width {rest_w}, expected {}",
            250.0 * u
        );
        assert!(
            (focus_w / rest_w as f64 - 1.15).abs() < 0.03,
            "{width}x{height}: focus {focus_w} / rest {rest_w} is not 1.15x"
        );
        assert!(
            (press_w / rest_w as f64 - 1.075).abs() < 0.03,
            "{width}x{height}: press {press_w} / rest {rest_w} is not 1.075x"
        );
    }
}
