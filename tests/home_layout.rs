#![cfg(feature = "renderer-software")]
use albox_launcher::dispatcher::{Command, Operation, Update};
use albox_launcher::model::catalog_tiles;
use albox_launcher::MainWindow;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::ComponentHandle;
use slint::LogicalPosition;
use slint::Model;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::time::Duration;

#[allow(dead_code)]
mod controller {
    include!("../src/main.rs");
}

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
fn median3(
    pixels: &[slint::platform::software_renderer::PremultipliedRgbaColor],
    width: usize,
    height: usize,
    x: f32,
    y: f32,
) -> (u8, u8, u8) {
    let cx = x.round() as isize;
    let cy = y.round() as isize;
    let mut rs = Vec::with_capacity(9);
    let mut gs = Vec::with_capacity(9);
    let mut bs = Vec::with_capacity(9);
    for dy in -1..=1 {
        for dx in -1..=1 {
            let sx = (cx + dx).clamp(0, width as isize - 1) as usize;
            let sy = (cy + dy).clamp(0, height as isize - 1) as usize;
            let p = pixels[sy * width + sx];
            rs.push(p.red);
            gs.push(p.green);
            bs.push(p.blue);
        }
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    (rs[4], gs[4], bs[4])
}
fn column_median(
    pixels: &[slint::platform::software_renderer::PremultipliedRgbaColor],
    width: usize,
    x: usize,
    y_start: usize,
    y_end: usize,
) -> (u8, u8, u8) {
    let mut rs = Vec::with_capacity(y_end - y_start);
    let mut gs = Vec::with_capacity(y_end - y_start);
    let mut bs = Vec::with_capacity(y_end - y_start);
    for y in y_start..y_end {
        let p = pixels[y * width + x];
        rs.push(p.red);
        gs.push(p.green);
        bs.push(p.blue);
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    let mid = rs.len() / 2;
    (rs[mid], gs[mid], bs[mid])
}
fn lum(rgb: (u8, u8, u8)) -> u32 {
    (2126 * rgb.0 as u32 + 7152 * rgb.1 as u32 + 722 * rgb.2 as u32) / 10000
}
fn near(actual: (u8, u8, u8), expected: (u8, u8, u8)) -> bool {
    actual.0.abs_diff(expected.0) <= 12
        && actual.1.abs_diff(expected.1) <= 12
        && actual.2.abs_diff(expected.2) <= 12
}
fn count_lum(
    pixels: &[slint::platform::software_renderer::PremultipliedRgbaColor],
    width: usize,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    pred: impl Fn(u32) -> bool,
) -> usize {
    let mut count = 0;
    for y in y0.round() as usize..y1.round() as usize {
        for x in x0.round() as usize..x1.round() as usize {
            let rgb = sample(pixels, width, x as f32, y as f32);
            if pred(lum(rgb)) {
                count += 1;
            }
        }
    }
    count
}
fn valid_clock_format(text: &str) -> bool {
    let Some((h, m)) = text.split_once(':') else {
        return false;
    };
    if m.len() != 2 || h.is_empty() || h.len() > 2 {
        return false;
    }
    matches!(
        (h.parse::<u32>(), m.parse::<u32>()),
        (Ok(0..=23), Ok(0..=59))
    )
}
fn assert_clock_matches_window(actual: &str, before: &str, after: &str) {
    assert!(
        valid_clock_format(actual),
        "invalid clock format: {actual:?}"
    );
    assert!(
        actual == before || actual == after,
        "clock {actual:?} did not match bracketed local time [{before:?}, {after:?}]"
    );
}
fn inside(x: f32, y: f32, width: f32, height: f32, cx: f32, cy: f32, u: f32) {
    assert!(
        x >= cx
            && y >= cy
            && x + width <= cx + 1920.0 * u + 0.1
            && y + height <= cy + 1080.0 * u + 0.1
    );
}

fn assert_clock_refresh_wiring(ui: &MainWindow, before_wire: &str) {
    let initial = ui.get_clock_text();
    let after = controller::local_time_text();
    assert_clock_matches_window(initial.as_str(), before_wire, &after);

    ui.set_clock_text("99:99".into());
    FAKE_TIME_MS.store(29_999, Ordering::SeqCst);
    slint::platform::update_timers_and_animations();
    assert_eq!(ui.get_clock_text().as_str(), "99:99");

    let before = controller::local_time_text();
    FAKE_TIME_MS.store(30_000, Ordering::SeqCst);
    slint::platform::update_timers_and_animations();
    let updated = ui.get_clock_text();
    let after = controller::local_time_text();
    assert_clock_matches_window(updated.as_str(), &before, &after);

    ui.set_clock_text("88:88".into());
    FAKE_TIME_MS.store(59_999, Ordering::SeqCst);
    slint::platform::update_timers_and_animations();
    assert_eq!(ui.get_clock_text().as_str(), "88:88");

    let before = controller::local_time_text();
    FAKE_TIME_MS.store(60_000, Ordering::SeqCst);
    slint::platform::update_timers_and_animations();
    let updated = ui.get_clock_text();
    let after = controller::local_time_text();
    assert_clock_matches_window(updated.as_str(), &before, &after);
}

fn assert_figma_parity_fixture(
    window: &MinimalSoftwareWindow,
    ui: &MainWindow,
    handles: &controller::LauncherHandles,
) {
    let tiles = catalog_tiles(&serde_json::json!([
        {"id":"com.albox.app.a","name":"App A"},
        {"id":"com.albox.app.b","name":"App B"},
        {"id":"com.albox.app.c","name":"App C"},
        {"id":"com.albox.app.d","name":"App D"},
        {"id":"com.albox.app.e","name":"App E"}
    ]))
    .unwrap();
    ui.set_clock_text("9:41".into());
    handles.apply(
        ui,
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

        // Complete Figma home bounds within ±1.0 * u.
        let rect_checks = [
            ("hamburger-x", ui.get_hamburger_x(), cx + 46.0 * u),
            ("hamburger-y", ui.get_hamburger_y(), cy + 43.0 * u),
            ("hamburger-width", ui.get_hamburger_width(), 60.0 * u),
            ("hamburger-height", ui.get_hamburger_height(), 60.0 * u),
            ("status-x", ui.get_status_x(), cx + 1607.0 * u),
            ("status-y", ui.get_status_y(), cy + 43.0 * u),
            ("status-width", ui.get_status_width(), 267.0 * u),
            ("status-height", ui.get_status_height(), 60.0 * u),
            ("row-x", ui.get_row_x(), cx + 46.0 * u),
            ("row-y", ui.get_row_y(), cy + 835.0 * u),
            ("row-width", ui.get_row_width(), 1828.0 * u),
            ("row-height", ui.get_row_height(), 191.0 * u),
            ("tile-width", ui.get_tile_width(), 340.0 * u),
            ("tile-pitch", ui.get_tile_pitch(), 372.0 * u),
            ("card-x", ui.get_card_x(), cx + 46.0 * u),
            ("card1-y", ui.get_card1_y(), cy + 173.0 * u),
            ("card-y", ui.get_card_y(), cy + 161.0 * u),
            ("card-pitch", ui.get_card_pitch(), 639.0 * u),
            ("card-width", ui.get_card_width(), 550.0 * u),
            ("card-height", ui.get_card_height(), 550.0 * u),
        ];
        for (name, actual, expected) in rect_checks {
            assert!(
                (actual - expected).abs() <= 1.0 * u,
                "{w}x{h}: {name} mismatch: {actual} vs {expected}"
            );
        }
        for (x, y, ww, hh) in [
            (
                ui.get_hamburger_x(),
                ui.get_hamburger_y(),
                ui.get_hamburger_width(),
                ui.get_hamburger_height(),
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
                ui.get_card_x(),
                ui.get_card1_y(),
                ui.get_card_width(),
                ui.get_card_height(),
            ),
            (
                ui.get_card_x() + ui.get_card_pitch(),
                ui.get_card_y(),
                ui.get_card_width(),
                ui.get_card_height(),
            ),
            (
                ui.get_card_x() + 2.0 * ui.get_card_pitch(),
                ui.get_card_y(),
                ui.get_card_width(),
                ui.get_card_height(),
            ),
        ] {
            inside(x, y, ww, hh, cx, cy, u);
        }
        assert!(ui.get_card_y() + ui.get_card_height() < ui.get_row_y());
        assert!(ui.get_hamburger_x() + ui.get_hamburger_width() < ui.get_status_x());

        let mut pixels = vec![
            slint::platform::software_renderer::PremultipliedRgbaColor::default();
            w as usize * h as usize
        ];
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, w as usize);
        });
        let (wu, hu) = (w as usize, h as usize);

        // Independent 3x3 median RGB probes derived strictly from Figma canvas coords.
        let rgb_probes = [
            ("sky", 960.0, 120.0, (127, 135, 156)),
            ("pebbles", 960.0, 1055.0, (62, 68, 68)),
            ("widget1 top-uncovered", 186.0, 165.0, (94, 103, 117)),
            ("widget1 top-covered", 186.0, 180.0, (135, 139, 146)),
            ("widget1 fill", 186.0, 260.0, (155, 148, 143)),
            ("widget1 bottom", 321.0, 700.0, (95, 114, 121)),
            ("widget2 fill", 830.0, 260.0, (171, 174, 174)),
            ("widget3 fill", 1440.0, 350.0, (114, 106, 102)),
            ("widget3 bottom", 1599.0, 700.0, (100, 108, 99)),
            ("status corner", 1615.0, 50.0, (204, 197, 186)),
            ("below tile 1", 588.0, 1034.0, (65, 77, 79)),
            ("right of tile 4", 1882.0, 930.0, (14, 56, 45)),
        ];
        for (name, px, py, expected) in rgb_probes {
            let actual = median3(&pixels, wu, hu, cx + px * u, cy + py * u);
            if w == 1720 && matches!(name, "below tile 1" | "right of tile 4") {
                // Non-integer 1720x1440 wallpaper downscaling widens textured edge drift; compare within ±24 and reject adjacent tile fill.
                assert!(
                    actual.0.abs_diff(expected.0) <= 24
                        && actual.1.abs_diff(expected.1) <= 24
                        && actual.2.abs_diff(expected.2) <= 24,
                    "{w}x{h}: {name} mismatch at ({px},{py}): {actual:?} vs {expected:?} (±24)"
                );
                let adjacent_tile = if name == "below tile 1" {
                    (232, 143, 127)
                } else {
                    (150, 150, 150)
                };
                assert!(
                    !near(actual, adjacent_tile),
                    "{w}x{h}: {name} covered by tile at ({px},{py}): {actual:?}"
                );
            } else {
                assert!(
                    near(actual, expected),
                    "{w}x{h}: {name} mismatch at ({px},{py}): {actual:?} vs {expected:?}"
                );
            }
        }

        let tile_expected = [
            (127, 187, 232),
            (232, 143, 127),
            (192, 125, 214),
            (233, 100, 100),
            (150, 150, 150),
        ];
        for (i, expected) in tile_expected.iter().enumerate() {
            let base_x = 46.0 + i as f32 * 372.0;
            let tl = median3(&pixels, wu, hu, cx + (base_x + 30.0) * u, cy + 865.0 * u);
            assert!(
                near(tl, *expected),
                "{w}x{h}: tile {i} top-left fill mismatch: {tl:?} vs {expected:?}"
            );
            let br = median3(&pixels, wu, hu, cx + (base_x + 310.0) * u, cy + 1010.0 * u);
            assert!(
                near(br, *expected),
                "{w}x{h}: tile {i} bottom-right fill mismatch: {br:?} vs {expected:?}"
            );
        }

        // Focus ring on tile 0: white stroke at (216, 824), non-white inset gap at (216, 831).
        let ring = sample(&pixels, wu, cx + 216.0 * u, cy + 824.0 * u);
        assert!(
            near(ring, (255, 255, 255)),
            "{w}x{h}: focus ring stroke mismatch: {ring:?}"
        );
        let gap = sample(&pixels, wu, cx + 216.0 * u, cy + 831.0 * u);
        assert!(
            lum(gap) < 120,
            "{w}x{h}: focus ring gap should be non-white, got {gap:?} (lum {})",
            lum(gap)
        );

        // Status divider: 1-column vertical median over y in [55, 90) across dx in -1..=1.
        let y0 = (cy + 55.0 * u).round() as usize;
        let y1 = (cy + 90.0 * u).round() as usize;
        let div_x = (cx + 1740.0 * u).round() as isize;
        let divider_ok = (-1..=1).any(|dx| {
            let x = (div_x + dx).clamp(0, wu as isize - 1) as usize;
            let med = column_median(&pixels, wu, x, y0, y1);
            near(med, (95, 94, 92)) && lum(med) < 110
        });
        assert!(
            divider_ok,
            "{w}x{h}: status divider vertical median mismatch"
        );
        for flank_dx in [-4_isize, 4_isize] {
            let fx = (div_x + flank_dx).clamp(0, wu as isize - 1) as usize;
            let med = column_median(&pixels, wu, fx, y0, y1);
            assert!(
                lum(med) > 150,
                "{w}x{h}: status divider flank dx={flank_dx} too dark: {med:?} (lum {})",
                lum(med)
            );
        }

        // Foreground polarity pixel counts (BT.709 integer lum, scaled by u * u).
        let scale = u * u;
        let app_header = count_lum(
            &pixels,
            wu,
            cx + 46.0 * u,
            cy + 755.0 * u,
            cx + 260.0 * u,
            cy + 810.0 * u,
            |l| l > 180,
        );
        let app_min = (150.0 * scale) as usize;
        assert!(
            app_header >= app_min,
            "{w}x{h}: Application header light pixels {app_header} < {app_min}"
        );
        for (idx, (x0, y0, x1, y1)) in [
            (220.0, 415.0, 422.0, 481.0),
            (859.0, 403.0, 1061.0, 469.0),
            (1498.0, 403.0, 1700.0, 469.0),
        ]
        .iter()
        .enumerate()
        {
            let cnt = count_lum(
                &pixels,
                wu,
                cx + x0 * u,
                cy + y0 * u,
                cx + x1 * u,
                cy + y1 * u,
                |l| l < 80,
            );
            let min = (150.0 * scale) as usize;
            assert!(
                cnt >= min,
                "{w}x{h}: Widget {} title dark pixels {cnt} < {min}",
                idx + 1
            );
        }
        for i in 0..5 {
            let bx = 46.0 + i as f32 * 372.0;
            let cnt = count_lum(
                &pixels,
                wu,
                cx + (bx + 90.0) * u,
                cy + 900.0 * u,
                cx + (bx + 250.0) * u,
                cy + 960.0 * u,
                |l| l < 80,
            );
            let min = (80.0 * scale) as usize;
            assert!(
                cnt >= min,
                "{w}x{h}: tile {i} label dark pixels {cnt} < {min}"
            );
        }
        for (name, x0, y0, x1, y1, base_min) in [
            ("hamburger bars", 58.0, 58.0, 94.0, 88.0, 120.0),
            ("status BT", 1628.0, 56.0, 1652.0, 90.0, 80.0),
            ("status Wi-Fi", 1672.0, 56.0, 1716.0, 90.0, 100.0),
            ("status clock", 1760.0, 56.0, 1855.0, 90.0, 100.0),
        ] {
            let cnt = count_lum(
                &pixels,
                wu,
                cx + x0 * u,
                cy + y0 * u,
                cx + x1 * u,
                cy + y1 * u,
                |l| l < 80,
            );
            let min = (base_min * scale) as usize;
            assert!(cnt >= min, "{w}x{h}: {name} dark pixels {cnt} < {min}");
        }
    }
    assert_eq!(ui.get_clock_text().as_str(), "9:41");

    // Toast non-overlap check at 1920x1080 without advancing FAKE_TIME_MS.
    window.set_size(slint::PhysicalSize::new(1920, 1080));
    ui.set_toast("Status toast".into());
    let mut toast_pixels =
        vec![slint::platform::software_renderer::PremultipliedRgbaColor::default(); 1920 * 1080];
    window.draw_if_needed(|renderer| {
        renderer.render(&mut toast_pixels, 1920);
    });
    let mut base_pixels =
        vec![slint::platform::software_renderer::PremultipliedRgbaColor::default(); 1920 * 1080];
    ui.set_toast("".into());
    window.draw_if_needed(|renderer| {
        renderer.render(&mut base_pixels, 1920);
    });
    for y in 835..1026 {
        for x in 0..1920 {
            let a = toast_pixels[y * 1920 + x];
            let b = base_pixels[y * 1920 + x];
            assert_eq!(
                (a.red, a.green, a.blue, a.alpha),
                (b.red, b.green, b.blue, b.alpha),
                "toast overlapped tile row at ({x},{y})"
            );
        }
    }
}

fn near8(actual: (u8, u8, u8), expected: (u8, u8, u8)) -> bool {
    actual.0.abs_diff(expected.0) <= 8
        && actual.1.abs_diff(expected.1) <= 8
        && actual.2.abs_diff(expected.2) <= 8
}
fn scroll(w: &MinimalSoftwareWindow, x: f32, y: f32, delta_y: f32) {
    let position = LogicalPosition::new(x, y);
    w.dispatch_event(WindowEvent::PointerScrolled {
        position,
        delta_x: 0.0,
        delta_y,
    });
}
fn assert_side_menu_drawer(window: &MinimalSoftwareWindow, ui: &MainWindow) {
    // Anchor check at non-16:9 1720x1440.
    window.set_size(slint::PhysicalSize::new(1720, 1440));
    let u = (1720.0_f32 / 1920.0).min(1440.0_f32 / 1080.0);
    let (cx, cy) = ((1720.0 - 1920.0 * u) / 2.0, (1440.0 - 1080.0 * u) / 2.0);
    assert!((ui.get_menu_x() - cx).abs() <= 1.0 * u);
    assert!((ui.get_menu_y() - cy).abs() <= 1.0 * u);
    assert!((ui.get_menu_width() - 520.0 * u).abs() <= 1.0 * u);
    assert!((ui.get_menu_height() - 1080.0 * u).abs() <= 1.0 * u);

    // Visual checks at 1920x1080.
    window.set_size(slint::PhysicalSize::new(1920, 1080));
    ui.set_side_menu_open(true);
    ui.set_menu_selected(0);
    let mut pixels =
        vec![slint::platform::software_renderer::PremultipliedRgbaColor::default(); 1920 * 1080];
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, 1920);
    });
    for (name, px, py, expected) in [
        ("drawer fill", 260.0, 600.0, (22, 30, 43)),
        ("active row fill", 260.0, 197.0, (34, 69, 89)),
        ("active accent bar", 59.0, 197.0, (141, 219, 243)),
        ("close button fill", 435.0, 72.0, (38, 54, 74)),
    ] {
        let actual = sample(&pixels, 1920, px, py);
        assert!(
            near8(actual, expected),
            "side menu {name} mismatch at ({px},{py}): {actual:?} vs {expected:?} (±8)"
        );
    }
    let border = sample(&pixels, 1920, 260.0, 163.0);
    assert!(
        near8(border, (117, 195, 226)),
        "side menu active border mismatch: {border:?} vs (117, 195, 226) (±8)"
    );
    let divider = sample(&pixels, 1920, 260.0, 144.0);
    assert!(
        near8(divider, (55, 72, 90)),
        "side menu divider mismatch: {divider:?} vs (55, 72, 90) (±8)"
    );
    for (name, x0, y0, x1, y1, min_px) in [
        ("header", 40.0, 40.0, 250.0, 135.0, 200),
        ("items", 70.0, 175.0, 260.0, 445.0, 250),
        ("footer", 40.0, 1015.0, 300.0, 1045.0, 50),
    ] {
        let cnt = count_lum(&pixels, 1920, x0, y0, x1, y1, |l| l > 120);
        assert!(
            cnt >= min_px,
            "side menu {name} light pixels {cnt} < {min_px}"
        );
    }

    // Active accent bar follows DownArrow.
    key(window, Key::DownArrow);
    assert_eq!(ui.get_menu_selected(), 1);
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, 1920);
    });
    let moved_bar = sample(&pixels, 1920, 59.0, 274.0);
    assert!(
        near8(moved_bar, (141, 219, 243)),
        "accent bar did not move to row 1: {moved_bar:?}"
    );
    let old_bar = sample(&pixels, 1920, 59.0, 197.0);
    assert!(
        near8(old_bar, (22, 30, 43)),
        "accent bar remained on row 0: {old_bar:?}"
    );
    key(window, Key::UpArrow);
    assert_eq!(ui.get_menu_selected(), 0);
    ui.set_side_menu_open(false);
}
fn assert_production_catalog_flow(
    window: &MinimalSoftwareWindow,
    ui: &MainWindow,
    handles: &controller::LauncherHandles,
    rx: &Receiver<Command>,
) {
    // Containment check for side menu (full drawer is Sibling 3).
    window.set_size(slint::PhysicalSize::new(1920, 1080));
    inside(
        ui.get_menu_x(),
        ui.get_menu_y(),
        ui.get_menu_width(),
        ui.get_menu_height(),
        0.0,
        0.0,
        1.0,
    );

    // Empty snapshot renders cleanly.
    let press_repeat = |k: Key| {
        window.dispatch_event(WindowEvent::KeyPressRepeated { text: k.into() });
    };
    let advance_ms = |delta: u64| {
        FAKE_TIME_MS.fetch_add(delta, Ordering::SeqCst);
        slint::platform::update_timers_and_animations();
    };
    handles.apply(
        ui,
        Update::Snapshot {
            tiles: vec![],
            running: HashSet::new(),
        },
    );
    assert_eq!(ui.get_tiles().row_count(), 0);
    let mut pixels =
        vec![slint::platform::software_renderer::PremultipliedRgbaColor::default(); 1920 * 1080];
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, 1920);
    });

    // Empty catalog: Up focuses hamburger, Return opens drawer, Key::Menu closes, Down clears.
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    key(window, Key::Return);
    release(window, Key::Return);
    assert!(ui.get_side_menu_open());
    assert_eq!(ui.get_menu_selected(), 0);
    assert!(rx.try_recv().is_err());
    key(window, Key::Menu);
    release(window, Key::Menu);
    assert!(!ui.get_side_menu_open());
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert!(!ui.get_hamburger_focused());

    // 5-entry catalog with ID order reversed from name order.
    let tiles = catalog_tiles(&serde_json::json!([
        {"id":"com.albox.app.e","name":"Alpha"},
        {"id":"com.albox.app.d","name":"Bravo"},
        {"id":"com.albox.app.c","name":"Charlie"},
        {"id":"com.albox.app.b","name":"Delta"},
        {"id":"com.albox.app.a","name":"Echo"}
    ]))
    .unwrap();
    let expected_labels = ["Echo", "Delta", "Charlie", "Bravo", "Alpha"];
    assert_eq!(
        tiles.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(),
        expected_labels
    );
    handles.apply(
        ui,
        Update::Snapshot {
            tiles,
            running: HashSet::new(),
        },
    );
    assert_eq!(ui.get_tiles().row_count(), 5);
    assert_eq!(ui.get_focused_index(), 0);

    // Arrow focus move -> index 1 -> Return launches com.albox.app.b.
    key(window, Key::RightArrow);
    assert_eq!(ui.get_focused_index(), 1);
    key(window, Key::Return);
    release(window, Key::Return);
    let cmd = rx.try_recv().unwrap();
    assert_eq!(cmd.op, Operation::Launch);
    assert_eq!(cmd.id, "com.albox.app.b");

    // Context menu items: Start, Activate, Stop, Status.
    ui.invoke_tile_context_menu(1);
    let items: Vec<String> = (0..ui.get_menu_items().row_count())
        .map(|i| ui.get_menu_items().row_data(i).unwrap().to_string())
        .collect();
    assert_eq!(items, ["Start", "Activate", "Stop", "Status"]);
    key(window, Key::Escape);
    release(window, Key::Escape);
    assert_eq!(ui.get_menu_items().row_count(), 0);

    // 5-tile catalog (focused index 1): Up focuses hamburger, render focus ring check.
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    assert_eq!(ui.get_focused_index(), 1);
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, 1920);
    });
    let ring_px = sample(&pixels, 1920, 76.0, 33.0);
    let gap_px = sample(&pixels, 1920, 76.0, 40.0);
    let tile1_ring_px = sample(&pixels, 1920, 588.0, 824.0);
    assert!(
        near8(ring_px, (255, 255, 255)),
        "hamburger focus ring pixel not white: {ring_px:?}"
    );
    assert!(
        !near8(gap_px, (255, 255, 255)),
        "hamburger focus gap pixel should not be white: {gap_px:?}"
    );
    assert!(
        !near8(tile1_ring_px, (255, 255, 255)),
        "tile 1 ring pixel should not be white while hamburger is focused: {tile1_ring_px:?}"
    );

    // While hamburger focused: Left/Right/Up are no-ops; Down clears focus preserving index 1.
    for dir in [Key::LeftArrow, Key::RightArrow, Key::UpArrow] {
        key(window, dir);
        release(window, dir);
        assert!(ui.get_hamburger_focused());
        assert_eq!(ui.get_focused_index(), 1);
    }
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert!(!ui.get_hamburger_focused());
    assert_eq!(ui.get_focused_index(), 1);

    // Up from tile 1 -> Return press opens drawer, repeat & release keep it open, Key::Menu closes, Escape clears.
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    key(window, Key::Return);
    assert!(ui.get_side_menu_open());
    assert_eq!(ui.get_menu_selected(), 0);
    assert!(rx.try_recv().is_err());
    press_repeat(Key::Return);
    assert!(ui.get_side_menu_open());
    assert!(rx.try_recv().is_err());
    release(window, Key::Return);
    assert!(ui.get_side_menu_open());
    key(window, Key::Menu);
    release(window, Key::Menu);
    assert!(!ui.get_side_menu_open());
    assert!(ui.get_hamburger_focused());
    key(window, Key::Escape);
    release(window, Key::Escape);
    assert!(!ui.get_hamburger_focused());

    // Key::Menu clears a populated context menu and resets nonzero menu_selected.
    ui.invoke_tile_context_menu(1);
    assert_eq!(ui.get_menu_items().row_count(), 4);
    ui.set_menu_selected(2);
    key(window, Key::Menu);
    assert!(ui.get_side_menu_open());
    assert_eq!(ui.get_menu_selected(), 0);
    assert_eq!(ui.get_menu_items().row_count(), 0);
    press_repeat(Key::Menu);
    assert!(ui.get_side_menu_open());
    release(window, Key::Menu);
    assert!(ui.get_side_menu_open());
    key(window, Key::Menu);
    assert!(!ui.get_side_menu_open());
    press_repeat(Key::Menu);
    assert!(!ui.get_side_menu_open());
    release(window, Key::Menu);
    assert!(!ui.get_side_menu_open());

    // Isolated Key::Return repeat with no prior owner must be ignored in all four states.
    // (a) Side menu open: repeat must not activate/close drawer.
    key(window, Key::Menu);
    release(window, Key::Menu);
    assert!(ui.get_side_menu_open());
    press_repeat(Key::Return);
    assert!(ui.get_side_menu_open());
    assert!(rx.try_recv().is_err());
    release(window, Key::Return);
    key(window, Key::Menu);
    release(window, Key::Menu);
    assert!(!ui.get_side_menu_open());

    // (b) Context menu open: repeat must not invoke/close menu.
    ui.invoke_tile_context_menu(1);
    assert_eq!(ui.get_menu_items().row_count(), 4);
    press_repeat(Key::Return);
    assert_eq!(ui.get_menu_items().row_count(), 4);
    assert!(rx.try_recv().is_err());
    release(window, Key::Return);
    key(window, Key::Escape);
    release(window, Key::Escape);
    assert_eq!(ui.get_menu_items().row_count(), 0);

    // (c) Hamburger focused: repeat must not open drawer.
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    press_repeat(Key::Return);
    assert!(!ui.get_side_menu_open());
    assert!(rx.try_recv().is_err());
    release(window, Key::Return);
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert!(!ui.get_hamburger_focused());

    // (d) Tile focused: repeat must not start hold or launch on release.
    press_repeat(Key::Return);
    assert!(!ui.get_pressed());
    advance_ms(controller::HOLD_MS + 50);
    assert_eq!(ui.get_menu_items().row_count(), 0);
    release(window, Key::Return);
    assert!(rx.try_recv().is_err());

    // Real hamburger click opens side menu; tile click on populated tile 4 must not leak.
    click(
        window,
        ui.get_hamburger_x() + 30.0,
        ui.get_hamburger_y() + 30.0,
    );
    assert!(ui.get_side_menu_open());
    click(
        window,
        ui.get_row_x() + ui.get_row_width() - 40.0,
        ui.get_row_y() + 50.0,
    );
    assert!(
        rx.try_recv().is_err(),
        "tile click leaked through side menu"
    );
    // Close button (×) at canvas (430..476, 64..110) closes side menu.
    click(window, 453.0, 87.0);
    assert!(!ui.get_side_menu_open());

    // Real hamburger click cancels in-flight tile Return hold (deadline while down).
    key(window, Key::Return);
    advance_ms(200);
    click(
        window,
        ui.get_hamburger_x() + 30.0,
        ui.get_hamburger_y() + 30.0,
    );
    assert!(ui.get_side_menu_open());
    press_repeat(Key::Return);
    assert!(ui.get_side_menu_open());
    assert!(rx.try_recv().is_err());
    advance_ms(controller::HOLD_MS);
    assert_eq!(ui.get_menu_items().row_count(), 0);
    click(window, 453.0, 87.0);
    assert!(!ui.get_side_menu_open());
    assert_eq!(ui.get_menu_items().row_count(), 0);
    assert!(rx.try_recv().is_err());
    release(window, Key::Return);
    assert!(rx.try_recv().is_err());
    assert_eq!(ui.get_menu_items().row_count(), 0);

    // Real hamburger click cancels in-flight tile Return hold (release before deadline).
    key(window, Key::Return);
    advance_ms(200);
    click(
        window,
        ui.get_hamburger_x() + 30.0,
        ui.get_hamburger_y() + 30.0,
    );
    assert!(ui.get_side_menu_open());
    click(window, 453.0, 87.0);
    assert!(!ui.get_side_menu_open());
    release(window, Key::Return);
    assert!(rx.try_recv().is_err());
    advance_ms(controller::HOLD_MS);
    assert_eq!(ui.get_menu_items().row_count(), 0);
    assert!(rx.try_recv().is_err());

    // Normal short press launches on release and does not open menu after HOLD_MS.
    key(window, Key::Return);
    advance_ms(200);
    assert_eq!(ui.get_menu_items().row_count(), 0);
    release(window, Key::Return);
    let cmd = rx.try_recv().unwrap();
    assert_eq!(cmd.op, Operation::Launch);
    advance_ms(controller::HOLD_MS);
    assert_eq!(ui.get_menu_items().row_count(), 0);

    // Normal long press opens 4-item context menu; repeat/release do not launch.
    key(window, Key::Return);
    advance_ms(controller::HOLD_MS + 50);
    assert_eq!(ui.get_menu_items().row_count(), 4);
    press_repeat(Key::Return);
    assert_eq!(ui.get_menu_items().row_count(), 4);
    assert!(rx.try_recv().is_err());
    release(window, Key::Return);
    assert!(rx.try_recv().is_err());
    key(window, Key::Escape);
    release(window, Key::Escape);
    assert_eq!(ui.get_menu_items().row_count(), 0);

    // Interrupt matrix: Up, Up->Down, Key::Menu, Update::Snapshot, Escape.
    for kind in ["up", "up_down", "menu", "snapshot", "escape"] {
        // (a) Deadline while Return stays down.
        key(window, Key::Return);
        advance_ms(200);
        match kind {
            "up" => {
                key(window, Key::UpArrow);
                release(window, Key::UpArrow);
            }
            "up_down" => {
                key(window, Key::UpArrow);
                release(window, Key::UpArrow);
                key(window, Key::DownArrow);
                release(window, Key::DownArrow);
            }
            "menu" => {
                key(window, Key::Menu);
                release(window, Key::Menu);
                assert!(ui.get_side_menu_open());
                press_repeat(Key::Return);
                assert!(ui.get_side_menu_open());
            }
            "snapshot" => {
                handles.apply(
                    ui,
                    Update::Snapshot {
                        tiles: catalog_tiles(&serde_json::json!([
                            {"id":"com.albox.app.e","name":"Alpha"},
                            {"id":"com.albox.app.d","name":"Bravo"},
                            {"id":"com.albox.app.c","name":"Charlie"},
                            {"id":"com.albox.app.b","name":"Delta"},
                            {"id":"com.albox.app.a","name":"Echo"}
                        ]))
                        .unwrap(),
                        running: HashSet::new(),
                    },
                );
            }
            "escape" => {
                key(window, Key::Escape);
                release(window, Key::Escape);
            }
            _ => unreachable!(),
        }
        advance_ms(controller::HOLD_MS);
        assert_eq!(ui.get_menu_items().row_count(), 0, "{kind} (a) menu");
        if kind == "menu" {
            key(window, Key::Menu);
            release(window, Key::Menu);
            assert!(!ui.get_side_menu_open());
            assert_eq!(ui.get_menu_items().row_count(), 0, "{kind} (a) after close");
        }
        release(window, Key::Return);
        assert!(rx.try_recv().is_err(), "{kind} (a) launch");
        assert_eq!(ui.get_menu_items().row_count(), 0, "{kind} (a) post-release");
        if ui.get_hamburger_focused() {
            key(window, Key::DownArrow);
            release(window, Key::DownArrow);
        }

        // (b) Release before deadline.
        key(window, Key::Return);
        advance_ms(200);
        match kind {
            "up" => {
                key(window, Key::UpArrow);
                release(window, Key::UpArrow);
            }
            "up_down" => {
                key(window, Key::UpArrow);
                release(window, Key::UpArrow);
                key(window, Key::DownArrow);
                release(window, Key::DownArrow);
            }
            "menu" => {
                key(window, Key::Menu);
                release(window, Key::Menu);
                assert!(ui.get_side_menu_open());
                key(window, Key::Menu);
                release(window, Key::Menu);
                assert!(!ui.get_side_menu_open());
            }
            "snapshot" => {
                handles.apply(
                    ui,
                    Update::Snapshot {
                        tiles: catalog_tiles(&serde_json::json!([
                            {"id":"com.albox.app.e","name":"Alpha"},
                            {"id":"com.albox.app.d","name":"Bravo"},
                            {"id":"com.albox.app.c","name":"Charlie"},
                            {"id":"com.albox.app.b","name":"Delta"},
                            {"id":"com.albox.app.a","name":"Echo"}
                        ]))
                        .unwrap(),
                        running: HashSet::new(),
                    },
                );
            }
            "escape" => {
                key(window, Key::Escape);
                release(window, Key::Escape);
            }
            _ => unreachable!(),
        }
        release(window, Key::Return);
        assert!(rx.try_recv().is_err(), "{kind} (b) early launch");
        advance_ms(controller::HOLD_MS);
        assert_eq!(ui.get_menu_items().row_count(), 0, "{kind} (b) late menu");
        assert!(rx.try_recv().is_err(), "{kind} (b) late launch");
        if ui.get_hamburger_focused() {
            key(window, Key::DownArrow);
            release(window, Key::DownArrow);
        }
    }

    // Scroll leak guard: with >=6 tiles, scrolling right-side tile changes focus when closed
    // and leaves focused_index/page_start unchanged when open.
    handles.apply(
        ui,
        Update::Snapshot {
            tiles: catalog_tiles(&serde_json::json!([
                {"id":"com.albox.app.1","name":"One"},
                {"id":"com.albox.app.2","name":"Two"},
                {"id":"com.albox.app.3","name":"Three"},
                {"id":"com.albox.app.4","name":"Four"},
                {"id":"com.albox.app.5","name":"Five"},
                {"id":"com.albox.app.6","name":"Six"}
            ]))
            .unwrap(),
            running: HashSet::new(),
        },
    );
    let tile_x = ui.get_row_x() + ui.get_row_width() - 40.0;
    let tile_y = ui.get_row_y() + 50.0;
    // Start on populated tile 4 (page_start == 0) so a downward wheel must advance to index 5 / page 5.
    ui.set_focused_index(4);
    assert_eq!(ui.get_page_start(), 0);
    scroll(window, tile_x, tile_y, -120.0);
    assert_eq!(
        ui.get_focused_index(),
        5,
        "scroll over exposed tile should advance focus from 4 to 5 when drawer is closed"
    );
    assert_eq!(
        ui.get_page_start(),
        5,
        "scroll over exposed tile should advance page_start from 0 to 5 when drawer is closed"
    );
    // Reset to identical first-page state and open the side menu before repeating the wheel.
    ui.set_focused_index(4);
    assert_eq!(ui.get_page_start(), 0);
    window.dispatch_event(WindowEvent::KeyPressed { text: "m".into() });
    assert!(ui.get_side_menu_open());
    scroll(window, tile_x, tile_y, -120.0);
    assert_eq!(
        ui.get_focused_index(),
        4,
        "scroll leaked through side menu right-side guard"
    );
    assert_eq!(
        ui.get_page_start(),
        0,
        "page_start changed while side menu was open"
    );
    click(window, 453.0, 87.0);
    assert!(!ui.get_side_menu_open());

    // Side-menu keyboard nav.
    window.dispatch_event(WindowEvent::KeyPressed { text: "m".into() });
    assert!(ui.get_side_menu_open());
    assert_eq!(ui.get_menu_selected(), 0);
    key(window, Key::DownArrow);
    assert_eq!(ui.get_menu_selected(), 1);
    key(window, Key::Return);
    release(window, Key::Return);
    assert!(!ui.get_side_menu_open());
    assert!(rx.try_recv().is_err());

    // Return ownership across snapshot.
    window.dispatch_event(WindowEvent::KeyPressed { text: "m".into() });
    key(window, Key::Return);
    handles.apply(
        ui,
        Update::Snapshot {
            tiles: catalog_tiles(&serde_json::json!([
                {"id":"com.albox.app.four","name":"Four"},
                {"id":"com.albox.app.five","name":"Five"}
            ]))
            .unwrap(),
            running: HashSet::new(),
        },
    );
    release(window, Key::Return);
    assert!(rx.try_recv().is_err());

    // Tile press interrupted by opening and closing the side menu cannot launch.
    key(window, Key::Return);
    window.dispatch_event(WindowEvent::KeyPressed { text: "m".into() });
    window.dispatch_event(WindowEvent::KeyPressed { text: "m".into() });
    release(window, Key::Return);
    assert!(rx.try_recv().is_err());
    window.dispatch_event(WindowEvent::KeyPressed { text: "m".into() });
    ui.invoke_side_menu_clicked(0);
    assert!(!ui.get_side_menu_open());

    // Multi-page (6 tiles): Up from page 2 (index 5) pages to 0 first, second Up focuses hamburger.
    handles.apply(
        ui,
        Update::Snapshot {
            tiles: catalog_tiles(&serde_json::json!([
                {"id":"com.albox.app.1","name":"One"},
                {"id":"com.albox.app.2","name":"Two"},
                {"id":"com.albox.app.3","name":"Three"},
                {"id":"com.albox.app.4","name":"Four"},
                {"id":"com.albox.app.5","name":"Five"},
                {"id":"com.albox.app.6","name":"Six"}
            ]))
            .unwrap(),
            running: HashSet::new(),
        },
    );
    handles.state.set(5);
    ui.set_focused_index(5);
    assert_eq!(ui.get_page_start(), 5);
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(!ui.get_hamburger_focused());
    assert_eq!(ui.get_focused_index(), 0);
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    assert_eq!(ui.get_focused_index(), 0);

    // tile_hovered / tile_scrolled / tile_context_menu / Update::Snapshot clear hamburger_focused.
    ui.invoke_tile_hovered(0);
    assert!(!ui.get_hamburger_focused());
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    ui.invoke_tile_scrolled(-120.0);
    assert!(!ui.get_hamburger_focused());
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    ui.invoke_tile_context_menu(0);
    assert!(!ui.get_hamburger_focused());
    key(window, Key::Escape);
    release(window, Key::Escape);
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    handles.apply(
        ui,
        Update::Snapshot {
            tiles: catalog_tiles(&serde_json::json!([
                {"id":"com.albox.app.four","name":"Four"},
                {"id":"com.albox.app.five","name":"Five"}
            ]))
            .unwrap(),
            running: HashSet::new(),
        },
    );
    assert!(!ui.get_hamburger_focused());
}

#[test]
fn figma_home_catalog_menu_and_geometry() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
    let ui = MainWindow::new().unwrap();
    ui.show().unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel::<Command>(16);
    let before_wire = controller::local_time_text();
    let handles = controller::wire_window(&ui, tx);

    assert_clock_refresh_wiring(&ui, &before_wire);
    assert_figma_parity_fixture(&window, &ui, &handles);
    assert_side_menu_drawer(&window, &ui);
    assert_production_catalog_flow(&window, &ui, &handles, &rx);

    // Test-only callback probe proving the TouchArea shields block delivery before src/main.rs guards.
    let click_hits = Rc::new(std::cell::Cell::new(0usize));
    let scroll_hits = Rc::new(std::cell::Cell::new(0usize));
    {
        let c = click_hits.clone();
        ui.on_tile_clicked(move |_| c.set(c.get() + 1));
    }
    {
        let s = scroll_hits.clone();
        ui.on_tile_scrolled(move |_| s.set(s.get() + 1));
    }
    window.set_size(slint::PhysicalSize::new(1920, 1080));
    ui.set_side_menu_open(false);
    ui.set_focused_index(0);
    let tile_x = ui.get_row_x() + ui.get_tile_pitch() + 200.0;
    let drawer_tile_x = ui.get_row_x() + 40.0;
    let tile_y = ui.get_row_y() + 50.0;
    click(window.as_ref(), tile_x, tile_y);
    assert_eq!(
        click_hits.get(),
        1,
        "closed positive control click missed right-side tile"
    );
    scroll(window.as_ref(), tile_x, tile_y, -120.0);
    assert_eq!(
        scroll_hits.get(),
        1,
        "closed positive control scroll missed right-side tile"
    );
    click(window.as_ref(), drawer_tile_x, tile_y);
    assert_eq!(
        click_hits.get(),
        2,
        "closed positive control click missed drawer-covered tile"
    );
    scroll(window.as_ref(), drawer_tile_x, tile_y, -120.0);
    assert_eq!(
        scroll_hits.get(),
        2,
        "closed positive control scroll missed drawer-covered tile"
    );

    ui.set_side_menu_open(true);
    click(window.as_ref(), tile_x, tile_y);
    assert_eq!(
        click_hits.get(),
        2,
        "right-side click leaked to tile callback"
    );
    scroll(window.as_ref(), tile_x, tile_y, -120.0);
    assert_eq!(
        scroll_hits.get(),
        2,
        "right-side scroll leaked to tile callback"
    );
    click(window.as_ref(), drawer_tile_x, tile_y);
    assert_eq!(
        click_hits.get(),
        2,
        "drawer-side click leaked to tile callback"
    );
    scroll(window.as_ref(), drawer_tile_x, tile_y, -120.0);
    assert_eq!(
        scroll_hits.get(),
        2,
        "drawer-side scroll leaked to tile callback"
    );
    click(window.as_ref(), 453.0, 87.0);
    assert!(!ui.get_side_menu_open());

    println!("FIGMA_HOME_LAYOUT PASS 1920x1080 3840x2160");
}
