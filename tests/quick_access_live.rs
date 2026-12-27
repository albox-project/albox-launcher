#![cfg(feature = "renderer-software")]
//! Quick access follows the preferences while the launcher runs.
use albox_launcher::controller::{self, LauncherHandles};
use albox_launcher::debug::{set_debug_sink, DebugSink};
use albox_launcher::dispatcher::{Command, Prefs, Update};
use albox_launcher::model::catalog_tiles;
use albox_launcher::quick_access::Config;
use albox_launcher::MainWindow;
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Key, Platform, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, Model};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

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

struct App {
    window: Rc<MinimalSoftwareWindow>,
    ui: MainWindow,
    handles: Rc<LauncherHandles>,
    commands: Receiver<Command>,
}

fn ids(letters: &str) -> Vec<String> {
    letters.chars().map(|c| format!("com.x.{c}")).collect()
}

fn prefs(favorites: &str, recent: &str) -> Prefs {
    Prefs {
        favorites: ids(favorites),
        recent: ids(recent),
        ..Prefs::default()
    }
}

fn shown(mut prefs: Prefs, flags: (bool, bool, bool), order: &str) -> Prefs {
    prefs.config = Config {
        show_favorites: flags.0,
        show_recent: flags.1,
        show_frequent: flags.2,
        order: order.into(),
    };
    prefs
}

const STANDARD: &str = "favorites,recent,frequent";

/// Eight apps a..h with the preferences applied before the first list.
fn start(first: Prefs) -> App {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
    let ui = MainWindow::new().unwrap();
    let (tx, commands) = std::sync::mpsc::sync_channel::<Command>(32);
    let handles = controller::wire_window(&ui, tx);
    window.set_size(slint::PhysicalSize::new(1920, 1080));
    ui.show().unwrap();
    let app = App {
        window,
        ui,
        handles,
        commands,
    };
    app.prefs(first);
    app.list("abcdefgh");
    app.render();
    advance(1100);
    app.render();
    advance(400);
    app
}

impl App {
    fn prefs(&self, prefs: Prefs) {
        self.handles.apply(&self.ui, Update::Prefs(prefs));
    }

    fn list(&self, letters: &str) {
        let entries: Vec<_> = letters
            .chars()
            .map(|c| serde_json::json!({"id": format!("com.x.{c}"), "name": format!("App {c}")}))
            .collect();
        self.handles.apply(
            &self.ui,
            Update::Snapshot {
                tiles: catalog_tiles(&serde_json::Value::Array(entries)).unwrap(),
                running: Default::default(),
            },
        );
    }

    fn render(&self) {
        let size = self.window.size();
        let width = size.width as usize;
        let mut pixels = vec![PremultipliedRgbaColor::default(); width * size.height as usize];
        self.window.request_redraw();
        self.window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, width);
        });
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

    fn key(&self, k: Key) {
        self.press(k);
        self.release(k);
        advance(400);
    }

    fn open_grid(&self) {
        self.ui.invoke_side_menu_clicked(1);
        advance(500);
        self.render();
        advance(100);
        assert!(self.ui.get_grid_view());
    }

    fn hold(&self) {
        self.press(Key::Return);
        advance(controller::HOLD_MS + 1);
        self.release(Key::Return);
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

    fn items(&self) -> Vec<String> {
        self.ui
            .get_menu_items()
            .iter()
            .map(|s| s.to_string())
            .collect()
    }
}

#[test]
fn settings_choose_the_apps() {
    let lines = Rc::new(RefCell::new(Vec::new()));
    set_debug_sink(Some(DebugSink {
        enabled: Rc::new(Cell::new(true)),
        lines: lines.clone(),
    }));
    let app = start(prefs("c", "e"));
    assert_eq!(app.quick(), "ceabdf");
    let off = (false, false, false);
    app.prefs(shown(prefs("c", "e"), off, "recent,frequent,favorites"));
    assert_eq!(app.quick(), "ecabdf");
    app.prefs(shown(prefs("c", "e"), (false, true, false), "garbage"));
    assert_eq!(app.quick(), "eabcdf");
    let mut frequent = prefs("c", "e");
    frequent.frequent = vec![("com.x.g".into(), 2)];
    app.prefs(shown(frequent, (false, false, true), STANDARD));
    assert_eq!(app.quick(), "gabcde");
    let logged = |line: &str| lines.borrow().iter().any(|seen| seen == line);
    assert!(logged(
        "LAUNCHER_ACTION op=quick_access sources=recent,favorites apps=com.x.e,com.x.c,com.x.a,com.x.b,com.x.d,com.x.f"
    ));
    // A counted launch of h.
    app.prefs(prefs("", "he"));
    assert_eq!(app.quick(), "heabcd");
    // A favourite whose app is gone is not shown, and is back with the app.
    app.prefs(prefs("g", ""));
    app.list("abcdefh");
    assert_eq!(app.quick(), "abcdef");
    app.list("abcdefgh");
    assert_eq!(app.quick(), "gabcde");
    set_debug_sink(None);
}

#[test]
fn focus_follows_its_app_or_keeps_the_slot() {
    let app = start(prefs("c", "e"));
    app.open_grid();
    app.key(Key::RightArrow);
    assert_eq!(app.focus(), (4, 1, 4));
    // e moves to slot 0.
    app.prefs(prefs("", "e"));
    assert_eq!(app.focus(), (4, 0, 4));
    app.key(Key::RightArrow);
    assert_eq!(app.focus(), (4, 1, 0));
    // a leaves the six: the slot stays.
    app.prefs(prefs("cdefgh", ""));
    assert_eq!(app.focus(), (4, 1, 3));
    // All apps focus does not move.
    for _ in 0..2 {
        app.key(Key::DownArrow);
    }
    let all = app.focus();
    assert_eq!(all.0, 5);
    app.prefs(prefs("a", ""));
    assert_eq!(app.focus(), all);
}

#[test]
fn an_open_menu_stays_unless_its_quick_access_card_moves() {
    let app = start(prefs("c", ""));
    app.open_grid();
    // An All apps card: the menu stays, the middle item flips.
    app.key(Key::DownArrow);
    app.hold();
    let owner = app.focus();
    app.prefs(prefs("a", ""));
    assert_eq!((app.ui.get_menu_open(), app.focus()), (true, owner));
    assert_eq!(app.items()[1], "Remove from favorite");
    app.key(Key::Escape);
    // A Quick access card that keeps its slot.
    app.key(Key::UpArrow);
    app.hold();
    app.prefs(prefs("a", "h"));
    assert!(app.ui.get_menu_open());
    // It moves: the menu closes, nothing is sent and the focus follows.
    app.prefs(shown(
        prefs("a", "h"),
        (true, true, false),
        "recent,favorites,frequent",
    ));
    assert!(!app.ui.get_menu_open());
    assert_eq!(app.focus(), (4, 1, 0));
    assert!(app.commands.try_recv().is_err());
}

#[test]
fn a_change_during_the_transition_does_not_disturb_it() {
    let travel = |change: bool| {
        let app = start(prefs("", ""));
        app.ui.invoke_side_menu_clicked(1);
        advance(100);
        app.render();
        if change {
            app.prefs(prefs("", "h"));
        }
        let mut path = Vec::new();
        for _ in 0..6 {
            advance(100);
            app.render();
            path.push(app.ui.get_grid_t());
        }
        assert_eq!(path[5], 1.0);
        if change {
            assert_eq!(app.quick(), "habcde");
            // Focus followed app a to slot 1; Home starts at slot 0 again.
            assert_eq!(app.focus(), (4, 1, 0));
            app.key(Key::Home);
            assert_eq!(
                (app.ui.get_focus_zone(), app.ui.get_focused_index()),
                (3, 7)
            );
        }
        path
    };
    let plain = std::thread::spawn(move || travel(false)).join().unwrap();
    let changed = std::thread::spawn(move || travel(true)).join().unwrap();
    assert_eq!(plain, changed);
}

#[test]
fn an_ok_held_while_the_app_changes_launches_nothing() {
    let app = start(prefs("", "e"));
    app.key(Key::RightArrow);
    app.press(Key::Return);
    // a leaves the six: another app is in the focused slot.
    app.prefs(prefs("cdefgh", ""));
    app.release(Key::Return);
    assert!(app.commands.try_recv().is_err());
}

/// Home slot 1, Apps, Back: the focus is on Home slot 1 again.
#[test]
fn back_from_the_grid_returns_to_the_same_home_slot() {
    let app = start(prefs("", "e"));
    assert_eq!(app.quick(), "eabcdf");
    app.key(Key::RightArrow);
    assert_eq!(app.focus().2, 0);
    app.open_grid();
    app.key(Key::Escape);
    advance(800);
    assert_eq!(
        (app.ui.get_focus_zone(), app.ui.get_focused_index()),
        (3, 0)
    );
}

#[test]
fn a_favorite_save_is_logged_for_a_pick_and_when_it_changes() {
    let lines = Rc::new(RefCell::new(Vec::new()));
    set_debug_sink(Some(DebugSink {
        enabled: Rc::new(Cell::new(true)),
        lines: lines.clone(),
    }));
    let app = start(prefs("", ""));
    let report = |saved| {
        let mut next = prefs("a", "");
        next.favorite_save = Some(saved);
        app.prefs(next);
    };
    let logged = || -> Vec<String> {
        let lines = lines.borrow();
        let saves = lines
            .iter()
            .filter_map(|l| l.split_once("op=favorite_save "));
        saves.map(|(_, result)| result.into()).collect()
    };
    // The read at start is no pick.
    report(true);
    assert_eq!(logged(), [""; 0]);
    app.open_grid();
    app.hold();
    app.key(Key::DownArrow);
    app.key(Key::Return);
    report(false);
    report(false);
    report(true);
    assert_eq!(logged(), ["result=failed", "result=ok"]);
    set_debug_sink(None);
}
