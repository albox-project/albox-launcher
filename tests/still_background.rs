#![cfg(feature = "renderer-software")]
use albox_launcher::{MainWindow, TileView};
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, ModelRc, VecModel};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

const WIDTH: u32 = 1720;
const HEIGHT: u32 = 1440;

// Per thread, like Slint's platform and animation driver, so parallel tests
// cannot move each other's clock.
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

fn home() -> (Rc<MinimalSoftwareWindow>, MainWindow) {
    home_sized_after(0)
}

fn home_sized_after(delay: u64) -> (Rc<MinimalSoftwareWindow>, MainWindow) {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
    let ui = MainWindow::new().unwrap();
    let tiles: Vec<TileView> = (0..7)
        .map(|i| TileView {
            label: format!("App {i}").into(),
            ..Default::default()
        })
        .collect();
    let quick: Vec<i32> = (0..tiles.len().min(6)).map(|i| i as i32).collect();
    ui.set_quick_apps(ModelRc::new(VecModel::from(quick)));
    ui.set_tiles(ModelRc::new(VecModel::from(tiles)));
    advance(delay);
    window.set_size(slint::PhysicalSize::new(WIDTH, HEIGHT));
    ui.show().unwrap();
    advance(400);
    (window, ui)
}

fn blank() -> Vec<PremultipliedRgbaColor> {
    vec![PremultipliedRgbaColor::default(); (WIDTH * HEIGHT) as usize]
}

fn same(a: &[PremultipliedRgbaColor], b: &[PremultipliedRgbaColor]) -> bool {
    let bytes = |p: &PremultipliedRgbaColor| [p.red, p.green, p.blue, p.alpha];
    a.iter().map(bytes).eq(b.iter().map(bytes))
}

/// Right edge of the area the frame repainted, if a frame was due.
fn draw(window: &MinimalSoftwareWindow) -> Option<f32> {
    draw_into(window, &mut blank())
}

fn draw_into(window: &MinimalSoftwareWindow, pixels: &mut [PremultipliedRgbaColor]) -> Option<f32> {
    let mut right = None;
    window.draw_if_needed(|renderer| {
        let region = renderer.render(pixels, WIDTH as usize);
        right =
            Some(region.bounding_box_origin().x as f32 + region.bounding_box_size().width as f32);
    });
    right
}

#[test]
fn drawer_animation_leaves_the_still_background_clean() {
    let (window, ui) = home();
    draw(&window);
    ui.set_side_menu_open(true);
    // The drawer's pointer shield appears in this frame and counts as dirty.
    draw(&window);
    // The 66u edge shadow is part of the drawer.
    let limit = ui.get_canvas_x() + (480.0 + 66.0) * ui.get_u() + 1.0;
    let mut frames = 0;
    for elapsed in (40..=360).step_by(40) {
        advance(40);
        if let Some(right) = draw(&window) {
            frames += 1;
            assert!(
                right <= limit,
                "at {elapsed} ms the repaint reached {right}, drawer ends at {limit}"
            );
        }
    }
    assert!(frames >= 8, "the drawer only drew {frames} frames");
}

#[test]
fn hidden_grid_tile_takes_no_click() {
    let (window, ui) = home();
    let clicks = Rc::new(Cell::new(0));
    let seen = clicks.clone();
    ui.on_tile_clicked(move |_| seen.set(seen.get() + 1));
    let click = |ui: &MainWindow| {
        let position = LogicalPosition::new(
            ui.invoke_tile_x(6) + ui.get_tile_width() / 2.0,
            ui.get_grid_row1_y() + ui.get_grid_row_pitch() + 77.0 * ui.get_u(),
        );
        window.dispatch_event(WindowEvent::PointerMoved { position });
        window.dispatch_event(WindowEvent::PointerPressed {
            position,
            button: PointerEventButton::Left,
        });
        window.dispatch_event(WindowEvent::PointerReleased {
            position,
            button: PointerEventButton::Left,
        });
    };
    draw(&window);
    click(&ui);
    assert_eq!(clicks.get(), 0);
    ui.set_grid_view(true);
    advance(1);
    advance(400);
    draw(&window);
    click(&ui);
    assert_eq!(clicks.get(), 1);
}

#[test]
fn grid_layers_are_prepared_unseen_below_the_first_frame() {
    // A slow start: the window gets its size long after it was created.
    let (window, _ui) = home_sized_after(3000);
    let mut pixels = blank();
    draw_into(&window, &mut pixels).expect("no first frame");
    let first = pixels.clone();
    advance(500);
    assert_eq!(draw_into(&window, &mut pixels), None, "hidden too early");
    advance(600);
    let right = draw_into(&window, &mut pixels).expect("no moving copy was hidden");
    assert!(right > WIDTH as f32 / 2.0, "only drew up to {right}");
    assert!(same(&pixels, &first), "the moving copy shows through home");
    for _ in 0..5 {
        advance(1000);
        assert_eq!(draw_into(&window, &mut pixels), None, "home is not idle");
    }
}
