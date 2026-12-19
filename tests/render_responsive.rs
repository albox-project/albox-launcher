//! Responsive layout: one live window resized across the size matrix.
#![cfg(feature = "renderer-software")]

use albox_launcher::dispatcher::Update;
use albox_launcher::model::{Tile, TileAction, TileKind};
use albox_launcher::{hero_glow, tile_view, MainWindow};
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Key, Platform, WindowAdapter, WindowEvent};
use slint::ComponentHandle;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

#[allow(dead_code)]
mod bin_controller {
    include!("../src/main.rs");
}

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

fn settle_and_draw(
    window: &MinimalSoftwareWindow,
    w: usize,
    h: usize,
) -> Vec<PremultipliedRgbaColor> {
    slint::platform::update_timers_and_animations();
    MOCK_MILLIS.fetch_add(1000, Ordering::Relaxed);
    slint::platform::update_timers_and_animations();
    let mut buffer = vec![PremultipliedRgbaColor::default(); w * h];
    window.draw_if_needed(|renderer| {
        renderer.render(&mut buffer, w);
    });
    buffer
}

fn arrow(window: &MinimalSoftwareWindow, key: Key) {
    window.dispatch_event(WindowEvent::KeyPressed { text: key.into() });
}

fn tile(id: &str) -> Tile {
    Tile {
        id: id.into(),
        label: id.into(),
        icon: "T".into(),
        color: "#ff0000".into(),
        kind: TileKind::App,
        action: TileAction::Builtin,
        icon_path: None,
    }
}

/// Expected columns/unit, written independently of the Slint expressions.
fn expected(w: f32, h: f32) -> (i32, f32) {
    let columns = if w < 1280.0 { 3 } else { 6 };
    let canvas_w = if columns == 6 { 2000.0 } else { 1076.0 };
    (columns, (w / canvas_w).min(h / 1080.0))
}

fn assert_layout(ui: &MainWindow, w: usize, h: usize) {
    let label = format!("{w}x{h}");
    let (columns, u) = expected(w as f32, h as f32);
    assert_eq!(ui.get_columns(), columns, "{label}: columns");
    assert!(
        (ui.get_u() - u).abs() < 0.001,
        "{label}: u {} vs {u}",
        ui.get_u()
    );
    let (gx, span, dy) = (ui.get_grid_x(), ui.get_grid_span(), ui.get_bottom_dy());
    assert!(
        u > 0.0 && gx.is_finite() && span > 0.0,
        "{label}: degenerate geometry"
    );
    assert!(dy >= -0.001, "{label}: content taller than window ({dy})");
    // 1.6x launch zoom of the edge columns plus 40px blur must stay on screen.
    let grow = 250.0 * u * 0.3;
    let blur = (40.0 * u).min(40.0);
    assert!(gx - grow - blur >= -0.5, "{label}: left clip, gx={gx}");
    assert!(
        gx + span + grow + blur <= w as f32 + 0.5,
        "{label}: right clip"
    );
    // Shelf: zoomed tile, blur and y offset stay above the bottom edge.
    let bottom = 800.0 * u + dy + 141.0 * u * 1.3 + blur + 20.0 * u;
    assert!(
        bottom <= h as f32 + 0.5,
        "{label}: shelf clipped, bottom={bottom}"
    );
    // Menu stays inside the window for the longest (4 item) menu.
    for focus in [0, columns - 1] {
        ui.set_focused_index(focus);
        let (mx, my) = (ui.get_menu_x(), ui.get_menu_y());
        assert!(
            mx >= 0.0 && mx + 250.0 * u <= w as f32,
            "{label}: menu x clipped at {focus}"
        );
        assert!(
            my >= 0.0 && my + 224.0 * u <= h as f32,
            "{label}: menu y clipped at {focus}"
        );
    }
    ui.set_focused_index(0);
}

#[test]
fn layout_follows_window_size_and_navigation_tracks_columns() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(SwPlatform {
        window: window.clone(),
    }))
    .unwrap();
    let root = std::env::temp_dir().join(format!("albox-responsive-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let builtins: Vec<Tile> = (0..14).map(|i| tile(&format!("t{i:02}"))).collect();
    let ui = MainWindow::new().unwrap();
    let hero = tile_view(&builtins[0]);
    let glow = hero_glow(&builtins[0], &hero);
    ui.set_hero_a(hero.clone());
    ui.set_hero_b(hero.clone());
    ui.set_hero_a_glow(glow.clone());
    ui.set_hero_b_glow(glow);
    ui.set_splash_data(hero);
    ui.show().unwrap();
    let (tx, _rx) = std::sync::mpsc::sync_channel(16);
    let handles = bin_controller::wire_window(&ui, tx);
    handles.apply(
        &ui,
        Update::Snapshot {
            tiles: builtins,
            running: HashSet::new(),
        },
    );
    assert_eq!(handles.tiles.borrow().len(), 14);

    // Move focus to index 7 at 1920x1080 (six columns: row 1, column 1).
    window.set_size(slint::PhysicalSize::new(1920, 1080));
    assert_layout(&ui, 1920, 1080);
    arrow(&window, Key::RightArrow);
    arrow(&window, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 7, "six columns: Down adds 6");

    for (w, h) in [
        (1720usize, 1440usize),
        (900, 720),
        (3840, 2160),
        (1280, 720),
        (1920, 1080),
    ] {
        window.set_size(slint::PhysicalSize::new(w as u32, h as u32));
        let buffer = settle_and_draw(&window, w, h);
        assert_eq!(
            ui.get_focused_index(),
            7,
            "{w}x{h}: resize keeps the focused index"
        );
        assert_layout(&ui, w, h);
        // The focused tile (row 1) is scrolled onto the top row and painted.
        let u = ui.get_u();
        let col = 7 % ui.get_columns();
        let x = (ui.get_grid_x() + (col as f32 * 298.0 + 125.0) * u) as usize;
        let y = (90.0 * u + 30.0 * u) as usize;
        let p = buffer[y * w + x];
        assert!(
            p.alpha == 255 && p.red > 200 && p.green < 60,
            "{w}x{h}: focused tile not drawn at ({x},{y})"
        );
        // Navigation uses the live column count.
        let columns = ui.get_columns();
        arrow(&window, Key::UpArrow);
        assert_eq!(
            ui.get_focused_index(),
            7 - columns,
            "{w}x{h}: Up moves one drawn row"
        );
        arrow(&window, Key::DownArrow);
        assert_eq!(ui.get_focused_index(), 7, "{w}x{h}: Down returns");
    }
    let _ = std::fs::remove_dir_all(&root);
    println!("RESPONSIVE_LAYOUT_OK 1280x720 1920x1080 1720x1440 3840x2160 900x720");
}
