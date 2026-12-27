#![cfg(feature = "renderer-software")]
use albox_launcher::{
    controller,
    dispatcher::{Command, Prefs, Update},
    model::catalog_tiles,
    MainWindow,
};
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Key, Platform, WindowAdapter, WindowEvent};
use slint::ComponentHandle;
use std::{
    collections::HashSet,
    io::Write,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
static T: AtomicU64 = AtomicU64::new(0);
struct P(Rc<MinimalSoftwareWindow>);
impl Platform for P {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(T.load(Ordering::SeqCst))
    }
}
fn adv(ms: u64) {
    T.fetch_add(ms, Ordering::SeqCst);
    slint::platform::update_timers_and_animations();
}
fn shot(w: &Rc<MinimalSoftwareWindow>, n: &str) {
    let size = w.size();
    let (a, b) = (size.width as usize, size.height as usize);
    let mut px = vec![PremultipliedRgbaColor::default(); a * b];
    w.request_redraw();
    w.draw_if_needed(|r| {
        r.render(&mut px, a);
    });
    let mut f = std::io::BufWriter::new(
        std::fs::File::create(format!("{}/{n}.ppm", std::env::var("SHOTS").unwrap())).unwrap(),
    );
    write!(f, "P6\n{a} {b}\n255\n").unwrap();
    for p in px {
        f.write_all(&[p.red, p.green, p.blue]).unwrap();
    }
}
/// Writes renders for review when `SHOTS` names a directory.
#[test]
fn shots() {
    let Some(dir) = std::env::var_os("SHOTS") else {
        return;
    };
    std::fs::create_dir_all(dir).unwrap();
    let w = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(P(w.clone()))).unwrap();
    let ui = MainWindow::new().unwrap();
    ui.show().unwrap();
    w.set_size(slint::PhysicalSize::new(1920, 1080));
    let (tx, _rx) = std::sync::mpsc::sync_channel::<Command>(8);
    let h = controller::wire_window(&ui, tx);
    let apps: Vec<_> = (b'A'..=b'T').map(|c| serde_json::json!({"id": format!("com.x.{}", c as char), "name": format!("App {}", c as char)})).collect();
    h.apply(
        &ui,
        Update::Snapshot {
            tiles: catalog_tiles(&serde_json::Value::Array(apps)).unwrap(),
            running: HashSet::new(),
        },
    );
    adv(1500);
    adv(500);
    let k = |t: Key| {
        w.dispatch_event(WindowEvent::KeyPressed { text: t.into() });
        w.dispatch_event(WindowEvent::KeyReleased { text: t.into() });
    };
    shot(&w, "1-home-app-a");
    k(Key::RightArrow);
    adv(16);
    shot(&w, "2-right-16ms");
    adv(400);
    k(Key::UpArrow);
    adv(400);
    shot(&w, "3-widget");
    k(Key::Return);
    adv(400);
    shot(&w, "4-widget-ok");
    k(Key::Escape);
    adv(400);
    k(Key::UpArrow);
    adv(400);
    shot(&w, "5-menu-button");
    k(Key::Return);
    adv(500);
    shot(&w, "6-drawer");
    k(Key::DownArrow);
    k(Key::Return);
    adv(240);
    shot(&w, "7-grid-mid");
    adv(600);
    shot(&w, "8-grid");
    k(Key::DownArrow);
    adv(400);
    shot(&w, "9-grid-row2");
    // Badges and the action menu: favourites A and B, running A and C.
    let ids = |l: &str| -> Vec<String> { l.chars().map(|c| format!("com.x.{c}")).collect() };
    h.apply(
        &ui,
        Update::Prefs(Prefs {
            favorites: ids("AB"),
            ..Prefs::default()
        }),
    );
    h.apply(&ui, Update::Running(ids("AC").into_iter().collect()));
    k(Key::Home);
    adv(600);
    shot(&w, "14-home-badges");
    ui.invoke_side_menu_clicked(1);
    adv(600);
    let menu = |name: &str| {
        adv(400);
        w.dispatch_event(WindowEvent::KeyPressed {
            text: Key::Return.into(),
        });
        adv(controller::HOLD_MS + 1);
        shot(&w, name);
        w.dispatch_event(WindowEvent::KeyReleased {
            text: Key::Return.into(),
        });
        k(Key::Escape);
        adv(400);
    };
    let go = |keys: &[Key]| {
        for &key in keys {
            k(key);
            adv(400);
        }
    };
    ui.invoke_quick_hovered(0);
    menu("10-menu-quick-favorite");
    go(&[Key::DownArrow, Key::DownArrow]);
    menu("11-menu-all-apps");
    go(&[Key::DownArrow]);
    menu("12-menu-bottom-row-flip");
    go(&[
        Key::RightArrow,
        Key::RightArrow,
        Key::RightArrow,
        Key::RightArrow,
        Key::RightArrow,
    ]);
    menu("13-menu-last-column");

    // App B focused on a non-16:9 window, for the ring seam check.
    k(Key::Home);
    adv(600);
    k(Key::RightArrow);
    adv(400);
    w.set_size(slint::PhysicalSize::new(1720, 1440));
    shot(&w, "home-focus-1720x1440");
}
