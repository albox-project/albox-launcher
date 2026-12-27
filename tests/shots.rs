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
use slint::private_unstable_api::re_exports::{
    BasicBorderRectangle, BorderRectangle, Clip, ClippedImage, ComplexText, Empty, FocusScope,
    ImageItem, ItemRc, Layer, LogicalPoint, Opacity, Rectangle, SimpleText, TouchArea, WindowInner,
};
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
/// What an item of the tree is; `None` for an item that paints and clips nothing.
fn kind(item: &ItemRc) -> Option<String> {
    Some(if let Some(i) = item.downcast::<Layer>() {
        let hint = Layer::FIELD_OFFSETS.cache_rendering_hint();
        format!("Layer cache={}", hint.apply_pin(i.as_pin_ref()).get())
    } else if let Some(i) = item.downcast::<Opacity>() {
        let opacity = Opacity::FIELD_OFFSETS.opacity();
        format!("Opacity {:.3}", opacity.apply_pin(i.as_pin_ref()).get())
    } else if let Some(i) = item.downcast::<Clip>() {
        let clip = Clip::FIELD_OFFSETS.clip();
        format!("Clip {}", clip.apply_pin(i.as_pin_ref()).get())
    } else if item.downcast::<Rectangle>().is_some() {
        "Rectangle".into()
    } else if item.downcast::<BasicBorderRectangle>().is_some() {
        "BasicBorderRectangle".into()
    } else if item.downcast::<BorderRectangle>().is_some() {
        "BorderRectangle".into()
    } else if item.downcast::<ImageItem>().is_some() {
        "Image".into()
    } else if item.downcast::<ClippedImage>().is_some() {
        "ClippedImage".into()
    } else if let Some(i) = item.downcast::<SimpleText>() {
        let text = SimpleText::FIELD_OFFSETS.text();
        format!("Text {:?}", text.apply_pin(i.as_pin_ref()).get())
    } else if let Some(i) = item.downcast::<ComplexText>() {
        let text = ComplexText::FIELD_OFFSETS.text();
        format!("ComplexText {:?}", text.apply_pin(i.as_pin_ref()).get())
    } else if item.downcast::<TouchArea>().is_some() {
        "TouchArea".into()
    } else if item.downcast::<FocusScope>().is_some() {
        "FocusScope".into()
    } else if item.downcast::<Empty>().is_some() {
        return None;
    } else {
        "Other".into()
    })
}
/// The item tree, pre-order: depth, kind, window position, size, visibility.
fn tree(item: ItemRc, depth: usize, out: &mut String) {
    let mut below = depth;
    if let Some(kind) = kind(&item) {
        let at = item.map_to_window(LogicalPoint::default());
        let size = item.geometry().size;
        out.push_str(&format!(
            "{depth} {kind} at {:.3},{:.3} size {:.3}x{:.3} visible={}\n",
            at.x,
            at.y,
            size.width,
            size.height,
            item.is_visible()
        ));
        below += 1;
    }
    let mut child = item.first_child();
    while let Some(c) = child {
        child = c.next_sibling();
        tree(c, below, out);
    }
}
fn shot(w: &Rc<MinimalSoftwareWindow>, ui: &MainWindow, n: &str) {
    // The wall clock must not show in a render that is compared between builds.
    ui.set_clock_text("9:41".into());
    ui.set_date_text("Sat 26 Dec".into());
    slint::platform::update_timers_and_animations();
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
    let mut items = String::new();
    let root = ItemRc::new_root(WindowInner::from_pub(ui.window()).component());
    tree(root, 0, &mut items);
    let path = format!("{}/{n}.tree", std::env::var("SHOTS").unwrap());
    std::fs::write(path, items).unwrap();
}
/// Writes renders and item trees for review when `SHOTS` names a directory.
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
    shot(&w, &ui, "1-home-app-a");
    k(Key::RightArrow);
    adv(16);
    shot(&w, &ui, "2-right-16ms");
    adv(400);
    k(Key::UpArrow);
    adv(400);
    shot(&w, &ui, "3-widget");
    k(Key::Return);
    adv(400);
    shot(&w, &ui, "4-widget-ok");
    k(Key::Escape);
    adv(400);
    k(Key::UpArrow);
    adv(400);
    shot(&w, &ui, "5-menu-button");
    k(Key::Return);
    adv(500);
    shot(&w, &ui, "6-drawer");
    k(Key::DownArrow);
    k(Key::Return);
    adv(240);
    shot(&w, &ui, "7-grid-mid");
    adv(600);
    shot(&w, &ui, "8-grid");
    k(Key::DownArrow);
    adv(400);
    shot(&w, &ui, "9-grid-row2");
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
    shot(&w, &ui, "14-home-badges");
    ui.invoke_side_menu_clicked(1);
    adv(600);
    let menu = |name: &str| {
        adv(400);
        w.dispatch_event(WindowEvent::KeyPressed {
            text: Key::Return.into(),
        });
        adv(controller::HOLD_MS + 1);
        shot(&w, &ui, name);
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
    shot(&w, &ui, "home-focus-1720x1440");

    // Frames during the motions.
    w.set_size(slint::PhysicalSize::new(1920, 1080));
    let home = || {
        k(Key::Home);
        adv(600);
    };
    let steps = |name: &str, step: u64, count: u64| {
        for i in 1..=count {
            adv(step);
            shot(&w, &ui, &format!("{name}-{}", i * step));
        }
    };
    home();
    ui.invoke_side_menu_clicked(1);
    steps("15-open", 60, 7);
    adv(600);
    k(Key::Escape);
    steps("16-close", 120, 3);
    home();
    ui.invoke_side_menu_clicked(1);
    adv(200);
    k(Key::Escape);
    adv(100);
    shot(&w, &ui, "17-reverse-100");
    home();
    k(Key::Menu);
    adv(170);
    shot(&w, &ui, "18-drawer-mid");
    k(Key::Escape);
    adv(600);
    home();
    ui.set_toast("Toast".into());
    shot(&w, &ui, "19-toast");
    ui.set_toast("".into());

    w.set_size(slint::PhysicalSize::new(1280, 720));
    home();
    shot(&w, &ui, "20-home-1280x720");
    ui.invoke_side_menu_clicked(1);
    adv(240);
    shot(&w, &ui, "21-grid-mid-1280x720");
}
