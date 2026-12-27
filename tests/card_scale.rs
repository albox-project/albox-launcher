//! Every part of a focused card follows the card's box on every frame.
#![cfg(feature = "renderer-software")]
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Platform, WindowAdapter};
use slint::ComponentHandle;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

slint::slint! {
    #[edition = "1.19"]
    import "../assets/fonts/PlusJakartaSans-Variable.ttf";
    import { Elevation } from "../ui/theme.slint";
    import { AppTile } from "../ui/components/tile.slint";
    import { MediaWidget } from "../ui/components/widget_card.slint";

    export { Elevation }

    export component TileProbe inherits Window {
        in property <bool> focused;
        width: 1400px;
        height: 900px;
        background: #000000;
        default-font-family: "Plus Jakarta Sans";
        AppTile {
            x: 156px;
            y: 142px;
            u: 4px;
            data: { label: "App A", color: #2e6da4 };
            focused: root.focused;
        }
    }

    export component CardProbe inherits Window {
        in property <bool> focused;
        width: 1280px;
        height: 1280px;
        background: #000000;
        default-font-family: "Plus Jakarta Sans";
        MediaWidget {
            x: 64px;
            y: 64px;
            width: 1152px;
            height: 1152px;
            u: 2px;
            focused: root.focused;
        }
    }
}

thread_local! {
    static FAKE_TIME_MS: Cell<u64> = const { Cell::new(0) };
    static LAST_WINDOW: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

struct TestPlatform;
impl Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        LAST_WINDOW.with(|slot| *slot.borrow_mut() = Some(window.clone()));
        Ok(window)
    }
    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(FAKE_TIME_MS.get())
    }
}

fn advance(delta: u64) {
    FAKE_TIME_MS.set(FAKE_TIME_MS.get() + delta);
    slint::platform::update_timers_and_animations();
}

struct Frame {
    pixels: Vec<PremultipliedRgbaColor>,
    width: usize,
}

impl Frame {
    fn rgb(&self, x: f32, y: f32) -> [u8; 3] {
        let p = self.pixels[y as usize * self.width + x as usize];
        [p.red, p.green, p.blue]
    }

    fn luma(&self, x: f32, y: f32) -> f32 {
        let [r, g, b] = self.rgb(x, y);
        0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b)
    }
}

fn render(window: &MinimalSoftwareWindow) -> Frame {
    let size = window.size();
    let width = size.width as usize;
    let mut pixels = vec![PremultipliedRgbaColor::default(); width * size.height as usize];
    window.request_redraw();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, width);
    });
    Frame { pixels, width }
}

/// The settled rest and focused measurements, and every frame in and out.
fn run<T>(
    window: &MinimalSoftwareWindow,
    set_focused: impl Fn(bool),
    measure: impl Fn(&Frame) -> T,
) -> (T, T, Vec<T>) {
    let settled = || {
        render(window);
        advance(400);
        measure(&render(window))
    };
    let mut frames = Vec::new();
    let mut animate = |focused: bool| {
        set_focused(focused);
        frames.push(measure(&render(window)));
        for _ in 0..13 {
            advance(16);
            frames.push(measure(&render(window)));
        }
    };
    let rest = settled();
    animate(true);
    let focus = settled();
    animate(false);
    (rest, focus, frames)
}

fn progress(v: f32, rest: f32, focus: f32) -> f32 {
    assert!((focus - rest).abs() > 0.5, "no change: {rest} -> {focus}");
    (v - rest) / (focus - rest)
}

/// Extent in px, first to last, of the positions in `range` that match.
fn extent(range: std::ops::Range<usize>, matches: impl Fn(f32) -> bool) -> f32 {
    let found: Vec<usize> = range.filter(|&i| matches(i as f32)).collect();
    match (found.first(), found.last()) {
        (Some(first), Some(last)) => (last - first + 1) as f32,
        _ => 0.0,
    }
}

fn near(a: [u8; 3], b: [u8; 3], limit: u8) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= limit)
}

fn first_lit(frame: &Frame, y: f32) -> usize {
    (0..frame.width)
        .find(|&x| frame.rgb(x as f32, y) != [0, 0, 0])
        .expect("empty row")
}

fn report(failures: Vec<String>) {
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

struct Tile {
    fill: f32,
    size: (f32, f32),
    label: f32,
    border: f32,
    /// The pixel 3 px inside the box: fill until the border is 4 px wide.
    inside: [u8; 3],
}

#[test]
fn tile_content_follows_the_box() {
    slint::platform::set_platform(Box::new(TestPlatform)).unwrap();
    let ui = TileProbe::new().unwrap();
    let window = LAST_WINDOW.with(|slot| slot.borrow().clone().expect("no window"));
    ui.global::<Elevation<'_>>().set_live(false);
    window.set_size(slint::PhysicalSize::new(1400, 900));
    ui.show().unwrap();

    const FILL: [u8; 3] = [0x2e, 0x6d, 0xa4];
    let fill_luma = 0.299 * 46.0 + 0.587 * 109.0 + 0.114 * 164.0;
    let (rest, focus, frames) = run(
        &window,
        |focused| ui.set_focused(focused),
        |frame| {
            let edge = first_lit(frame, 450.0);
            Tile {
                fill: extent(0..900, |y| near(frame.rgb(220.0, y), FILL, 3)),
                size: (
                    extent(0..1400, |x| frame.rgb(x, 450.0) != [0, 0, 0]),
                    extent(0..900, |y| frame.rgb(220.0, y) != [0, 0, 0]),
                ),
                label: extent(0..900, |y| {
                    (480..920).any(|x| frame.luma(x as f32, y) >= 200.0)
                }),
                // Luma of one border pixel. A sum over the border's width would
                // jump: the software renderer truncates it to whole pixels
                // (3 px until the animation ends at u = 4).
                border: frame.luma(edge as f32 + 1.0, 450.0) - fill_luma,
                inside: frame.rgb(edge as f32 + 3.0, 450.0),
            }
        },
    );

    let mut failures = Vec::new();
    for (name, got, want) in [
        ("rest", rest.size, (1088.0, 616.0)),
        ("focus", focus.size, (1280.0, 728.0)),
    ] {
        if (got.0 - want.0).abs() > 2.0 || (got.1 - want.1).abs() > 2.0 {
            failures.push(format!("{name} box {got:?}, want {want:?}"));
        }
    }
    let ratio = focus.label / rest.label;
    println!("label {} -> {} ratio {ratio:.3}", rest.label, focus.label);
    if (ratio / (26.0 / 22.0) - 1.0).abs() > 0.03 {
        failures.push(format!("label ink ratio {ratio}"));
    }
    let mut middle = false;
    for (i, f) in frames.iter().enumerate() {
        let box_p = progress(f.fill, rest.fill, focus.fill);
        let label = progress(f.label, rest.label, focus.label);
        let border = progress(f.border, rest.border, focus.border);
        println!("tile frame {i}: box {box_p:.2} label {label:.2} border {border:.2}");
        middle |= box_p > 0.3 && box_p < 0.7;
        if (label - box_p).abs() > 0.15 {
            failures.push(format!("frame {i}: label {label:.2}, box {box_p:.2}"));
        }
        if (border - box_p).abs() > 0.3 {
            failures.push(format!("frame {i}: border {border:.2}, box {box_p:.2}"));
        }
        if box_p < 0.95 && !near(f.inside, FILL, 3) {
            failures.push(format!("frame {i}: border width snapped, {:?}", f.inside));
        }
    }
    assert!(middle, "no frame sampled mid animation");
    report(failures);
}

struct Card {
    /// Columns lit on the card's middle row.
    side: f32,
    background: [u8; 3],
    /// Title ink, equaliser bar and the three button circles.
    title: f32,
    eq: Vec<[u8; 3]>,
    circles: [[u8; 3]; 3],
    /// Red minus blue of the outer border pixel, and lit px of the border.
    amber: f32,
    width: f32,
}

#[test]
fn card_does_not_scale_on_focus() {
    slint::platform::set_platform(Box::new(TestPlatform)).unwrap();
    let ui = CardProbe::new().unwrap();
    let window = LAST_WINDOW.with(|slot| slot.borrow().clone().expect("no window"));
    ui.global::<Elevation<'_>>().set_live(false);
    window.set_size(slint::PhysicalSize::new(1280, 1280));
    ui.show().unwrap();

    // The 1152 px card at (64, 64); u = 2.
    let at = |u: f32| 64.0 + 2.0 * u;
    let (rest, focus, frames) = run(
        &window,
        |focused| ui.set_focused(focused),
        |frame| {
            let edge = first_lit(frame, 640.0);
            let background = frame.rgb(at(30.0), 640.0);
            let [r, _, b] = frame.rgb(edge as f32 + 1.0, 640.0);
            Card {
                side: extent(0..1280, |x| frame.rgb(x, 640.0) != [0, 0, 0]),
                background,
                title: extent(0..1280, |x| {
                    (at(378.0) as usize..at(412.0) as usize)
                        .any(|y| frame.luma(x, y as f32) >= 200.0)
                }),
                eq: (at(40.0) as usize..at(66.0) as usize)
                    .map(|x| frame.rgb(x as f32, at(50.0)))
                    .collect(),
                circles: [183.0, 267.0, 359.0].map(|x| frame.rgb(at(x), at(498.0))),
                amber: f32::from(r) - f32::from(b),
                width: (0..16)
                    .filter(|&i| !near(frame.rgb((edge + i) as f32, 640.0), background, 2))
                    .count() as f32,
            }
        },
    );

    let mut failures = Vec::new();
    for (i, f) in frames.iter().chain([&focus]).enumerate() {
        if f.side != rest.side || rest.side != 1152.0 {
            failures.push(format!("frame {i}: side {}, rest {}", f.side, rest.side));
        }
        if f.title != rest.title || f.eq != rest.eq || f.circles != rest.circles {
            failures.push(format!("frame {i}: content moved, title {}", f.title));
        }
        if !near(f.background, rest.background, 2) {
            failures.push(format!("frame {i}: background {:?}", f.background));
        }
    }
    // 1u hairline at rest, 4u Amber Signal focused.
    println!("border {} -> {} px", rest.width, focus.width);
    assert_eq!((rest.width, focus.width), (2.0, 8.0));
    assert!(rest.amber < 20.0 && focus.amber > 150.0, "{}", focus.amber);
    report(failures);
}

#[test]
fn media_equalizer_is_the_design_icon() {
    slint::platform::set_platform(Box::new(TestPlatform)).unwrap();
    let ui = CardProbe::new().unwrap();
    let window = LAST_WINDOW.with(|slot| slot.borrow().clone().expect("no window"));
    ui.global::<Elevation<'_>>().set_live(false);
    window.set_size(slint::PhysicalSize::new(1280, 1280));
    ui.show().unwrap();
    let mut pixels = vec![PremultipliedRgbaColor::default(); 1280 * 1280];
    window.request_redraw();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, 1280);
    });
    // The 1152 px card at (64, 64); u = 2.
    let rgb = |x: f32, y: f32| {
        let at = |u: f32| (64.0 + 2.0 * u) as usize;
        let p = pixels[at(y) * 1280 + at(x)];
        [p.red, p.green, p.blue]
    };
    // Bar centres, and the top of the tall middle bar.
    for (x, y) in [(46.0, 52.0), (53.0, 52.0), (60.0, 52.0), (53.0, 39.5)] {
        let [r, _, b] = rgb(x, y);
        assert!(r > 200 && b < 80, "({x}, {y}): {:?}", rgb(x, y));
    }
    // Above the short first bar, and the gap between two bars.
    for (x, y) in [(46.0, 46.5), (49.5, 52.0)] {
        let p = rgb(x, y);
        assert!(near(p, [0x14, 0x19, 0x22], 3), "({x}, {y}): {p:?}");
    }
}
