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
    side: f32,
    background: [u8; 3],
    border: f32,
    art: f32,
    disc: (f32, f32),
    title: f32,
    span: f32,
    circle: [u8; 3],
    width: f32,
    /// Px between the first equaliser bar, the disc ring and their places.
    eq: f32,
    ring: f32,
    /// The source name's right edge from the card's left, in rest px.
    source: f32,
}

#[test]
fn card_content_follows_the_box() {
    slint::platform::set_platform(Box::new(TestPlatform)).unwrap();
    let ui = CardProbe::new().unwrap();
    let window = LAST_WINDOW.with(|slot| slot.borrow().clone().expect("no window"));
    ui.global::<Elevation<'_>>().set_live(false);
    window.set_size(slint::PhysicalSize::new(1280, 1280));
    ui.show().unwrap();

    let (rest, focus, frames) = run(
        &window,
        |focused| ui.set_focused(focused),
        |frame| {
            let edge = first_lit(frame, 640.0);
            let side = 2.0 * (640.0 - edge as f32);
            let (left, top, kk) = (640.0 - side / 2.0, 640.0 - side / 2.0, side / 1152.0);
            let background = frame.rgb(left + kk * 60.0, 640.0);
            let luma = frame.luma(left + kk * 60.0, 640.0);
            let lit = |x: usize| frame.luma(x as f32, 640.0) >= luma + 8.0;
            let first = ((left + kk * 60.0) as usize..640).find(|&x| lit(x));
            let last = (640..=(left + side - kk * 60.0) as usize)
                .rev()
                .find(|&x| lit(x));
            let amber: Vec<usize> = (364..664)
                .filter(|&y| {
                    let [r, g, b] = frame.rgb(640.0, y as f32);
                    r > 200 && g > 120 && b < 90
                })
                .collect();
            let ink = |from: f32, to: f32| {
                let rows = (top + kk * 2.0 * from) as usize..(top + kk * 2.0 * to) as usize;
                extent(0..1280, |x| {
                    rows.clone().any(|y| frame.luma(x, y as f32) >= 200.0)
                })
            };
            let [r, _, b] = frame.rgb(edge as f32 + 1.0, 640.0);
            // A 4K rest position in this frame.
            let (at_x, at_y) = (|u: f32| left + kk * 2.0 * u, |u: f32| top + kk * 2.0 * u);
            let eq = (at_x(30.0) as usize..at_x(70.0) as usize).find(|&x| {
                let [r, g, b] = frame.rgb(x as f32, at_y(50.0));
                r > 200 && g > 120 && b < 90
            });
            let art = frame.rgb(640.0, at_y(100.0));
            let ring =
                (at_y(100.0) as usize..640).find(|&y| !near(frame.rgb(640.0, y as f32), art, 3));
            let source = (at_x(400.0) as usize..at_x(560.0) as usize)
                .rev()
                .find(|&x| {
                    (at_y(36.0) as usize..at_y(56.0) as usize)
                        .any(|y| frame.luma(x as f32, y as f32) >= 90.0)
                });
            Card {
                side,
                background,
                width: (0..16)
                    .filter(|&i| !near(frame.rgb((edge + i) as f32, 640.0), background, 2))
                    .count() as f32,
                eq: eq.map_or(f32::MAX, |x| x as f32 - at_x(44.0)),
                ring: ring.map_or(f32::MAX, |y| y as f32 - at_y(144.0)),
                source: source.map_or(f32::MAX, |x| (x as f32 - left) / kk),
                border: f32::from(r) - f32::from(b),
                art: match (first, last) {
                    (Some(first), Some(last)) => (last - first + 1) as f32,
                    _ => 0.0,
                },
                disc: amber
                    .first()
                    .zip(amber.last())
                    .map_or((0.0, 0.0), |(&a, &b)| {
                        (a as f32 - (top + kk * 2.0 * 195.0), (b - a + 1) as f32)
                    }),
                title: ink(378.0, 412.0),
                span: ink(488.0, 508.0),
                circle: frame.rgb(left + kk * 2.0 * 217.0, top + kk * 2.0 * 498.0),
            }
        },
    );

    let mut failures = Vec::new();
    if (focus.side - 1184.0).abs() > 2.0 {
        failures.push(format!("focused side {}", focus.side));
    }
    for (name, rest, focus) in [
        ("art", rest.art, focus.art),
        ("title", rest.title, focus.title),
        ("span", rest.span, focus.span),
    ] {
        let ratio = focus / rest;
        println!("{name} {rest} -> {focus} ratio {ratio:.4}");
        if (ratio / (592.0 / 576.0) - 1.0).abs() > 0.015 {
            failures.push(format!("settled {name} ratio {ratio}"));
        }
    }
    if (focus.disc.1 - 78.1).abs() > 1.2 {
        failures.push(format!("focused disc {}", focus.disc.1));
    }
    for (i, f) in frames.iter().enumerate() {
        let box_p = progress(f.side, rest.side, focus.side);
        if !near(f.background, rest.background, 2) {
            failures.push(format!("frame {i}: background {:?}", f.background));
        }
        if !near(f.circle, rest.circle, 4) {
            failures.push(format!("frame {i}: circle {:?}", f.circle));
        }
        for (name, v, rest, focus) in [
            ("border", f.border, rest.border, focus.border),
            ("width", f.width, rest.width, focus.width),
            ("art", f.art, rest.art, focus.art),
            ("title", f.title, rest.title, focus.title),
            ("span", f.span, rest.span, focus.span),
        ] {
            // An unchanged part fails the settled check above.
            if (focus - rest).abs() <= 0.5 {
                continue;
            }
            let p = progress(v, rest, focus);
            if (p - box_p).abs() > 0.3 {
                failures.push(format!("frame {i}: {name} {p:.2}, box {box_p:.2}"));
            }
        }
        if f.eq.abs() > 1.5 {
            failures.push(format!("frame {i}: equaliser off by {}", f.eq));
        }
        if f.ring.abs() > 1.5 {
            failures.push(format!("frame {i}: disc ring off by {}", f.ring));
        }
        if (f.source - rest.source).abs() > 3.0 {
            failures.push(format!(
                "frame {i}: source {}, rest {}",
                f.source, rest.source
            ));
        }
        if f.disc.0.abs() > 1.0 {
            failures.push(format!("frame {i}: disc top off by {}", f.disc.0));
        }
    }
    report(failures);
}
