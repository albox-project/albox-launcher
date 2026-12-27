#![cfg(feature = "renderer-software")]
//! The action menu of the grid and Home Quick access, the card badges and the favourites.
use albox_launcher::controller::{self, LauncherHandles};
use albox_launcher::dispatcher::{Command, Operation, Prefs, Update};
use albox_launcher::model::catalog_tiles;
use albox_launcher::{Elevation, MainWindow};
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Key, Platform, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, Model};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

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

const GREEN: [u8; 3] = [0x34, 0xd3, 0x99];
const AMBER: [u8; 3] = [0xf5, 0xa5, 0x24];
const ACTIVE_ROW: [u8; 3] = [0x2a, 0x33, 0x42];
const FILL: [u8; 3] = [0x1e, 0x25, 0x32];
const HOLD: u64 = controller::HOLD_MS + 1;

fn near(a: [u8; 3], b: [u8; 3], tolerance: u8) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= tolerance)
}

fn green(c: [u8; 3]) -> bool {
    near(c, GREEN, 8)
}

fn amber(c: [u8; 3]) -> bool {
    near(c, AMBER, 10)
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
}

struct App {
    window: Rc<MinimalSoftwareWindow>,
    ui: MainWindow,
    handles: Rc<LauncherHandles>,
    commands: Receiver<Command>,
}

fn ids(letters: &str) -> Vec<String> {
    letters
        .chars()
        .map(|c| format!("com.albox.app.{c}"))
        .collect()
}

/// Wired at `width` x `height`, with `apps` apps a.., and the warm-up over.
fn start(width: u32, height: u32, apps: usize, running: &str, favorites: &str) -> App {
    slint::platform::set_platform(Box::new(TestPlatform)).unwrap();
    let ui = MainWindow::new().unwrap();
    let window = LAST_WINDOW.with(|slot| slot.borrow().clone().unwrap());
    let (tx, commands) = std::sync::mpsc::sync_channel::<Command>(32);
    let handles = controller::wire_window(&ui, tx);
    window.set_size(slint::PhysicalSize::new(width, height));
    ui.show().unwrap();
    let app = App {
        window,
        ui,
        handles,
        commands,
    };
    app.favorites(favorites);
    let entries: Vec<_> = (0..apps)
        .map(|i| {
            let c = char::from(b'a' + i as u8);
            serde_json::json!({"id": format!("com.albox.app.{c}"), "name": format!("App {}", c.to_ascii_uppercase())})
        })
        .collect();
    app.handles.apply(
        &app.ui,
        Update::Snapshot {
            tiles: catalog_tiles(&serde_json::Value::Array(entries)).unwrap(),
            running: ids(running).into_iter().collect(),
        },
    );
    app.render();
    advance(1100);
    app.render();
    advance(400);
    app
}

impl App {
    fn favorites(&self, letters: &str) {
        self.handles.apply(
            &self.ui,
            Update::Prefs(Prefs {
                favorites: ids(letters),
                ..Prefs::default()
            }),
        );
    }

    fn running(&self, letters: &str) {
        let running: HashSet<String> = ids(letters).into_iter().collect();
        self.handles.apply(&self.ui, Update::Running(running));
    }

    fn render(&self) -> Frame {
        let size = self.window.size();
        let width = size.width as usize;
        let mut pixels = vec![PremultipliedRgbaColor::default(); width * size.height as usize];
        self.window.request_redraw();
        self.window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, width);
        });
        Frame { pixels, width }
    }

    fn press(&self, k: Key) {
        self.window
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: k.into() });
    }

    fn release(&self, k: Key) {
        self.window
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text: k.into() });
    }

    fn repeat(&self, k: Key) {
        self.window
            .window()
            .dispatch_event(WindowEvent::KeyPressRepeated { text: k.into() });
    }

    /// Tap and let every animation finish.
    fn key(&self, k: Key) {
        self.press(k);
        self.release(k);
        advance(490);
    }

    fn open_grid(&self) {
        self.ui.invoke_side_menu_clicked(1);
        advance(500);
        self.render();
        advance(100);
        assert!(self.ui.get_grid_view());
    }

    /// Focus a grid card with the arrows, from Quick access slot 0.
    fn grid_to(&self, row: Option<usize>, column: usize) {
        for _ in 0..8 {
            self.key(Key::UpArrow);
            if self.ui.get_focus_zone() == 0 {
                break;
            }
        }
        self.key(Key::DownArrow);
        for _ in 0..6 {
            self.key(Key::LeftArrow);
        }
        if let Some(row) = row {
            for _ in 0..=row {
                self.key(Key::DownArrow);
            }
        }
        for _ in 0..column {
            self.key(Key::RightArrow);
        }
    }

    fn hold(&self) {
        self.press(Key::Return);
        advance(HOLD);
        self.release(Key::Return);
    }

    fn items(&self) -> Vec<String> {
        self.ui
            .get_menu_items()
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    fn sent(&self) -> Option<(Operation, String)> {
        self.commands
            .try_recv()
            .ok()
            .map(|c| (c.op, c.id.replace("com.albox.app.", "")))
    }

    fn quick(&self) -> String {
        self.ui
            .get_quick_apps()
            .iter()
            .map(|i| char::from(b'a' + i as u8))
            .collect()
    }

    fn focus(&self) -> (i32, i32, i32) {
        (
            self.ui.get_focus_zone(),
            self.ui.get_quick_slot(),
            self.ui.get_focused_index(),
        )
    }

    /// Centre of the running dot of a card whose box has this top-left, u = 1.
    fn dot(&self, frame: &Frame, (x, y): (f32, f32), focused: bool) -> bool {
        let c = if focused { 20.0 } else { 17.0 };
        green(frame.rgb(x + c, y + c))
    }

    /// Centre of the favourite star of a card whose box has this top-left and width.
    fn star(&self, frame: &Frame, (x, y): (f32, f32), focused: bool) -> bool {
        let (w, c) = if focused {
            (320.0, 24.0)
        } else {
            (272.0, 20.5)
        };
        amber(frame.rgb(x + w - c, y + c))
    }
}

/// Box of the focused card around its rest rect, u = 1.
fn grown((x, y): (f32, f32)) -> (f32, f32) {
    (x - 24.0, y - 14.0)
}

/// Rest rect of Quick access slot k in the grid, and of All apps tile (row, column).
fn quick_card(k: usize) -> (f32, f32) {
    (64.0 + 304.0 * k as f32, 182.0)
}

fn all_card(row: usize, column: usize) -> (f32, f32) {
    (64.0 + 304.0 * column as f32, 438.0 + 190.0 * row as f32)
}

#[test]
fn items_follow_section_and_state() {
    let app = start(1920, 1080, 8, "", "c");
    let ui = &app.ui;
    assert_eq!(app.quick(), "cabdef");

    // Home: a short press launches, a hold opens the menu.
    app.press(Key::Return);
    advance(200);
    app.release(Key::Return);
    assert_eq!(app.sent(), Some((Operation::Launch, "c".into())));
    ui.set_mode(0);
    app.hold();
    assert!(ui.get_menu_open());
    assert_eq!(app.items(), ["Start", "Remove from favorite", "Stop"]);
    assert_eq!(app.sent(), None);
    app.key(Key::Escape);
    // All apps cards are hidden on Home; a Quick access card takes a right-click.
    ui.invoke_tile_context_menu(0);
    assert!(!ui.get_menu_open());
    ui.invoke_quick_context_menu(1);
    assert!(ui.get_menu_open());
    assert_eq!(app.items(), ["Start", "Add to favorite", "Stop"]);
    assert_eq!(app.focus(), (3, -1, 0));
    app.key(Key::Escape);

    app.open_grid();
    let check = |row: Option<usize>, column: usize, middle: &str| {
        app.grid_to(row, column);
        app.hold();
        assert_eq!(app.items(), ["Start", middle, "Stop"], "{row:?} {column}");
        assert!(ui.get_menu_open());
        app.key(Key::Escape);
        assert!(!ui.get_menu_open());
    };
    check(None, 0, "Remove from favorite");
    check(None, 1, "Add to favorite");
    check(Some(0), 0, "Add to favorite");
    check(Some(0), 2, "Remove from favorite");
    assert_eq!(app.sent(), None);

    app.grid_to(None, 1);
    let focus = app.focus();
    // A short press launches.
    app.press(Key::Return);
    advance(200);
    app.release(Key::Return);
    assert_eq!(app.sent(), Some((Operation::Launch, "a".into())));
    ui.set_mode(0);
    // A hold opens the menu with OK still down; repeats and the release pick nothing.
    app.press(Key::Return);
    advance(HOLD);
    assert!(ui.get_menu_open());
    app.repeat(Key::Return);
    app.release(Key::Return);
    assert!(ui.get_menu_open());
    assert_eq!(app.sent(), None);
    // A pick by pointer while OK is still down: the release after the hold launches nothing.
    app.key(Key::Escape);
    app.press(Key::Return);
    advance(HOLD);
    ui.invoke_menu_clicked(2);
    app.release(Key::Return);
    assert_eq!((ui.get_menu_open(), app.sent()), (false, None));
    app.hold();
    // Left and Right do nothing, Up and Down clamp.
    app.key(Key::LeftArrow);
    app.key(Key::RightArrow);
    app.key(Key::UpArrow);
    assert_eq!(ui.get_menu_selected(), 0);
    for _ in 0..4 {
        app.key(Key::DownArrow);
    }
    assert_eq!((ui.get_menu_selected(), app.focus()), (2, focus));
    app.key(Key::Escape);
    assert_eq!(
        (ui.get_menu_open(), app.focus(), app.sent()),
        (false, focus, None)
    );
    app.hold();
    assert_eq!(ui.get_menu_selected(), 0);
    app.key(Key::Home);
    assert!(!ui.get_menu_open() && !ui.get_grid_view());
    assert_eq!((ui.get_focus_zone(), ui.get_focused_index()), (3, 2));
}

#[test]
fn picks_start_stop_and_favorite() {
    let app = start(1920, 1080, 8, "b", "c");
    let ui = &app.ui;
    app.open_grid();
    let pick = |row: usize| {
        app.hold();
        for _ in 0..row {
            app.key(Key::DownArrow);
        }
        app.key(Key::Return);
        assert!(!ui.get_menu_open(), "every pick closes the menu");
    };
    app.grid_to(None, 1);
    pick(0);
    assert_eq!(app.sent(), Some((Operation::Launch, "a".into())));
    assert_eq!(ui.get_mode(), 1);
    ui.set_mode(0);
    // Stop on a stopped app sends nothing.
    pick(2);
    assert_eq!(app.sent(), None);
    app.grid_to(None, 2);
    pick(2);
    assert_eq!(app.sent(), Some((Operation::Stop, "b".into())));

    // Add on slot 3 (app d): it moves to slot 1 and keeps the focus, at once.
    app.grid_to(None, 3);
    assert_eq!(app.focus(), (4, 3, 3));
    pick(1);
    assert_eq!(app.sent(), Some((Operation::AddFavorite, "d".into())));
    assert_eq!(app.quick(), "cdabef");
    assert_eq!(app.focus(), (4, 1, 3));
    assert!(app.star(&app.render(), grown(quick_card(1)), true));
    // Remove c from slot 0: the focus follows it to its catalogue slot.
    app.grid_to(None, 0);
    pick(1);
    assert_eq!(app.sent(), Some((Operation::RemoveFavorite, "c".into())));
    assert_eq!(app.quick(), "dabcef");
    assert_eq!(app.focus(), (4, 3, 2));
    assert!(!app.star(&app.render(), grown(quick_card(3)), true));

    // Add from All apps: focus stays on the All apps card.
    app.grid_to(Some(1), 0);
    pick(1);
    assert_eq!(app.sent(), Some((Operation::AddFavorite, "g".into())));
    assert_eq!((app.focus(), app.quick()), ((5, -1, 6), "dgabce".into()));
}

#[test]
fn a_late_favorite_off_the_first_row_does_not_scroll_and_home_keeps_slot_0() {
    let app = start(1920, 1080, 26, "", "");
    let ui = &app.ui;
    // Default focus stays on the first slot when the favourites change.
    app.favorites("z");
    assert_eq!(
        (app.quick().as_str(), ui.get_focused_index()),
        ("zabcde", 25)
    );
    app.favorites("");
    assert_eq!(ui.get_focused_index(), 0);
    // A moved focus follows its app.
    app.key(Key::RightArrow);
    app.favorites("z");
    assert_eq!(ui.get_focused_index(), 1);
    app.key(Key::LeftArrow);
    app.key(Key::LeftArrow);
    assert_eq!(ui.get_focused_index(), 25);
    app.open_grid();
    app.grid_to(None, 0);
    assert_eq!((app.focus(), ui.get_grid_scroll_row()), ((4, 0, 25), 0));
}

#[test]
fn an_ok_press_is_forgotten_on_home_and_focus_loss() {
    let app = start(1920, 1080, 6, "", "");
    let ui = &app.ui;
    app.open_grid();
    // Start runs on the press; the app takes the focus and the release never comes.
    app.hold();
    app.press(Key::Return);
    assert_eq!(app.sent().map(|c| c.0), Some(Operation::Launch));
    app.key(Key::Home);
    ui.set_mode(0);
    app.key(Key::Return);
    assert_eq!(
        app.sent().map(|c| c.0),
        Some(Operation::Launch),
        "after Home"
    );
    ui.set_mode(0);

    app.open_grid();
    app.hold();
    app.press(Key::Return);
    assert_eq!(app.sent().map(|c| c.0), Some(Operation::Launch));
    ui.set_mode(0);
    for active in [false, true] {
        app.window
            .window()
            .dispatch_event(WindowEvent::WindowActiveChanged(active));
        advance(10);
    }
    app.key(Key::Return);
    assert_eq!(
        app.sent().map(|c| c.0),
        Some(Operation::Launch),
        "after focus loss"
    );
}

#[test]
fn placement_first_last_column_and_bottom_row() {
    let app = start(1920, 1080, 20, "", "");
    let ui = &app.ui;
    app.open_grid();
    // row, column, x, y, above
    let cases = [
        (None, 0, 80.0, 364.0, false),
        (None, 5, 1600.0, 364.0, false),
        (Some(0), 0, 80.0, 620.0, false),
        (Some(0), 5, 1600.0, 620.0, false),
        (Some(1), 0, 80.0, 810.0, false),
        (Some(2), 0, 80.0, 640.0, true),
        (Some(2), 5, 1600.0, 640.0, true),
    ];
    let check = |row: Option<usize>, column: usize, x: f32, y: f32, above: bool| {
        app.grid_to(row, column);
        let closed = app.render();
        app.press(Key::Return);
        advance(HOLD);
        let open = app.render();
        app.release(Key::Return);
        let u = ui.get_u();
        let (cx, cy) = (ui.get_canvas_x(), ui.get_canvas_y());
        for (name, got, want) in [
            ("x", ui.get_action_menu_x(), cx + x * u),
            ("y", ui.get_action_menu_y(), cy + y * u),
        ] {
            assert!(
                (got - want).abs() < 0.25,
                "{row:?} {column} {name}: {got} {want}"
            );
        }
        assert_eq!(ui.get_action_menu_above(), above);
        assert!(
            ui.get_action_menu_y() >= cy && ui.get_action_menu_y() + 150.0 * u <= cy + 1080.0 * u
        );
        // The first row is drawn there, selected.
        let row0 = open.rgb(
            ui.get_action_menu_x() + 200.0 * u,
            ui.get_action_menu_y() + 20.0 * u,
        );
        assert!(near(row0, ACTIVE_ROW, 1), "{row:?} {column}: {row0:?}");
        // The shadow of the drawn mask sits the same under the body both ways.
        // The other direction's mask moves it 10u up or down.
        ui.global::<Elevation<'_>>().set_live(false);
        let flat = app.render();
        ui.global::<Elevation<'_>>().set_live(true);
        let sum = |f: &Frame| {
            let c = f.rgb(cx + (x + 40.0) * u, cy + (y + 156.0) * u);
            c.iter().map(|&v| f32::from(v)).sum::<f32>()
        };
        let shade = 1.0 - sum(&open) / sum(&flat);
        assert!(
            (0.25..0.45).contains(&shade),
            "{row:?} {column}: shadow under the body {shade}"
        );
        // The bubble box: its arrow adds 10u on the card side.
        let got = ui.get_action_bubble_y();
        let want = cy + if above { y } else { y - 10.0 } * u;
        assert!(
            (got - want).abs() < 0.25,
            "{row:?} {column} bubble y: {got} {want}"
        );
        let at = |f: &Frame, x: f32, y: f32| f.rgb(cx + x * u, cy + y * u);
        let fill = |x: f32, y: f32| near(at(&open, x, y), FILL, 3);
        let (arrow, far) = if above {
            ([y + 153.0, y + 157.0], y - 3.0)
        } else {
            ([y - 3.0, y - 7.0], y + 153.0)
        };
        for ay in arrow {
            assert!(
                fill(x + 120.0, ay),
                "{row:?} {column}: no arrow at {ay} {:?}",
                at(&open, x + 120.0, ay)
            );
        }
        assert!(
            !fill(x + 120.0, far),
            "{row:?} {column}: arrow on the far side {:?} closed {:?}",
            at(&open, x + 120.0, far),
            at(&closed, x + 120.0, far)
        );
        // The corners are rounded.
        assert!(!fill(x + 0.8, y + 0.8), "{row:?} {column}: square corner");
        assert!(fill(x + 4.0, y + 4.0), "{row:?} {column}: corner");
        // The body is 150u tall.
        assert!(fill(x + 40.0, y + 146.0), "{row:?} {column}: popup short");
        assert!(
            !fill(x + 40.0, y + 152.0),
            "{row:?} {column}: popup tall {:?} closed {:?}",
            at(&open, x + 40.0, y + 152.0),
            at(&closed, x + 40.0, y + 152.0)
        );
        if above {
            // For the record: the bubble's shadow on the card's top edge.
            let (ex, ey) = (ui.get_owner_x() + 136.0 * u, ui.get_owner_y() - 13.0 * u);
            println!(
                "card edge under the shadow: open {:?} closed {:?}",
                open.rgb(ex, ey),
                closed.rgb(ex, ey)
            );
        }
        // The real card stays as it is under the menu.
        let edge = (ui.get_owner_x() - 22.0 * u, ui.get_owner_y() + 40.0 * u);
        assert!(
            near(open.rgb(edge.0, edge.1), closed.rgb(edge.0, edge.1), 2),
            "{row:?} {column}: owner {:?} {:?}",
            open.rgb(edge.0, edge.1),
            closed.rgb(edge.0, edge.1)
        );
        app.key(Key::Escape);
    };
    for (row, column, x, y, above) in cases {
        check(row, column, x, y, above);
    }
    app.window.set_size(slint::PhysicalSize::new(1280, 720));
    advance(100);
    check(Some(2), 5, 1600.0, 640.0, true);
}

#[test]
fn popup_rows_match_the_boards() {
    let app = start(1920, 1080, 8, "", "");
    app.open_grid();
    app.hold();
    let open = app.render();
    let (x, y) = (80.0, 364.0);
    let at = |dx: f32, dy: f32| open.rgb(x + dx, y + dy);
    // Row 0 is x 8..232, y 8..50; row 1 starts at y 54.
    assert!(
        near(at(228.0, 46.0), ACTIVE_ROW, 1),
        "{:?}",
        at(228.0, 46.0)
    );
    assert!(near(at(120.0, 52.0), FILL, 3), "{:?}", at(120.0, 52.0));
    // The amber bar is at the row's left edge, 3u wide.
    assert!(amber(at(9.5, 29.0)), "{:?}", at(9.5, 29.0));
    assert!(!amber(at(14.0, 29.0)));
    // The unselected label of row 1 ("Remove from favorite") is bright too.
    let brightest = (26..216)
        .flat_map(|dx| (64..86).map(move |dy| (dx, dy)))
        .flat_map(|(dx, dy)| at(dx as f32, dy as f32))
        .max()
        .unwrap();
    assert!(brightest >= 0xe8, "{brightest:#x}");
}

#[test]
fn nothing_is_dimmed_under_the_menu() {
    let app = start(1920, 1080, 20, "b", "b");
    app.open_grid();
    app.grid_to(Some(1), 1);
    let closed = app.render();
    app.hold();
    let open = app.render();
    // A Quick access card, its badges, the "All apps" heading and a corner.
    let (bx, by) = quick_card(0);
    for (x, y) in [
        (bx + 60.0, by + 40.0),
        (bx + 17.0, by + 17.0),
        (bx + 272.0 - 20.5, by + 20.5),
        (80.0, 388.0 + 16.0),
        (1900.0, 1060.0),
    ] {
        assert!(
            near(open.rgb(x, y), closed.rgb(x, y), 2),
            "({x}, {y}): {:?} from {:?}",
            open.rgb(x, y),
            closed.rgb(x, y)
        );
    }
    // The owner (All apps 7) and its place stay as they were.
    let owner = grown(all_card(1, 1));
    for (x, y) in [
        (owner.0 + 60.0, owner.1 + 60.0),
        (owner.0 + 160.0, owner.1 + 150.0),
    ] {
        assert!(near(open.rgb(x, y), closed.rgb(x, y), 2), "({x}, {y})");
    }
    app.key(Key::Escape);
    let after = app.render();
    assert!(after
        .pixels
        .iter()
        .zip(&closed.pixels)
        .all(|(a, b)| a.red.abs_diff(b.red) <= 1
            && a.green.abs_diff(b.green) <= 1
            && a.blue.abs_diff(b.blue) <= 1));
}

#[test]
fn the_owner_keeps_its_badges_while_the_menu_is_open() {
    let app = start(1920, 1080, 20, "h", "h");
    app.open_grid();
    app.grid_to(Some(1), 1);
    app.hold();
    let open = app.render();
    let owner = grown(all_card(1, 1));
    assert!(app.dot(&open, owner, true));
    assert!(app.star(&open, owner, true));
}

#[test]
fn badges_follow_state_and_the_card() {
    // a runs, b is a favourite (Quick access: b a c d e f), c is both.
    let app = start(1920, 1080, 20, "ac", "bc");
    let ui = &app.ui;
    let row_y = 868.0;
    let home = |k: usize| (64.0 + 304.0 * k as f32, row_y);

    // Home: slot 0 (b, favourite) is focused; slot 1 (c, both); slot 2 (a, running).
    assert_eq!(app.quick(), "bcadef");
    let frame = app.render();
    assert!(app.star(&frame, grown(home(0)), true));
    assert!(!app.dot(&frame, grown(home(0)), true));
    assert!(app.dot(&frame, home(1), false) && app.star(&frame, home(1), false));
    assert!(app.dot(&frame, home(2), false) && !app.star(&frame, home(2), false));
    // The rest dot is 20 px of 4K: not green beyond its radius.
    let (x, y) = home(2);
    assert!(green(frame.rgb(x + 17.0 + 3.0, y + 17.0)));
    assert!(!green(frame.rgb(x + 17.0 + 6.5, y + 17.0)));

    // Focused: the badges move in and grow with the card.
    app.key(Key::RightArrow);
    app.key(Key::RightArrow);
    let frame = app.render();
    let (x, y) = grown(home(2));
    assert!(app.dot(&frame, (x, y), true));
    assert!(green(frame.rgb(x + 20.0 + 5.3, y + 20.0)), "focused size");
    assert!(!green(frame.rgb(x + 20.0 + 7.5, y + 20.0)));
    // While the focus moves the dot stays at the card's growing or shrinking corner.
    app.press(Key::LeftArrow);
    app.release(Key::LeftArrow);
    for _ in 0..3 {
        let frame = app.render();
        for k in [1, 2] {
            let (x, y) = home(k);
            let (gx, gy) = grown((x, y));
            let found = (gy as usize..y as usize + 32).any(|py| {
                (gx as usize..x as usize + 32).any(|px| green(frame.rgb(px as f32, py as f32)))
            });
            assert!(found, "slot {k}");
        }
        advance(100);
    }

    // The row carries its badges to the grid, and All apps rises with them.
    app.ui.invoke_side_menu_clicked(1);
    advance(240);
    let frame = app.render();
    let y = ui.get_quick_y();
    assert!(y > 182.0 && y < row_y, "mid travel: {y}");
    assert!(
        app.dot(&frame, (64.0 + 304.0 * 2.0, y), false),
        "dot travels"
    );
    // Slot 0 takes the grid focus; slot 1 (c) is the resting favourite.
    assert!(app.star(&frame, (368.0, y), false), "star travels");
    advance(114);
    let frame = app.render();
    let rise = ui.get_all_shift();
    assert!(rise > 0.0 && 438.0 + rise < 1060.0, "mid rise: {rise}");
    assert!(
        app.dot(&frame, (64.0, 438.0 + rise), false),
        "All apps dot rises"
    );

    advance(400);
    let frame = app.render();
    // All apps: a runs, b is a favourite, d is neither.
    assert!(app.dot(&frame, all_card(0, 0), false) && !app.star(&frame, all_card(0, 0), false));
    assert!(app.star(&frame, all_card(0, 1), false) && !app.dot(&frame, all_card(0, 1), false));
    assert!(!app.star(&frame, all_card(0, 3), false) && !app.dot(&frame, all_card(0, 3), false));

    // Live changes: the dot and the star go and come.
    app.running("");
    app.favorites("");
    let frame = app.render();
    assert!(!app.dot(&frame, all_card(0, 0), false));
    assert!(!app.star(&frame, all_card(0, 1), false));
    app.running("d");
    let frame = app.render();
    assert!(app.dot(&frame, all_card(0, 3), false));
    assert!(
        app.dot(&frame, quick_card(3), false),
        "Quick access follows too"
    );
}

#[test]
fn the_popup_has_its_shadow_and_a_click_elsewhere_does_nothing() {
    let app = start(1920, 1080, 8, "", "");
    let ui = &app.ui;
    app.open_grid();
    app.hold();
    let with = app.render();
    ui.global::<Elevation<'_>>().set_live(false);
    let without = app.render();
    ui.global::<Elevation<'_>>().set_live(true);
    let below = (
        ui.get_action_menu_x() + 120.0,
        ui.get_action_menu_y() + 150.0 + 8.0,
    );
    assert_ne!(with.rgb(below.0, below.1), without.rgb(below.0, below.1));
    // A click on another card does nothing: the menu stays with its owner.
    let place = || {
        (
            ui.get_quick_focused(),
            ui.get_action_menu_x(),
            ui.get_action_menu_y(),
            ui.get_owner_x(),
            ui.get_owner_y(),
        )
    };
    let before = place();
    assert_eq!(before, (true, 80.0, 364.0, 64.0, 182.0));
    let position = slint::LogicalPosition::new(1000.0, 500.0);
    let button = slint::platform::PointerEventButton::Left;
    for event in [
        WindowEvent::PointerMoved { position },
        WindowEvent::PointerPressed { position, button },
        WindowEvent::PointerReleased { position, button },
    ] {
        app.window.window().dispatch_event(event);
    }
    assert!(ui.get_menu_open());
    assert_eq!(app.sent(), None);
    assert_eq!(place(), before);
}

#[test]
fn a_new_list_keeps_the_focus_on_its_quick_access_app() {
    let app = start(1920, 1080, 8, "", "");
    let list = |letters: &str| {
        let entries: Vec<_> = letters
            .chars()
            .map(|c| serde_json::json!({"id": format!("com.albox.app.{c}"), "name": format!("App {c}")}))
            .collect();
        app.handles.apply(
            &app.ui,
            Update::Snapshot {
                tiles: catalog_tiles(&serde_json::Value::Array(entries)).unwrap(),
                running: HashSet::new(),
            },
        );
        advance(400);
    };
    // Home: app c moves from slot 2 to slot 1.
    app.key(Key::RightArrow);
    app.key(Key::RightArrow);
    list("bcdefgh");
    assert_eq!(app.ui.get_focused_index(), 1, "Home");
    // Grid Quick access: app d moves from slot 2 to slot 3.
    app.open_grid();
    app.grid_to(None, 2);
    list("abcdefgh");
    assert_eq!(app.focus(), (4, 3, 3), "grid");
}

#[test]
fn a_state_change_leaves_the_menu_open() {
    let app = start(1920, 1080, 8, "", "");
    app.open_grid();
    app.hold();
    app.running("a");
    assert!(app.ui.get_menu_open(), "Running closed the menu");
    // The owner keeps its Quick access slot.
    app.favorites("a");
    assert!(app.ui.get_menu_open(), "Prefs closed the menu");
}

#[test]
fn a_late_reply_updates_the_text_of_an_open_menu() {
    let app = start(1920, 1080, 8, "", "");
    app.open_grid();
    app.hold();
    app.key(Key::DownArrow);
    app.favorites("a");
    assert_eq!(app.items(), ["Start", "Remove from favorite", "Stop"]);
    assert_eq!(app.ui.get_menu_selected(), 1);
    app.key(Key::Return);
    assert_eq!(app.sent(), Some((Operation::RemoveFavorite, "a".into())));
}

#[test]
fn the_focused_star_is_the_large_one() {
    let app = start(1920, 1080, 8, "", "a");
    let frame = app.render();
    // Quick access slot 0 on Home, focused: the star is wider than the rest one
    // (24 u box against 21 u).
    let (x, y) = grown((64.0, 868.0));
    let columns: Vec<usize> = ((x + 280.0) as usize..(x + 312.0) as usize)
        .filter(|&px| {
            // Amber and its edge pixels, on App A's blue.
            (y as usize + 12..y as usize + 36).any(|py| {
                let [r, _, b] = frame.rgb(px as f32, py as f32);
                r > b.saturating_add(40)
            })
        })
        .collect();
    let width = columns.last().unwrap() - columns[0] + 1;
    assert!(width >= 11, "focused star {width} wide");
}

#[test]
fn home_quick_access_has_the_grid_menu() {
    let app = start(1920, 1080, 8, "b", "c");
    let ui = &app.ui;
    assert_eq!(app.quick(), "cabdef");
    assert_eq!(app.focus(), (3, -1, 2));

    // Placement: always above the card, centred on its slot.
    let place = |x: f32| {
        let closed = app.render();
        app.hold();
        let open = app.render();
        assert!(ui.get_menu_open() && ui.get_action_menu_above());
        for (name, got, want) in [
            ("x", ui.get_action_menu_x(), x),
            ("y", ui.get_action_menu_y(), 690.0),
            ("bubble y", ui.get_action_bubble_y(), 690.0),
        ] {
            assert!((got - want).abs() < 0.25, "{name}: {got} {want}");
        }
        // The arrow points down at the card, none on the far side.
        for y in [690.0 + 153.0, 690.0 + 157.0] {
            let c = open.rgb(x + 120.0, y);
            assert!(near(c, FILL, 3), "no arrow at {x} {y}: {c:?}");
        }
        assert!(!near(open.rgb(x + 120.0, 687.0), FILL, 3));
        assert!(near(open.rgb(x + 40.0, 836.0), FILL, 3), "popup short");
        let edge = (ui.get_owner_x() - 22.0, ui.get_owner_y() + 40.0);
        assert!(
            near(open.rgb(edge.0, edge.1), closed.rgb(edge.0, edge.1), 2),
            "owner {:?} {:?}",
            open.rgb(edge.0, edge.1),
            closed.rgb(edge.0, edge.1)
        );
        app.key(Key::Escape);
    };
    place(80.0);
    for _ in 0..5 {
        app.key(Key::RightArrow);
    }
    place(1600.0);

    // Picks go to the app of the card, and close the menu.
    let pick = |row: usize| {
        app.hold();
        assert!(ui.get_menu_open());
        for _ in 0..row {
            app.key(Key::DownArrow);
        }
        app.key(Key::Return);
        assert!(!ui.get_menu_open(), "every pick closes the menu");
    };
    app.key(Key::Home);
    pick(0);
    assert_eq!(app.sent(), Some((Operation::Launch, "c".into())));
    ui.set_mode(0);
    pick(2);
    assert_eq!(app.sent(), None, "Stop on a stopped app");
    app.key(Key::RightArrow);
    app.key(Key::RightArrow);
    pick(2);
    assert_eq!(app.sent(), Some((Operation::Stop, "b".into())));

    // A pick on the default slot keeps the focus on its app.
    app.key(Key::Home);
    pick(1);
    assert_eq!(app.sent(), Some((Operation::RemoveFavorite, "c".into())));
    assert_eq!(app.quick(), "abcdef");
    assert_eq!((ui.get_focus_zone(), ui.get_focused_index()), (3, 2));
    app.key(Key::RightArrow);
    pick(1);
    assert_eq!(app.sent(), Some((Operation::AddFavorite, "d".into())));
    assert_eq!(app.quick(), "dabcef");
    assert_eq!((ui.get_focus_zone(), ui.get_focused_index()), (3, 3));
    app.hold();
    assert!((ui.get_action_menu_x() - 80.0).abs() < 0.25);

    // Close keys.
    let focus = app.focus();
    app.key(Key::Escape);
    assert_eq!(
        (ui.get_menu_open(), app.focus(), app.sent()),
        (false, focus, None)
    );
    app.key(Key::RightArrow);
    app.hold();
    app.key(Key::Home);
    assert!(!ui.get_menu_open() && !ui.get_grid_view());
    assert_eq!((ui.get_focus_zone(), ui.get_focused_index()), (3, 3));
    app.hold();
    app.key(Key::Menu);
    assert!(!ui.get_menu_open() && ui.get_side_menu_open());
    app.key(Key::Menu);
    assert!(!ui.get_side_menu_open() && !ui.get_menu_open());

    // The hold of a remote: repeats and the release pick nothing.
    app.press(Key::Return);
    advance(HOLD);
    app.repeat(Key::Return);
    app.release(Key::Return);
    assert!(ui.get_menu_open());
    assert_eq!(app.sent(), None);
    app.key(Key::Escape);

    // The grid's Quick access slot does not move the Home menu after Back.
    app.key(Key::RightArrow);
    app.open_grid();
    app.grid_to(None, 3);
    app.key(Key::Escape);
    advance(400);
    assert!(!ui.get_grid_view());
    assert_eq!(ui.get_focused_index(), 0, "Home slot 1, app a");
    app.hold();
    let x = ui.get_action_menu_x();
    assert!((x - 384.0).abs() < 0.25, "{x}");
    app.key(Key::Escape);

    // A hold on the widget opens nothing.
    app.key(Key::UpArrow);
    assert_eq!(ui.get_focus_zone(), 1);
    app.hold();
    assert!(!ui.get_menu_open());
    assert_eq!(ui.get_widget_control(), 1);
}
