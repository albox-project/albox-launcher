#![cfg(feature = "renderer-software")]
use albox_launcher::dispatcher::{Command, Operation, Update};
use albox_launcher::model::catalog_tiles;
use albox_launcher::MainWindow;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::ComponentHandle;
use slint::LogicalPosition;
use slint::Model;
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

#[allow(dead_code)]
mod controller {
    include!("../src/main.rs");
}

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
fn settle() {
    advance(400);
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
    FAKE_TIME_MS.set(29_999);
    slint::platform::update_timers_and_animations();
    assert_eq!(ui.get_clock_text().as_str(), "99:99");

    let before = controller::local_time_text();
    FAKE_TIME_MS.set(30_000);
    slint::platform::update_timers_and_animations();
    let updated = ui.get_clock_text();
    let after = controller::local_time_text();
    assert_clock_matches_window(updated.as_str(), &before, &after);

    ui.set_clock_text("88:88".into());
    FAKE_TIME_MS.set(59_999);
    slint::platform::update_timers_and_animations();
    assert_eq!(ui.get_clock_text().as_str(), "88:88");

    let before = controller::local_time_text();
    FAKE_TIME_MS.set(60_000);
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
        settle();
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
    settle();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut toast_pixels, 1920);
    });
    let mut base_pixels =
        vec![slint::platform::software_renderer::PremultipliedRgbaColor::default(); 1920 * 1080];
    ui.set_toast("".into());
    settle();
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
    settle();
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
    settle();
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
    settle();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, 1920);
    });

    // Empty catalog: Up #1 -> Widgets, Up #2 -> Hamburger, Return opens drawer,
    // Key::Menu closes, Down returns to Widgets, second Down stays on Widgets.
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_widgets_focused());
    assert!(!ui.get_hamburger_focused());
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
    assert!(ui.get_widgets_focused());
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert!(ui.get_widgets_focused());
    // Reset to Apps section for the 5-tile tests below.
    ui.set_widgets_focused(false);
    handles.home_section.set(controller::HomeSection::Apps);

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

    // 5-tile catalog (focused index 1): Up #1 -> Widgets, Up #2 -> Hamburger.
    // Hamburger uses a white fill and NO outer ring.
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_widgets_focused());
    assert!(!ui.get_hamburger_focused());
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    assert_eq!(ui.get_focused_index(), 1);
    settle();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, 1920);
    });
    let fill_px = sample(&pixels, 1920, 54.0, 73.0);
    let ring_px = sample(&pixels, 1920, 76.0, 33.0);
    let tile1_ring_px = sample(&pixels, 1920, 588.0, 824.0);
    assert!(
        near8(fill_px, (255, 255, 255)),
        "hamburger focused fill pixel not white: {fill_px:?}"
    );
    assert!(
        !near8(ring_px, (255, 255, 255)),
        "hamburger should not have an outer ring when focused: {ring_px:?}"
    );
    assert!(
        !near8(tile1_ring_px, (255, 255, 255)),
        "tile 1 ring pixel should not be white while hamburger is focused: {tile1_ring_px:?}"
    );

    // While hamburger focused: Left/Right/Up are no-ops; Down clears focus back to Widgets,
    // second Down returns to Apps row preserving index 1.
    for dir in [Key::LeftArrow, Key::RightArrow, Key::UpArrow] {
        key(window, dir);
        release(window, dir);
        assert!(ui.get_hamburger_focused());
        assert_eq!(ui.get_focused_index(), 1);
    }
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert!(!ui.get_hamburger_focused());
    assert!(ui.get_widgets_focused());
    assert_eq!(ui.get_focused_index(), 1);
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert!(!ui.get_widgets_focused());
    assert_eq!(ui.get_focused_index(), 1);

    // Up #1 -> Widgets, Up #2 -> Hamburger -> Return press opens drawer, repeat & release keep it open, Key::Menu closes, Escape clears.
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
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
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert!(!ui.get_widgets_focused());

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
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert!(!ui.get_widgets_focused());

    // (d) Tile focused: repeat must not start hold or launch on release.
    press_repeat(Key::Return);
    assert!(!ui.get_pressed());
    advance(controller::HOLD_MS + 50);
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
    settle();
    click(window, 453.0, 87.0);
    assert!(!ui.get_side_menu_open());

    // Real hamburger click cancels in-flight tile Return hold (deadline while down).
    key(window, Key::Return);
    advance(200);
    click(
        window,
        ui.get_hamburger_x() + 30.0,
        ui.get_hamburger_y() + 30.0,
    );
    assert!(ui.get_side_menu_open());
    press_repeat(Key::Return);
    assert!(ui.get_side_menu_open());
    assert!(rx.try_recv().is_err());
    advance(controller::HOLD_MS);
    assert_eq!(ui.get_menu_items().row_count(), 0);
    settle();
    click(window, 453.0, 87.0);
    assert!(!ui.get_side_menu_open());
    assert_eq!(ui.get_menu_items().row_count(), 0);
    assert!(rx.try_recv().is_err());
    release(window, Key::Return);
    assert!(rx.try_recv().is_err());
    assert_eq!(ui.get_menu_items().row_count(), 0);

    // Real hamburger click cancels in-flight tile Return hold (release before deadline).
    key(window, Key::Return);
    advance(200);
    click(
        window,
        ui.get_hamburger_x() + 30.0,
        ui.get_hamburger_y() + 30.0,
    );
    assert!(ui.get_side_menu_open());
    settle();
    click(window, 453.0, 87.0);
    assert!(!ui.get_side_menu_open());
    release(window, Key::Return);
    assert!(rx.try_recv().is_err());
    advance(controller::HOLD_MS);
    assert_eq!(ui.get_menu_items().row_count(), 0);
    assert!(rx.try_recv().is_err());

    // Normal short press launches on release and does not open menu after HOLD_MS.
    key(window, Key::Return);
    advance(200);
    assert_eq!(ui.get_menu_items().row_count(), 0);
    release(window, Key::Return);
    let cmd = rx.try_recv().unwrap();
    assert_eq!(cmd.op, Operation::Launch);
    advance(controller::HOLD_MS);
    assert_eq!(ui.get_menu_items().row_count(), 0);

    // Normal long press opens 4-item context menu; repeat/release do not launch.
    key(window, Key::Return);
    advance(controller::HOLD_MS + 50);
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
        advance(200);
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
        advance(controller::HOLD_MS);
        assert_eq!(ui.get_menu_items().row_count(), 0, "{kind} (a) menu");
        if kind == "menu" {
            key(window, Key::Menu);
            release(window, Key::Menu);
            assert!(!ui.get_side_menu_open());
            assert_eq!(ui.get_menu_items().row_count(), 0, "{kind} (a) after close");
        }
        release(window, Key::Return);
        assert!(rx.try_recv().is_err(), "{kind} (a) launch");
        assert_eq!(
            ui.get_menu_items().row_count(),
            0,
            "{kind} (a) post-release"
        );
        if ui.get_hamburger_focused() {
            key(window, Key::DownArrow);
            release(window, Key::DownArrow);
        }
        if ui.get_widgets_focused() {
            key(window, Key::DownArrow);
            release(window, Key::DownArrow);
        }

        // (b) Release before deadline.
        key(window, Key::Return);
        advance(200);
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
        advance(controller::HOLD_MS);
        assert_eq!(ui.get_menu_items().row_count(), 0, "{kind} (b) late menu");
        assert!(rx.try_recv().is_err(), "{kind} (b) late launch");
        if ui.get_hamburger_focused() {
            key(window, Key::DownArrow);
            release(window, Key::DownArrow);
        }
        if ui.get_widgets_focused() {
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
    settle();
    click(window, 453.0, 87.0);
    assert!(!ui.get_side_menu_open());

    // Side-menu keyboard nav (row 1 is "Apps", enters Grid; Escape returns to Home).
    window.dispatch_event(WindowEvent::KeyPressed { text: "m".into() });
    assert!(ui.get_side_menu_open());
    assert_eq!(ui.get_menu_selected(), 0);
    key(window, Key::DownArrow);
    assert_eq!(ui.get_menu_selected(), 1);
    key(window, Key::Return);
    release(window, Key::Return);
    assert!(!ui.get_side_menu_open());
    assert!(ui.get_grid_view());
    assert!(rx.try_recv().is_err());
    key(window, Key::Escape);
    release(window, Key::Escape);
    assert!(!ui.get_grid_view());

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

    // Multi-page (6 tiles): Up #1 from Apps row moves to Widgets, Up #2 focuses hamburger.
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
    handles.home_apps_last_focus.set(5);
    ui.set_focused_index(5);
    assert_eq!(ui.get_page_start(), 5);
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_widgets_focused());
    assert!(!ui.get_hamburger_focused());
    assert_eq!(ui.get_focused_index(), 5);
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    assert_eq!(ui.get_focused_index(), 5);

    // tile_hovered / tile_scrolled / tile_context_menu / Update::Snapshot clear hamburger_focused.
    ui.invoke_tile_hovered(0);
    assert!(!ui.get_hamburger_focused());
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    ui.invoke_tile_scrolled(-120.0);
    assert!(!ui.get_hamburger_focused());
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    ui.invoke_tile_context_menu(0);
    assert!(!ui.get_hamburger_focused());
    key(window, Key::Escape);
    release(window, Key::Escape);
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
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
    ui.set_widgets_focused(false);
    handles.home_section.set(controller::HomeSection::Apps);
}

fn assert_figma_apps_grid(
    window: &MinimalSoftwareWindow,
    ui: &MainWindow,
    handles: &controller::LauncherHandles,
    rx: &Receiver<Command>,
) {
    let tiles_7 = catalog_tiles(&serde_json::json!([
        {"id":"com.albox.app.a","name":"App A"},
        {"id":"com.albox.app.b","name":"App B"},
        {"id":"com.albox.app.c","name":"App C"},
        {"id":"com.albox.app.d","name":"App D"},
        {"id":"com.albox.app.e","name":"App E"},
        {"id":"com.albox.app.f","name":"App F"},
        {"id":"com.albox.app.g","name":"App G"}
    ]))
    .unwrap();
    ui.set_clock_text("9:41".into());
    handles.apply(
        ui,
        Update::Snapshot {
            tiles: tiles_7,
            running: HashSet::new(),
        },
    );
    // Reset any prior grid_last_focus from earlier tests.
    handles.grid_last_focus.set(0);

    // Enter Grid via side menu ("M", DownArrow, Return).
    key(window, Key::Menu);
    release(window, Key::Menu);
    assert!(ui.get_side_menu_open());
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    key(window, Key::Return);
    release(window, Key::Return);
    assert!(!ui.get_side_menu_open());
    assert!(ui.get_grid_view());
    assert!(!ui.get_widgets_focused());
    assert!(!ui.get_hamburger_focused());
    assert_eq!(ui.get_focused_index(), 0);

    // Rendered probes at 1920x1080 and 3840x2160.
    let expected_colors = [
        (127, 187, 232), // App A
        (232, 143, 127), // App B
        (192, 125, 214), // App C
        (233, 100, 100), // App D
        (150, 150, 150), // App E
        (159, 232, 127), // App F
        (225, 232, 127), // App G
    ];
    for (w, h) in [(1920, 1080), (3840, 2160)] {
        window.set_size(slint::PhysicalSize::new(w, h));
        let u = (w as f32 / 1920.0).min(h as f32 / 1080.0);
        let (cx, cy) = ((w as f32 - 1920.0 * u) / 2.0, (h as f32 - 1080.0 * u) / 2.0);
        for (name, actual, expected) in [
            ("grid-row1-y", ui.get_grid_row1_y(), cy + 173.0 * u),
            ("grid-row-pitch", ui.get_grid_row_pitch(), 252.0 * u),
            ("row-x", ui.get_row_x(), cx + 46.0 * u),
            ("tile-width", ui.get_tile_width(), 340.0 * u),
            ("tile-pitch", ui.get_tile_pitch(), 372.0 * u),
            ("row-height", ui.get_row_height(), 191.0 * u),
        ] {
            assert!(
                (actual - expected).abs() <= 1.0 * u,
                "grid {w}x{h}: {name} mismatch: {actual} vs {expected}"
            );
        }
        // Focus App B (index 1) for ring probe.
        ui.set_focused_index(1);
        handles.state.set(1);
        let mut pixels = vec![
            slint::platform::software_renderer::PremultipliedRgbaColor::default();
            w as usize * h as usize
        ];
        settle();
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, w as usize);
        });
        let (wu, hu) = (w as usize, h as usize);
        let scale = u * u;
        for (i, expected) in expected_colors.iter().enumerate() {
            let col = i % 5;
            let row = i / 5;
            let bx = 46.0 + col as f32 * 372.0;
            let by = 173.0 + row as f32 * 252.0;
            inside(cx + bx * u, cy + by * u, 340.0 * u, 191.0 * u, cx, cy, u);
            let tl = median3(&pixels, wu, hu, cx + (bx + 30.0) * u, cy + (by + 30.0) * u);
            assert!(
                near(tl, *expected),
                "grid {w}x{h}: tile {i} top-left mismatch: {tl:?} vs {expected:?}"
            );
            let br = median3(
                &pixels,
                wu,
                hu,
                cx + (bx + 310.0) * u,
                cy + (by + 165.0) * u,
            );
            assert!(
                near(br, *expected),
                "grid {w}x{h}: tile {i} bottom-right mismatch: {br:?} vs {expected:?}"
            );
            let lbl = count_lum(
                &pixels,
                wu,
                cx + (bx + 90.0) * u,
                cy + (by + 65.0) * u,
                cx + (bx + 250.0) * u,
                cy + (by + 125.0) * u,
                |l| l < 80,
            );
            let min = (80.0 * scale) as usize;
            assert!(
                lbl >= min,
                "grid {w}x{h}: tile {i} label dark pixels {lbl} < {min}"
            );
        }
        // Empty row-2 slots and hidden Home "Application" header band.
        for (name, px, py, expected) in [
            ("empty col C", 960.0, 520.0, (169, 178, 182)),
            ("empty col D", 1332.0, 520.0, (29, 41, 39)),
            ("empty col E", 1704.0, 520.0, (131, 98, 50)),
            ("sky", 960.0, 120.0, (127, 135, 156)),
            ("row gap", 960.0, 400.0, (130, 134, 145)),
            ("below App F", 216.0, 650.0, (27, 57, 45)),
            ("hidden Application band", 100.0, 775.0, (10, 34, 21)),
        ] {
            let actual = median3(&pixels, wu, hu, cx + px * u, cy + py * u);
            if matches!(name, "row gap" | "below App F") {
                assert!(
                    !near(actual, (232, 143, 127)) && !near(actual, (159, 232, 127)),
                    "grid {w}x{h}: {name} unexpectedly covered by tile at ({px},{py}): {actual:?}"
                );
            } else {
                assert!(
                    near(actual, expected),
                    "grid {w}x{h}: {name} mismatch at ({px},{py}): {actual:?} vs {expected:?}"
                );
            }
        }
        let app_header = count_lum(
            &pixels,
            wu,
            cx + 46.0 * u,
            cy + 755.0 * u,
            cx + 260.0 * u,
            cy + 810.0 * u,
            |l| l > 180,
        );
        assert_eq!(
            app_header, 0,
            "grid {w}x{h}: Application header should be hidden in Grid"
        );
        // App B focus ring check.
        for (px, py) in [
            (588.0, 162.0),
            (588.0, 374.0),
            (407.0, 270.0),
            (768.0, 270.0),
        ] {
            let p = sample(&pixels, wu, cx + px * u, cy + py * u);
            assert!(
                near8(p, (255, 255, 255)),
                "grid {w}x{h}: App B ring not white at ({px},{py}): {p:?}"
            );
        }
        let gap = sample(&pixels, wu, cx + 588.0 * u, cy + 169.0 * u);
        assert!(
            !near8(gap, (255, 255, 255)),
            "grid {w}x{h}: App B ring gap should not be white: {gap:?}"
        );
        // Hamburger focus in Grid: white fill, no ring, no App B ring.
        key(window, Key::UpArrow);
        release(window, Key::UpArrow);
        assert!(ui.get_hamburger_focused());
        settle();
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, w as usize);
        });
        assert!(near8(
            sample(&pixels, wu, cx + 54.0 * u, cy + 73.0 * u),
            (255, 255, 255)
        ));
        assert!(!near8(
            sample(&pixels, wu, cx + 76.0 * u, cy + 33.0 * u),
            (255, 255, 255)
        ));
        assert!(!near8(
            sample(&pixels, wu, cx + 588.0 * u, cy + 162.0 * u),
            (255, 255, 255)
        ));
        key(window, Key::DownArrow);
        release(window, Key::DownArrow);
        assert!(!ui.get_hamburger_focused());
        assert_eq!(ui.get_focused_index(), 1);
    }

    // Key graph & wrap (7 tiles).
    window.set_size(slint::PhysicalSize::new(1920, 1080));
    handles.state.set(0);
    ui.set_focused_index(0);
    key(window, Key::LeftArrow);
    release(window, Key::LeftArrow);
    assert_eq!(ui.get_focused_index(), 6);
    key(window, Key::RightArrow);
    release(window, Key::RightArrow);
    assert_eq!(ui.get_focused_index(), 0);
    key(window, Key::RightArrow);
    release(window, Key::RightArrow);
    assert_eq!(ui.get_focused_index(), 1);
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 6);
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert_eq!(ui.get_focused_index(), 1);
    key(window, Key::LeftArrow);
    release(window, Key::LeftArrow);
    assert_eq!(ui.get_focused_index(), 0);
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 5);
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 5); // F clamps
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert_eq!(ui.get_focused_index(), 0);
    // C Down goes to the last app of the shorter row
    handles.state.set(2);
    ui.set_focused_index(2);
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 6);
    // E Up -> Hamburger -> Down -> E
    handles.state.set(4);
    ui.set_focused_index(4);
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert!(!ui.get_hamburger_focused());
    assert_eq!(ui.get_focused_index(), 4);

    // Hold-cancel regression in Grid: Return held on App A, advance 200ms, DownArrow to App F.
    handles.state.set(0);
    ui.set_focused_index(0);
    key(window, Key::Return);
    advance(200);
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 5);
    advance(controller::HOLD_MS);
    assert_eq!(ui.get_menu_items().row_count(), 0);
    release(window, Key::Return);
    assert!(rx.try_recv().is_err());

    handles.state.set(0);
    ui.set_focused_index(0);
    key(window, Key::Return);
    advance(200);
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 5);
    release(window, Key::Return);
    assert!(rx.try_recv().is_err());
    advance(controller::HOLD_MS);
    assert_eq!(ui.get_menu_items().row_count(), 0);

    // Rust-layer test seam: invoke_move_focus(3) bypasses key-handler so src/main.rs cancel_hold
    // is the sole cancellation path.
    handles.state.set(0);
    ui.set_focused_index(0);
    key(window, Key::Return);
    advance(200);
    ui.invoke_move_focus(3);
    assert_eq!(ui.get_focused_index(), 5);
    advance(controller::HOLD_MS);
    assert_eq!(ui.get_menu_items().row_count(), 0);
    release(window, Key::Return);
    assert!(rx.try_recv().is_err());

    handles.state.set(0);
    ui.set_focused_index(0);
    key(window, Key::Return);
    advance(200);
    ui.invoke_move_focus(3);
    assert_eq!(ui.get_focused_index(), 5);
    release(window, Key::Return);
    assert!(rx.try_recv().is_err());
    advance(controller::HOLD_MS);
    assert_eq!(ui.get_menu_items().row_count(), 0);

    // Grid context menu rendered bounds, ring clearance, & hover/scroll guard.
    let mut ctx_pixels =
        vec![slint::platform::software_renderer::PremultipliedRgbaColor::default(); 1920 * 1080];
    for (idx, expected_id) in [(0usize, "com.albox.app.a"), (5usize, "com.albox.app.f")] {
        handles.state.set(idx);
        ui.set_focused_index(idx as i32);
        ui.invoke_tile_context_menu(idx as i32);
        assert_eq!(ui.get_menu_items().row_count(), 4);
        settle();
        window.draw_if_needed(|renderer| {
            renderer.render(&mut ctx_pixels, 1920);
        });
        let row = (idx / 5) as f32;
        let ring_bottom = 173.0 + row * 252.0 + 191.0 + 14.0;
        let popup_top = ring_bottom + 6.0;
        let popup_bottom = popup_top + 224.0;
        assert!(popup_bottom <= 1080.0);
        // Rendered white outer ring bottom stroke.
        let ring_px = sample(&ctx_pixels, 1920, 216.0, ring_bottom - 3.0);
        assert!(
            near8(ring_px, (255, 255, 255)),
            "grid ctx row {row}: ring bottom not white: {ring_px:?}"
        );
        // 6 px gap below outer ring must not be covered by popup's selected Start item (accent).
        let gap_px = sample(&ctx_pixels, 1920, 216.0, ring_bottom + 3.0);
        assert!(
            !near8(gap_px, (245, 165, 36)),
            "grid ctx row {row}: popup leaked into ring gap: {gap_px:?}"
        );
        // Selected item (Start) is Theme.accent (#F5A524); bottom item is Theme.surface (#1C1F26).
        let start_px = sample(&ctx_pixels, 1920, 216.0, popup_top + 28.0);
        assert!(
            near8(start_px, (245, 165, 36)),
            "grid ctx row {row}: Start item not accent at popup_top+28: {start_px:?}"
        );
        let bottom_px = sample(&ctx_pixels, 1920, 216.0, popup_bottom - 20.0);
        assert!(
            near8(bottom_px, (28, 31, 38)),
            "grid ctx row {row}: bottom item not surface at popup_bottom-20: {bottom_px:?}"
        );
        // Guarded hover and scroll independently must not retarget focused_index or Start command.
        ui.invoke_tile_hovered(3);
        assert_eq!(ui.get_focused_index(), idx as i32);
        ui.invoke_tile_scrolled(-120.0);
        assert_eq!(ui.get_focused_index(), idx as i32);
        key(window, Key::Return);
        release(window, Key::Return);
        let cmd = rx.try_recv().unwrap();
        assert_eq!(cmd.op, Operation::Launch);
        assert_eq!(cmd.id, expected_id);
        assert_eq!(ui.get_menu_items().row_count(), 0);
        assert!(ui.get_grid_view());
        // Escape dismisses the popup without leaving Grid or dispatching a command.
        ui.invoke_tile_context_menu(idx as i32);
        assert_eq!(ui.get_menu_items().row_count(), 4);
        key(window, Key::Escape);
        release(window, Key::Escape);
        assert_eq!(ui.get_menu_items().row_count(), 0);
        assert!(ui.get_grid_view());
        assert!(rx.try_recv().is_err());
    }

    // Scrollable 5xN grid (17 tiles = 4 rows, 3 visible rows at 1080p).
    let tiles_17: Vec<_> = (0..17)
        .map(|i| {
            serde_json::json!({
                "id": format!("com.albox.app.{:02}", i),
                "name": format!("App {}", (b'A' + i) as char)
            })
        })
        .collect();
    handles.apply(
        ui,
        Update::Snapshot {
            tiles: catalog_tiles(&serde_json::Value::Array(tiles_17)).unwrap(),
            running: HashSet::new(),
        },
    );
    assert_eq!(ui.get_grid_visible_rows(), 3);
    assert_eq!(ui.get_grid_scroll_row(), 0);
    // Right/Left wrap across the full 17-tile catalog and scroll to keep focus visible.
    handles.state.set(0);
    handles.grid_last_focus.set(0);
    ui.set_focused_index(0);
    ui.set_grid_scroll_row(0);
    key(window, Key::LeftArrow);
    release(window, Key::LeftArrow);
    assert_eq!(ui.get_focused_index(), 16);
    assert_eq!(ui.get_grid_scroll_row(), 1);
    key(window, Key::RightArrow);
    release(window, Key::RightArrow);
    assert_eq!(ui.get_focused_index(), 0);
    assert_eq!(ui.get_grid_scroll_row(), 0);
    // Down from row 0 -> 1 -> 2 keeps scroll at 0; row 2 -> 3 scrolls to 1.
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 5);
    assert_eq!(ui.get_grid_scroll_row(), 0);
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 10);
    assert_eq!(ui.get_grid_scroll_row(), 0);
    // Up from row 2 moves to row 1 and does NOT focus hamburger.
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert_eq!(ui.get_focused_index(), 5);
    assert!(!ui.get_hamburger_focused());
    // Move back to row 2, then Down to row 3 -> scroll 1.
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 10);
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 15);
    assert_eq!(ui.get_grid_scroll_row(), 1);
    // Render scrolled grid: tile 15 occupies bottom visible slot (y=677..868) with white focus ring.
    settle();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut ctx_pixels, 1920);
    });
    let ring_bottom_15 = 173.0 + 2.0 * 252.0 + 191.0 + 14.0;
    let ring_px_15 = sample(&ctx_pixels, 1920, 216.0, ring_bottom_15 - 3.0);
    assert!(
        near8(ring_px_15, (255, 255, 255)),
        "scrolled grid row 3 (tile 15): bottom ring not white: {ring_px_15:?}"
    );
    // Context menu on visible row 2 (index 15 at scroll_row=1) renders above the tile within 0..1080.
    ui.invoke_tile_context_menu(15);
    assert_eq!(ui.get_menu_items().row_count(), 4);
    settle();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut ctx_pixels, 1920);
    });
    let popup_top_15 = 173.0 + 2.0 * 252.0 - 244.0;
    assert!(popup_top_15 >= 0.0);
    let start_px_15 = sample(&ctx_pixels, 1920, 216.0, popup_top_15 + 28.0);
    assert!(
        near8(start_px_15, (245, 165, 36)),
        "scrolled grid ctx row 3: Start item not accent above tile: {start_px_15:?}"
    );
    key(window, Key::Escape);
    release(window, Key::Escape);
    assert_eq!(ui.get_menu_items().row_count(), 0);
    assert!(ui.get_grid_view());
    // Down on row 3 clamps; partial last row empty column (index 12 -> 17 >= count) goes to the last app.
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 15);
    handles.state.set(12);
    handles.grid_last_focus.set(12);
    ui.set_focused_index(12);
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 16);
    // on_tile_scrolled downward moves beyond row 1 and keeps focus visible.
    handles.state.set(5);
    handles.grid_last_focus.set(5);
    ui.set_focused_index(5);
    ui.set_grid_scroll_row(0);
    ui.invoke_tile_scrolled(120.0);
    assert_eq!(ui.get_focused_index(), 10);
    ui.invoke_tile_scrolled(120.0);
    assert_eq!(ui.get_focused_index(), 15);
    assert_eq!(ui.get_grid_scroll_row(), 1);
    // Up from row 3 -> 2 -> 1 -> 0 returns scroll to 0, then Up focuses hamburger (staying in Grid).
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert_eq!(ui.get_focused_index(), 10);
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert_eq!(ui.get_focused_index(), 5);
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert_eq!(ui.get_focused_index(), 0);
    assert_eq!(ui.get_grid_scroll_row(), 0);
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    assert!(ui.get_grid_view());
    // Key::Home while hamburger focused in Grid exits Grid and clears hamburger focus.
    key(window, Key::Home);
    release(window, Key::Home);
    assert!(!ui.get_grid_view());
    assert!(!ui.get_hamburger_focused());
    // Return to Grid at index 16 (scroll_row 1), leave via Key::Home, re-enter via Down from Home Apps.
    ui.invoke_side_menu_clicked(1);
    handles.state.set(16);
    handles.grid_last_focus.set(16);
    ui.set_focused_index(16);
    handles.sync_grid_scroll(ui, 16, 17);
    assert_eq!(ui.get_grid_scroll_row(), 1);
    key(window, Key::Home);
    release(window, Key::Home);
    assert!(!ui.get_grid_view());
    // Home shows the "Application" label again.
    settle();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut ctx_pixels, 1920);
    });
    let app_label_home = (46..260).any(|x| {
        (755..810).any(|y| {
            let p = sample(&ctx_pixels, 1920, x as f32, y as f32);
            p.0 > 200 && p.1 > 200 && p.2 > 200
        })
    });
    assert!(app_label_home, "Home must show Application label");
    // Key::Home on Home closes open side menu and clears hamburger focus (idempotent).
    ui.set_side_menu_open(true);
    ui.set_hamburger_focused(true);
    key(window, Key::Home);
    release(window, Key::Home);
    assert!(!ui.get_side_menu_open());
    assert!(!ui.get_hamburger_focused());
    assert!(!ui.get_grid_view());
    // Hold-cancel on Key::Home: Return down -> 200ms -> Home -> Return up + HOLD_MS neither launches nor opens menu.
    key(window, Key::Return);
    advance(200);
    key(window, Key::Home);
    release(window, Key::Return);
    release(window, Key::Home);
    advance(controller::HOLD_MS);
    assert_eq!(ui.get_menu_items().row_count(), 0);
    assert!(rx.try_recv().is_err());
    // Down from Home Apps enters Grid below the focused tile and hides Widgets & Application label.
    handles.home_apps_last_focus.set(2);
    handles.state.set(2);
    ui.set_focused_index(2);
    ui.set_widgets_focused(false);
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert!(ui.get_grid_view());
    assert!(!ui.get_widgets_focused());
    assert_eq!(ui.get_focused_index(), 7);
    // Row 1 is already visible, so the previous scroll row is kept.
    assert_eq!(ui.get_grid_scroll_row(), 1);
    settle();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut ctx_pixels, 1920);
    });
    let app_label_grid = (46..260).any(|x| {
        (755..810).any(|y| {
            let p = sample(&ctx_pixels, 1920, x as f32, y as f32);
            p.0 > 200 && p.1 > 200 && p.2 > 200
        })
    });
    assert!(!app_label_grid, "Grid must hide Application label");
    // Key::Home while side menu is open in Grid closes menu and returns to Home.
    ui.set_side_menu_open(true);
    key(window, Key::Home);
    release(window, Key::Home);
    assert!(!ui.get_side_menu_open());
    assert!(!ui.get_grid_view());
    // Key::Home while context menu is open in Grid closes menu and returns to Home.
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert!(ui.get_grid_view());
    ui.invoke_tile_context_menu(16);
    assert_eq!(ui.get_menu_items().row_count(), 4);
    key(window, Key::Home);
    release(window, Key::Home);
    assert_eq!(ui.get_menu_items().row_count(), 0);
    assert!(!ui.get_grid_view());
    // Shrinking snapshot from 17 -> 7 clamps grid_scroll_row to 0.
    handles.grid_last_focus.set(16);
    ui.invoke_side_menu_clicked(1);
    assert!(ui.get_grid_view());
    assert_eq!(ui.get_grid_scroll_row(), 1);
    let tiles_7: Vec<_> = (0..7)
        .map(|i| {
            serde_json::json!({
                "id": format!("com.albox.app.{:02}", i),
                "name": format!("App {}", (b'A' + i) as char)
            })
        })
        .collect();
    handles.apply(
        ui,
        Update::Snapshot {
            tiles: catalog_tiles(&serde_json::Value::Array(tiles_7)).unwrap(),
            running: HashSet::new(),
        },
    );
    assert_eq!(ui.get_grid_scroll_row(), 0);
    // Empty catalog Down from Home Apps stays on Home.
    handles.apply(
        ui,
        Update::Snapshot {
            tiles: vec![],
            running: HashSet::new(),
        },
    );
    ui.set_grid_view(false);
    ui.set_widgets_focused(false);
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert!(!ui.get_grid_view());
    assert_eq!(ui.get_grid_scroll_row(), 0);
    // Restore 12-tile catalog for per-section focus memory assertions below.
    let tiles_12: Vec<_> = (0..12)
        .map(|i| {
            serde_json::json!({
                "id": format!("com.albox.app.{:02}", i),
                "name": format!("App {}", (b'A' + i) as char)
            })
        })
        .collect();
    handles.apply(
        ui,
        Update::Snapshot {
            tiles: catalog_tiles(&serde_json::Value::Array(tiles_12)).unwrap(),
            running: HashSet::new(),
        },
    );
    ui.invoke_side_menu_clicked(1);
    assert!(ui.get_grid_view());

    // Per-section focus memory + snapshot remapping.
    ui.invoke_side_menu_clicked(0); // Home
    assert!(!ui.get_grid_view());
    handles.home_apps_last_focus.set(2);
    handles.state.set(2);
    ui.set_focused_index(2);
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_widgets_focused());
    key(window, Key::RightArrow);
    release(window, Key::RightArrow);
    assert_eq!(ui.get_widget_focused_index(), 1);
    ui.invoke_side_menu_clicked(1); // Apps (Grid)
    assert!(ui.get_grid_view());
    handles.state.set(11);
    handles.grid_last_focus.set(11);
    ui.set_focused_index(11);
    ui.invoke_side_menu_clicked(0); // Home
    assert!(ui.get_widgets_focused());
    assert_eq!(ui.get_widget_focused_index(), 1);
    assert_eq!(ui.get_focused_index(), 2);
    assert_eq!(ui.get_page_start(), 0);
    // Insert com.albox.app.01b before 02 -> moves 02 from 2 to 3, 11 from 11 to 12.
    let mut tiles_13: Vec<_> = (0..12)
        .map(|i| {
            serde_json::json!({
                "id": format!("com.albox.app.{:02}", i),
                "name": format!("App {}", (b'A' + i) as char)
            })
        })
        .collect();
    tiles_13.push(serde_json::json!({"id": "com.albox.app.01b", "name": "New"}));
    handles.apply(
        ui,
        Update::Snapshot {
            tiles: catalog_tiles(&serde_json::Value::Array(tiles_13)).unwrap(),
            running: HashSet::new(),
        },
    );
    assert!(ui.get_widgets_focused());
    assert_eq!(ui.get_focused_index(), 3);
    assert_eq!(ui.get_page_start(), 0);
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 3);
    ui.invoke_side_menu_clicked(1); // Grid
    assert_eq!(ui.get_focused_index(), 12);

    // Empty-snapshot Grid enter/exit.
    handles.apply(
        ui,
        Update::Snapshot {
            tiles: vec![],
            running: HashSet::new(),
        },
    );
    assert!(ui.get_grid_view());
    assert_eq!(ui.get_focused_index(), 0);
    key(window, Key::UpArrow);
    release(window, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    key(window, Key::DownArrow);
    release(window, Key::DownArrow);
    assert!(!ui.get_hamburger_focused());
    key(window, Key::Escape);
    release(window, Key::Escape);
    assert!(!ui.get_grid_view());

    // Restore 2 tiles for the trailing TouchArea shield callback probe.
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

    println!("FIGMA_APPS_GRID PASS 1920x1080 3840x2160");
}

fn ring_rect(ui: &MainWindow) -> (f32, f32, f32, f32) {
    (
        ui.get_ring_x(),
        ui.get_ring_y(),
        ui.get_ring_width(),
        ui.get_ring_height(),
    )
}

fn assert_rect(name: &str, actual: (f32, f32, f32, f32), expected: (f32, f32, f32, f32)) {
    for (label, a, e) in [
        ("x", actual.0, expected.0),
        ("y", actual.1, expected.1),
        ("width", actual.2, expected.2),
        ("height", actual.3, expected.3),
    ] {
        assert!(
            (a - e).abs() <= 1.0,
            "{name}: ring {label} {a} vs target {e}"
        );
    }
}

fn home_tile_ring_target(ui: &MainWindow, slot: f32) -> (f32, f32, f32, f32) {
    let u = ui.get_u();
    (
        ui.get_row_x() + slot * ui.get_tile_pitch() - 14.0 * u,
        ui.get_row_y() - 14.0 * u,
        ui.get_tile_width() + 28.0 * u,
        ui.get_row_height() + 28.0 * u,
    )
}

fn card_ring_target(ui: &MainWindow, k: f32) -> (f32, f32, f32, f32) {
    let u = ui.get_u();
    (
        ui.get_card_x() + k * ui.get_card_pitch() - 14.0 * u,
        (if k == 0.0 {
            ui.get_card1_y()
        } else {
            ui.get_card_y()
        }) - 14.0 * u,
        ui.get_card_width() + 28.0 * u,
        ui.get_card_height() + 28.0 * u,
    )
}

fn press(window: &MinimalSoftwareWindow, ui: &MainWindow, k: Key) {
    slint::platform::update_timers_and_animations();
    // The renderer evaluates the animated outputs every frame; mirror that before
    // and after the change so each animation starts from the settled value.
    let _ = (
        ring_rect(ui),
        ui.get_ring_opacity(),
        ui.get_grid_t(),
        ui.get_drawer_t(),
    );
    key(window, k);
    release(window, k);
    // Animations start when their binding is re-evaluated; the renderer does this on
    // every frame, so the test touches the animated outputs right after the change.
    let _ = (
        ring_rect(ui),
        ui.get_ring_opacity(),
        ui.get_grid_t(),
        ui.get_drawer_t(),
    );
}

fn assert_ring_aligned_with_tile(ui: &MainWindow, index: i32, when: &str) {
    let u = ui.get_u();
    let expected = (
        ui.invoke_tile_x(index) - 14.0 * u,
        ui.invoke_tile_y(index) - 14.0 * u,
        ui.get_tile_width() + 28.0 * u,
    );
    let (x, y, w, _) = ring_rect(ui);
    assert!(
        (x - expected.0).abs() <= 1.0
            && (y - expected.1).abs() <= 1.0
            && (w - expected.2).abs() <= 1.0,
        "{when}: ring ({x},{y},{w}) not glued to tile {index} ({expected:?})"
    );
}

fn render_1080(
    window: &MinimalSoftwareWindow,
) -> Vec<slint::platform::software_renderer::PremultipliedRgbaColor> {
    let mut pixels =
        vec![slint::platform::software_renderer::PremultipliedRgbaColor::default(); 1920 * 1080];
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, 1920);
    });
    pixels
}

fn assert_motion(
    window: &MinimalSoftwareWindow,
    ui: &MainWindow,
    handles: &controller::LauncherHandles,
) {
    let tiles = catalog_tiles(&serde_json::Value::Array(
        (0..16)
            .map(|i| serde_json::json!({"id": format!("com.albox.app.m{i:02}"), "name": format!("M {i}")}))
            .collect(),
    ))
    .unwrap();
    handles.apply(
        ui,
        Update::Snapshot {
            tiles,
            running: HashSet::new(),
        },
    );
    window.set_size(slint::PhysicalSize::new(1920, 1080));
    slint::platform::update_timers_and_animations();
    ui.set_side_menu_open(false);
    ui.set_menu_items(slint::ModelRc::default());
    press(window, ui, Key::Home);
    settle();
    assert!(!ui.get_grid_view() && !ui.get_side_menu_open());
    assert!(!ui.get_widgets_focused() && !ui.get_hamburger_focused());
    ui.set_focused_index(0);
    handles.state.set(0);
    settle();
    assert!(!window.has_active_animations(), "idle before motion checks");
    assert_eq!(ui.get_grid_t(), 0.0);

    // a. Ring slide along the apps row: 0.20 s ease-out.
    assert_rect("rest tile 0", ring_rect(ui), home_tile_ring_target(ui, 0.0));
    press(window, ui, Key::RightArrow);
    assert_eq!(ui.get_focused_index(), 1);
    assert_rect("t+0", ring_rect(ui), home_tile_ring_target(ui, 0.0));
    assert!(window.has_active_animations(), "ring slide must be active");
    advance(100);
    let (x, _, _, _) = ring_rect(ui);
    let (x0, ..) = home_tile_ring_target(ui, 0.0);
    let (x1, ..) = home_tile_ring_target(ui, 1.0);
    assert!(
        x > x0 + (x1 - x0) / 2.0 && x < x1 - 1.0,
        "t+100: ring x {x} not past the midpoint of {x0}..{x1} (ease-out)"
    );
    advance(105);
    assert_rect("t+205", ring_rect(ui), home_tile_ring_target(ui, 1.0));
    assert_eq!(ui.get_ring_opacity(), 1.0);
    assert!(!window.has_active_animations(), "ring slide settled");

    // a2. Widget card moves.
    press(window, ui, Key::UpArrow);
    settle();
    assert!(ui.get_widgets_focused());
    for _ in 0..2 {
        press(window, ui, Key::LeftArrow);
    }
    settle();
    assert_eq!(ui.get_widget_focused_index(), 0);
    assert_rect("card 0", ring_rect(ui), card_ring_target(ui, 0.0));
    press(window, ui, Key::RightArrow);
    assert_eq!(ui.get_widget_focused_index(), 1);
    assert_rect("card t+0", ring_rect(ui), card_ring_target(ui, 0.0));
    assert!(window.has_active_animations());
    advance(100);
    let (cx, ..) = ring_rect(ui);
    let (c0, ..) = card_ring_target(ui, 0.0);
    let (c1, ..) = card_ring_target(ui, 1.0);
    assert!(
        cx > c0 + (c1 - c0) / 2.0 && cx < c1 - 1.0,
        "card ring mid {cx}"
    );
    advance(105);
    assert_rect("card t+205", ring_rect(ui), card_ring_target(ui, 1.0));
    assert!(!window.has_active_animations());

    // b. Hamburger: ring fades out in place, then back in on the remembered card.
    let before = ring_rect(ui);
    press(window, ui, Key::UpArrow);
    assert!(ui.get_hamburger_focused());
    advance(100);
    assert!(ui.get_ring_opacity() < 1.0 && ui.get_ring_opacity() > 0.0);
    advance(105);
    assert_eq!(ui.get_ring_opacity(), 0.0);
    assert_rect("hamburger keeps position", ring_rect(ui), before);
    press(window, ui, Key::DownArrow);
    assert!(!ui.get_hamburger_focused());
    advance(100);
    assert!(ui.get_ring_opacity() > 0.0 && ui.get_ring_opacity() < 1.0);
    advance(105);
    assert_eq!(ui.get_ring_opacity(), 1.0);
    assert_rect("remembered card", ring_rect(ui), card_ring_target(ui, 1.0));

    // Back to the apps row on tile 1.
    press(window, ui, Key::DownArrow);
    settle();
    assert!(!ui.get_widgets_focused());
    assert_eq!(ui.get_focused_index(), 1);
    assert_rect(
        "apps row again",
        ring_rect(ui),
        home_tile_ring_target(ui, 1.0),
    );

    // c. Home -> Grid: 0.38 s ease-in-out, ring glued to the focused tile.
    // Enter on the same column of row 1; Down from the apps row lands a row lower.
    handles.grid_last_focus.set(1);
    ui.invoke_side_menu_clicked(1);
    let _ = (ring_rect(ui), ui.get_ring_opacity(), ui.get_grid_t());
    assert!(ui.get_grid_view());
    assert_eq!(ui.get_grid_t(), 0.0);
    advance(190);
    let t = ui.get_grid_t();
    assert!(t > 0.4 && t < 0.6, "grid_t at 190 ms is {t}");
    let focused = ui.get_focused_index();
    let ty = ui.invoke_tile_y(focused);
    assert!(
        ty < ui.get_row_y() - 1.0 && ty > ui.get_grid_row1_y() + 1.0,
        "tile y {ty} not between grid {} and row {}",
        ui.get_grid_row1_y(),
        ui.get_row_y()
    );
    assert_ring_aligned_with_tile(ui, focused, "grid enter t+190");
    advance(195);
    assert_eq!(ui.get_grid_t(), 1.0);
    assert_ring_aligned_with_tile(ui, focused, "grid rest");
    assert!((ui.invoke_tile_y(focused) - ui.get_grid_row1_y()).abs() <= 1.0);
    assert!(!window.has_active_animations());

    // c2. In-grid Down slides the ring at 0.20 s.
    let (_, y_before, ..) = ring_rect(ui);
    press(window, ui, Key::DownArrow);
    assert_eq!(ui.get_focused_index(), 6);
    advance(100);
    let (_, y, ..) = ring_rect(ui);
    let y_target = y_before + ui.get_grid_row_pitch();
    assert!(
        y > y_before + 1.0 && y < y_target - 1.0,
        "grid ring y mid {y}"
    );
    advance(105);
    let (_, y, ..) = ring_rect(ui);
    assert!(
        (y - y_target).abs() <= 1.0,
        "grid ring y end {y} vs {y_target}"
    );
    assert_ring_aligned_with_tile(ui, 6, "grid row 2 rest");
    assert!(!window.has_active_animations());

    // Home key leaves the grid (ring glued to its tile throughout), Escape too.
    for leave in [Key::Home, Key::Escape] {
        if !ui.get_grid_view() {
            press(window, ui, Key::DownArrow);
            settle();
            assert!(ui.get_grid_view(), "Down enters the grid");
        }
        if ui.get_focused_index() >= 5 {
            press(window, ui, Key::UpArrow);
            settle();
        }
        let focused = ui.get_focused_index();
        press(window, ui, leave);
        assert!(!ui.get_grid_view());
        assert_eq!(ui.get_grid_t(), 1.0, "{leave:?} grid_t at t+0");
        advance(190);
        let t = ui.get_grid_t();
        assert!(t > 0.4 && t < 0.6, "reverse grid_t at 190 ms is {t}");
        assert_ring_aligned_with_tile(ui, ui.get_focused_index(), "grid exit t+190");
        advance(195);
        assert_eq!(ui.get_grid_t(), 0.0);
        assert!(!window.has_active_animations());
        assert!(ui.get_focused_index() >= 0 && focused >= 0);
        assert!(!ui.get_widgets_focused());
        press(window, ui, Key::Home);
        settle();
    }

    // d. Side drawer: 0.34 s ease-out from the left edge.
    let drawer = (22u8, 30u8, 43u8);
    let drawer_at = |pixels: &[slint::platform::software_renderer::PremultipliedRgbaColor]| {
        let p = pixels[500 * 1920 + 260];
        (p.red, p.green, p.blue) == drawer
    };
    for open in [0, 1] {
        slint::platform::update_timers_and_animations();
        if open == 0 {
            key(window, Key::Menu);
            release(window, Key::Menu);
        } else {
            ui.set_side_menu_open(true);
        }
        assert!(ui.get_side_menu_open());
        assert!((ui.get_drawer_x() - (ui.get_menu_x() - ui.get_menu_width())).abs() <= 1.0);
        assert!(!drawer_at(&render_1080(window)), "drawer pixel at t+0");
        advance(170);
        let dx = ui.get_drawer_x();
        let from = ui.get_menu_x() - ui.get_menu_width();
        assert!(
            dx > from + ui.get_menu_width() / 2.0 && dx < ui.get_menu_x() - 1.0,
            "t+170: drawer x {dx}"
        );
        advance(175);
        assert!((ui.get_drawer_x() - ui.get_menu_x()).abs() <= 1.0);
        assert!(drawer_at(&render_1080(window)), "drawer pixel at t+345");
        assert!(!window.has_active_animations());
        slint::platform::update_timers_and_animations();
        if open == 0 {
            key(window, Key::Menu);
            release(window, Key::Menu);
        } else {
            key(window, Key::Escape);
            release(window, Key::Escape);
        }
        assert!(!ui.get_side_menu_open());
        advance(345);
        assert_eq!(ui.get_drawer_t(), 0.0);
        assert!(!drawer_at(&render_1080(window)), "drawer pixel after close");
        assert!(!window.has_active_animations());
    }

    // e. Idle and resize never leak animations.
    settle();
    render_1080(window);
    let mut redrawn = false;
    window.draw_if_needed(|_| redrawn = true);
    assert!(!redrawn, "idle frame redrew without a change");
    let unit_x = (ui.get_ring_x() - ui.get_canvas_x()) / ui.get_u();
    for (w, h) in [(3840u32, 2160u32), (1280, 720), (1720, 1440)] {
        window.set_size(slint::PhysicalSize::new(w, h));
        assert!(!window.has_active_animations(), "{w}x{h}: resize animated");
        let now = (ui.get_ring_x() - ui.get_canvas_x()) / ui.get_u();
        assert!(
            (now - unit_x).abs() <= unit_x.abs() * 0.005 + 0.01,
            "{w}x{h}: ring unit x {now} vs {unit_x}"
        );
    }
    window.set_size(slint::PhysicalSize::new(1920, 1080));
    let next = slint::platform::duration_until_next_timer_update();
    let next = next.expect("clock timer must stay armed");
    assert!(
        next > Duration::ZERO && next <= Duration::from_secs(30),
        "idle wake horizon is the 30 s clock timer, got {next:?}"
    );
}

#[test]
fn down_in_grid_goes_to_last_app_of_shorter_row() {
    let (window, ui, handles) = home_apps_second_tile(6);
    ui.invoke_side_menu_clicked(1);
    assert!(ui.get_grid_view());
    let apply = |count: usize, from: usize| {
        let tiles: Vec<_> = (0..count)
            .map(|i| serde_json::json!({"id": format!("com.albox.app.d{i:02}"), "name": format!("D {i}")}))
            .collect();
        handles.apply(
            &ui,
            Update::Snapshot {
                tiles: catalog_tiles(&serde_json::Value::Array(tiles)).unwrap(),
                running: HashSet::new(),
            },
        );
        handles.state.set(from);
        handles.grid_last_focus.set(from);
        ui.set_focused_index(from as i32);
        ui.set_grid_scroll_row(0);
    };
    // (count, from, to, scroll row)
    for (count, from, to, scroll_row) in [
        (6, 0, 5, 0),
        (6, 1, 5, 0),
        (6, 2, 5, 0),
        (6, 3, 5, 0),
        (6, 4, 5, 0),
        (6, 5, 5, 0),
        (8, 1, 6, 0),
        (8, 3, 7, 0),
        (8, 4, 7, 0),
        (8, 6, 6, 0),
        (10, 4, 9, 0),
        (5, 4, 4, 0),
        (17, 12, 16, 1),
        (17, 14, 16, 1),
        (17, 15, 15, 1),
    ] {
        apply(count, from);
        key(&window, Key::DownArrow);
        release(&window, Key::DownArrow);
        assert_eq!(ui.get_focused_index(), to, "{count} apps, Down from {from}");
        assert_eq!(
            ui.get_grid_scroll_row(),
            scroll_row,
            "{count} apps, Down from {from}"
        );
    }
    // The wheel follows the same rule.
    apply(6, 4);
    ui.invoke_tile_scrolled(120.0);
    assert_eq!(ui.get_focused_index(), 5);
    ui.invoke_tile_scrolled(-120.0);
    assert_eq!(ui.get_focused_index(), 0);
}

#[test]
fn down_from_last_apps_row_column_opens_grid() {
    let (window, ui, handles) = home_apps_second_tile(6);
    for _ in 1..4 {
        key(&window, Key::RightArrow);
        release(&window, Key::RightArrow);
    }
    assert!(!ui.get_grid_view());
    assert_eq!(ui.get_focused_index(), 4);
    key(&window, Key::DownArrow);
    release(&window, Key::DownArrow);
    assert!(ui.get_grid_view());
    assert_eq!(ui.get_focused_index(), 5);
    assert_eq!(handles.grid_last_focus.get(), 5);
}

/// Fresh window with `count` tiles and home apps focus on index 1.
fn home_apps_second_tile(
    count: usize,
) -> (
    Rc<MinimalSoftwareWindow>,
    MainWindow,
    Rc<controller::LauncherHandles>,
) {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
    let ui = MainWindow::new().unwrap();
    ui.show().unwrap();
    window.set_size(slint::PhysicalSize::new(1920, 1080));
    let (tx, _rx) = std::sync::mpsc::sync_channel::<Command>(16);
    let handles = controller::wire_window(&ui, tx);
    let tiles: Vec<_> = (0..count)
        .map(|i| serde_json::json!({"id": format!("com.albox.app.d{i:02}"), "name": format!("D {i}")}))
        .collect();
    handles.apply(
        &ui,
        Update::Snapshot {
            tiles: catalog_tiles(&serde_json::Value::Array(tiles)).unwrap(),
            running: HashSet::new(),
        },
    );
    key(&window, Key::RightArrow);
    release(&window, Key::RightArrow);
    assert!(!ui.get_grid_view() && !ui.get_widgets_focused());
    assert_eq!(ui.get_focused_index(), 1);
    (window, ui, handles)
}

#[test]
fn down_from_apps_row_without_second_row_keeps_focus() {
    let (window, ui, _handles) = home_apps_second_tile(5);
    key(&window, Key::DownArrow);
    release(&window, Key::DownArrow);
    assert!(!ui.get_grid_view());
    assert!(!ui.get_widgets_focused());
    assert_eq!(ui.get_focused_index(), 1);
}

#[test]
fn down_from_apps_row_moves_to_same_column_of_second_row() {
    let (window, ui, handles) = home_apps_second_tile(17);
    handles.grid_last_focus.set(0);
    key(&window, Key::DownArrow);
    release(&window, Key::DownArrow);
    assert!(ui.get_grid_view());
    assert_eq!(ui.get_focused_index(), 6);
    assert_eq!(ui.get_grid_scroll_row(), 0);
    assert_eq!(handles.grid_last_focus.get(), 6);
}

/// Samples a 380 ms view transition every 10 ms, from t+0.
fn sample_transition(ui: &MainWindow, mut check: impl FnMut(u64)) {
    for t in (0..=380).step_by(10) {
        if t > 0 {
            advance(10);
        }
        let (x, y, ..) = ring_rect(ui);
        println!(
            "t+{t}: ring ({x:.1},{y:.1}) grid_t {:.3} page_start {}",
            ui.get_grid_t(),
            ui.get_page_start()
        );
        check(t);
    }
}

/// The ring is inside the 1920x1080 window and between `start` and `target`.
fn assert_ring_on_path(ui: &MainWindow, start: (f32, f32), target: (f32, f32), t: u64) {
    let (x, y, w, h) = ring_rect(ui);
    assert!(
        x >= 0.0 && y >= 0.0 && x + w <= 1920.0 && y + h <= 1080.0,
        "t+{t}: ring ({x},{y},{w},{h}) outside the window, page_start {}",
        ui.get_page_start()
    );
    for (label, value, a, b) in [("x", x, start.0, target.0), ("y", y, start.1, target.1)] {
        assert!(
            value >= a.min(b) - 1.0 && value <= a.max(b) + 1.0,
            "t+{t}: ring {label} {value} not between {a} and {b}"
        );
    }
}

/// Grid entry through the side menu onto a tile of a scrolled grid.
fn assert_side_menu_entry_from_second_tile() {
    let (window, ui, handles) = home_apps_second_tile(17);
    let _ = ring_rect(&ui);
    settle();
    handles.grid_last_focus.set(16);
    settle();
    let (start_x, start_y, ..) = home_tile_ring_target(&ui, 1.0);
    assert_rect(
        "side menu rest",
        ring_rect(&ui),
        home_tile_ring_target(&ui, 1.0),
    );
    assert!(!window.has_active_animations());

    let _ = (ring_rect(&ui), ui.get_ring_opacity(), ui.get_grid_t());
    ui.invoke_side_menu_clicked(1);
    let _ = (ring_rect(&ui), ui.get_ring_opacity(), ui.get_grid_t());
    assert!(ui.get_grid_view());
    assert_eq!(ui.get_focused_index(), 16);
    // Row 3 of the grid, shown as its third visible row.
    let target = (
        start_x,
        ui.get_grid_row1_y() + 2.0 * ui.get_grid_row_pitch() - 14.0 * ui.get_u(),
    );
    sample_transition(&ui, |t| {
        assert_ring_on_path(&ui, (start_x, start_y), target, t);
        assert_eq!(ui.get_page_start(), 0, "t+{t}");
    });
    advance(5);
    assert_eq!(ui.get_grid_t(), 1.0);
    assert_ring_aligned_with_tile(&ui, 16, "side menu rest in grid");
    assert!(!window.has_active_animations());
}

#[test]
fn down_from_apps_row_animates_without_sweep_or_page_swap() {
    let (window, ui, _handles) = home_apps_second_tile(17);
    let _ = ring_rect(&ui);
    settle();
    let (start_x, start_y, ..) = home_tile_ring_target(&ui, 1.0);
    assert_rect("rest", ring_rect(&ui), home_tile_ring_target(&ui, 1.0));
    assert!(!window.has_active_animations());

    press(&window, &ui, Key::DownArrow);
    assert!(ui.get_grid_view());
    assert_eq!(ui.get_focused_index(), 6);
    let target = (
        start_x,
        ui.get_grid_row1_y() + ui.get_grid_row_pitch() - 14.0 * ui.get_u(),
    );
    let apps_row = |t: u64| {
        assert_eq!(ui.get_page_start(), 0, "t+{t}");
        let shown: Vec<i32> = (0..17).filter(|&i| ui.invoke_tile_in_home(i)).collect();
        assert_eq!(shown, [0, 1, 2, 3, 4], "t+{t}: apps row tiles");
        for i in 0..5 {
            let x = ui.invoke_tile_x(i);
            let expected = ui.get_row_x() + i as f32 * ui.get_tile_pitch();
            assert!(
                (x - expected).abs() <= 1.0,
                "t+{t}: tile {i} x {x} vs {expected}"
            );
        }
    };
    let mut last_y = start_y;
    sample_transition(&ui, |t| {
        assert_ring_on_path(&ui, (start_x, start_y), target, t);
        let (_, y, ..) = ring_rect(&ui);
        assert!(y <= last_y + 0.5, "t+{t}: ring y went back {last_y} -> {y}");
        last_y = y;
        apps_row(t);
        if t == 0 {
            for i in 0..5 {
                assert!((ui.invoke_tile_y(i) - ui.get_row_y()).abs() <= 1.0);
            }
            for i in 5..10 {
                assert!(
                    (ui.invoke_tile_y(i) - ui.get_row_y()).abs() > 1.0,
                    "tile {i} is in the apps row"
                );
            }
        }
        if t == 190 {
            let grid_t = ui.get_grid_t();
            assert!(grid_t > 0.4 && grid_t < 0.6, "grid_t at 190 ms is {grid_t}");
        }
    });
    advance(5);
    assert_eq!(ui.get_grid_t(), 1.0);
    assert_ring_aligned_with_tile(&ui, 6, "grid rest");
    assert!(!window.has_active_animations());

    // Leaving keeps the same page. Ring y is not monotonic on this path.
    press(&window, &ui, Key::Escape);
    assert!(!ui.get_grid_view());
    sample_transition(&ui, |t| {
        let (x, y, w, h) = ring_rect(&ui);
        assert!((x - start_x).abs() <= 1.0, "exit t+{t}: ring x {x}");
        assert!(
            y >= 0.0 && x + w <= 1920.0 && y + h <= 1080.0,
            "exit t+{t}: ring ({x},{y}) outside the window"
        );
        assert_eq!(ui.get_page_start(), 0, "exit t+{t}");
    });
    advance(5);
    assert_eq!(ui.get_focused_index(), 1);
    assert_rect(
        "home again",
        ring_rect(&ui),
        home_tile_ring_target(&ui, 1.0),
    );

    // A second window needs its own thread: one Slint platform per thread.
    std::thread::spawn(assert_side_menu_entry_from_second_tile)
        .join()
        .unwrap();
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
    assert_figma_apps_grid(&window, &ui, &handles, &rx);
    assert_motion(&window, &ui, &handles);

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
    settle();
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
    settle();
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
    settle();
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
    settle();
    click(window.as_ref(), 453.0, 87.0);
    assert!(!ui.get_side_menu_open());

    // Slint-layer callback-spy probe proving ui/home.slint cancels tile Return holds on all
    // arrow keys independently of src/main.rs:cancel_hold (on_move_focus stays wired).
    let pressed_hits = Rc::new(std::cell::Cell::new(0usize));
    let canceled_hits = Rc::new(std::cell::Cell::new(0usize));
    let released_hits = Rc::new(std::cell::Cell::new(0usize));
    {
        let p = pressed_hits.clone();
        ui.on_ok_pressed(move || p.set(p.get() + 1));
    }
    {
        let c = canceled_hits.clone();
        ui.on_ok_canceled(move || c.set(c.get() + 1));
    }
    {
        let r = released_hits.clone();
        ui.on_ok_released(move || r.set(r.get() + 1));
    }
    for (name, arrow) in [
        ("left", Key::LeftArrow),
        ("right", Key::RightArrow),
        ("up", Key::UpArrow),
        ("down", Key::DownArrow),
    ] {
        ui.set_side_menu_open(false);
        ui.set_hamburger_focused(false);
        ui.set_widgets_focused(false);
        ui.set_menu_items(slint::ModelRc::default());
        ui.set_grid_view(true);
        handles.state.set(0);
        ui.set_focused_index(0);
        pressed_hits.set(0);
        canceled_hits.set(0);
        released_hits.set(0);
        key(window.as_ref(), Key::Return);
        assert_eq!(pressed_hits.get(), 1, "{name}: ok-pressed");
        key(window.as_ref(), arrow);
        release(window.as_ref(), arrow);
        assert_eq!(canceled_hits.get(), 1, "{name}: ok-canceled");
        release(window.as_ref(), Key::Return);
        assert_eq!(released_hits.get(), 0, "{name}: ok-released");
    }

    assert_debug_lines(window.as_ref(), &ui);

    println!("FIGMA_HOME_LAYOUT PASS 1920x1080 3840x2160");
}

fn debug_catalog() -> Vec<albox_launcher::model::Tile> {
    catalog_tiles(&serde_json::json!([
        {"id":"com.albox.app.a","name":"App A"},
        {"id":"com.albox.app.b","name":"App B"},
        {"id":"com.albox.app.c","name":"App C"},
        {"id":"com.albox.app.d","name":"App D"},
        {"id":"com.albox.app.e","name":"App E"},
        {"id":"com.albox.app.f","name":"App F"},
        {"id":"com.albox.app.g","name":"App G"}
    ]))
    .unwrap()
}

fn debug_reset(ui: &MainWindow) {
    ui.set_side_menu_open(false);
    ui.set_hamburger_focused(false);
    ui.set_widgets_focused(false);
    ui.set_menu_items(slint::ModelRc::default());
    ui.set_grid_view(false);
    ui.set_focused_index(0);
    ui.set_mode(0);
}

/// Debug-level lines (albox-ipc debuglog): nothing is logged and no idle timer
/// exists while the log is absent; with it enabled the lines come in order.
fn assert_debug_lines(window: &MinimalSoftwareWindow, ui: &MainWindow) {
    let enabled = Rc::new(std::cell::Cell::new(false));
    let lines = Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    controller::set_debug_sink(Some(controller::DebugSink {
        enabled: enabled.clone(),
        lines: lines.clone(),
    }));

    // Absent file: same key flow, nothing logged, no slint::Timer constructed.
    debug_reset(ui);
    let (tx, rx) = std::sync::mpsc::sync_channel::<Command>(16);
    let handles = controller::wire_window(ui, tx);
    handles.apply(
        ui,
        Update::Snapshot {
            tiles: debug_catalog(),
            running: HashSet::new(),
        },
    );
    for k in [Key::DownArrow, Key::DownArrow, Key::Return] {
        key(window, k);
        release(window, k);
    }
    key(window, Key::Menu);
    release(window, Key::Menu);
    advance(1000);
    assert!(lines.borrow().is_empty(), "absent log wrote {:?}", lines);
    assert!(
        !handles.debug.idle_timer_created(),
        "idle timer constructed while the log is absent"
    );
    assert!(matches!(rx.try_recv(), Ok(c) if c.op == Operation::Launch));

    // Enabled: Down, Down, Enter produces the ordered lines. The first Down lands
    // below apps tile 0, the second has no row left and logs nothing.
    enabled.set(true);
    debug_reset(ui);
    let (tx, rx) = std::sync::mpsc::sync_channel::<Command>(16);
    let handles = controller::wire_window(ui, tx);
    handles.apply(
        ui,
        Update::Snapshot {
            tiles: debug_catalog(),
            running: HashSet::new(),
        },
    );
    lines.borrow_mut().clear();
    assert!(
        !handles.debug.idle_timer_created(),
        "timer before any event"
    );
    for k in [Key::DownArrow, Key::DownArrow, Key::Return] {
        key(window, k);
        release(window, k);
    }
    assert_eq!(
        *lines.borrow(),
        vec![
            "LAUNCHER_VIEW view=grid",
            "LAUNCHER_ANIM intent=grid_open",
            "LAUNCHER_FOCUS section=grid index=5 id=com.albox.app.f",
            "LAUNCHER_ACTION op=launch id=com.albox.app.f",
        ]
    );
    assert!(matches!(rx.try_recv(), Ok(c) if c.op == Operation::Launch));
    assert!(handles.debug.idle_timer_created());
    advance(449);
    assert_eq!(lines.borrow().len(), 4, "idle fired before 450 ms");
    advance(2);
    assert_eq!(
        lines.borrow().last().map(String::as_str),
        Some("LAUNCHER_IDLE after=LAUNCHER_ACTION")
    );
    advance(2000);
    assert_eq!(lines.borrow().len(), 5, "idle is single-shot");

    // Drawer: Menu opens, Escape closes; idle restarts per logged event.
    lines.borrow_mut().clear();
    key(window, Key::Menu);
    release(window, Key::Menu);
    key(window, Key::Escape);
    release(window, Key::Escape);
    assert_eq!(
        *lines.borrow(),
        vec![
            "LAUNCHER_DRAWER open=1",
            "LAUNCHER_ANIM intent=drawer_open",
            "LAUNCHER_DRAWER open=0",
            "LAUNCHER_ANIM intent=drawer_close",
        ]
    );
    advance(500);
    assert_eq!(
        lines.borrow().last().map(String::as_str),
        Some("LAUNCHER_IDLE after=LAUNCHER_ANIM")
    );
    controller::set_debug_sink(None);
}
