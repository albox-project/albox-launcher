#![cfg(feature = "renderer-software")]
use albox_launcher::controller;
use albox_launcher::dispatcher::{Command, Operation, Update};
use albox_launcher::model::catalog_tiles;
use albox_launcher::MainWindow;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Key, Platform, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, Model};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static FAKE_TIME_MS: AtomicU64 = AtomicU64::new(0);
fn settle() {
    FAKE_TIME_MS.fetch_add(400, Ordering::SeqCst);
    slint::platform::update_timers_and_animations();
}

struct TestPlatform(Rc<MinimalSoftwareWindow>);
impl Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(FAKE_TIME_MS.load(Ordering::SeqCst))
    }
}
#[test]
fn dispatcher_menu_and_failure_toast() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
    window.set_size(slint::PhysicalSize::new(1280, 720));
    let ui = MainWindow::new().unwrap();
    ui.show().unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel::<Command>(8);
    let h = controller::wire_window(&ui, tx);
    h.apply(
        &ui,
        Update::Snapshot {
            tiles: catalog_tiles(&serde_json::json!([
                {"id":"com.albox.app.one","name":"One"}, {"id":"com.albox.app.two","name":"Two"}
            ]))
            .unwrap(),
            running: HashSet::new(),
        },
    );
    window.dispatch_event(WindowEvent::KeyPressed {
        text: Key::RightArrow.into(),
    });
    assert_eq!(ui.get_focused_index(), 1);
    settle();
    window.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Return.into(),
    });
    window.dispatch_event(WindowEvent::KeyReleased {
        text: Key::Return.into(),
    });
    let cmd = rx.try_recv().unwrap();
    assert_eq!(cmd.op, Operation::Launch);
    assert_eq!(cmd.id, "com.albox.app.two");
    h.apply(
        &ui,
        Update::Result {
            op: cmd.op,
            id: cmd.id,
            ok: false,
        },
    );
    assert!(ui.get_toast().contains("Failed"));
    ui.invoke_side_menu_clicked(1);
    ui.invoke_tile_context_menu(1);
    assert_eq!(ui.get_menu_items().row_count(), 3);
    ui.invoke_menu_clicked(1);
    assert_eq!(rx.try_recv().unwrap().op, Operation::AddFavorite);
    ui.invoke_tile_context_menu(1);
    ui.invoke_menu_clicked(2);
    assert!(
        rx.try_recv().is_err(),
        "Stop of a stopped app sends nothing"
    );
    println!("SECOND_APP_TILE PASS");
}

#[test]
fn full_notification_queue_preserves_catalog_running_and_control_reply() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
    window.set_size(slint::PhysicalSize::new(1280, 720));
    let ui = MainWindow::new().unwrap();
    ui.show().unwrap();
    let (cmd, _commands) = std::sync::mpsc::sync_channel::<Command>(1);
    let handles = controller::wire_window(&ui, cmd);
    // Capacity one models a stalled UI. The broker worker must wait; it may
    // not silently discard the running update or the control acknowledgement.
    let (updates, receiver) = std::sync::mpsc::sync_channel(1);
    let tiles =
        catalog_tiles(&serde_json::json!([{"id":"com.albox.app.one","name":"One"}])).unwrap();
    assert!(controller::enqueue_update(
        &updates,
        Update::Snapshot {
            tiles,
            running: HashSet::new()
        }
    ));
    let worker = std::thread::spawn(move || {
        assert!(controller::enqueue_update(
            &updates,
            Update::Running(HashSet::from(["com.albox.app.one".into()]))
        ));
        assert!(controller::enqueue_update(
            &updates,
            Update::Result {
                op: Operation::Launch,
                id: "com.albox.app.one".into(),
                ok: false,
            }
        ));
    });
    let first = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
    handles.apply(&ui, first);
    assert_eq!(
        handles.tiles.borrow().len(),
        1,
        "catalog snapshot must survive a full queue"
    );
    let second = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
    handles.apply(&ui, second);
    assert!(
        handles.running.borrow().contains("com.albox.app.one"),
        "running event must survive overflow"
    );
    let third = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
    handles.apply(&ui, third);
    assert!(
        ui.get_toast().contains("Failed"),
        "refused broker result must remain visible"
    );
    worker.join().unwrap();
}

#[test]
fn normal_results_show_no_message() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
    window.set_size(slint::PhysicalSize::new(1280, 720));
    let ui = MainWindow::new().unwrap();
    ui.show().unwrap();
    let (tx, _commands) = std::sync::mpsc::sync_channel::<Command>(8);
    let h = controller::wire_window(&ui, tx);
    h.apply(
        &ui,
        Update::Snapshot {
            tiles: catalog_tiles(&serde_json::json!([{"id":"com.albox.app.one","name":"One"}]))
                .unwrap(),
            running: HashSet::new(),
        },
    );
    let result = |op, ok| {
        h.apply(
            &ui,
            Update::Result {
                op,
                id: "com.albox.app.one".into(),
                ok,
            },
        )
    };
    let failed = "Failed com.albox.app.one";
    assert_eq!(ui.get_toast(), "");

    result(Operation::Launch, true);
    assert_eq!(ui.get_toast(), "", "successful start");

    h.apply(
        &ui,
        Update::Running(HashSet::from(["com.albox.app.one".into()])),
    );
    h.apply(&ui, Update::Running(HashSet::new()));
    assert_eq!(ui.get_toast(), "", "exit");

    result(Operation::Stop, true);
    assert_eq!(ui.get_toast(), "", "successful stop");

    result(Operation::Launch, false);
    assert_eq!(ui.get_toast(), failed, "failed start");

    ui.set_toast("".into());
    result(Operation::Stop, false);
    assert_eq!(ui.get_toast(), failed, "failed stop");

    result(Operation::Stop, true);
    assert_eq!(ui.get_toast(), "", "retry clears its own failure");

    ui.set_toast("Failed com.albox.app.two".into());
    result(Operation::Launch, true);
    assert_eq!(
        ui.get_toast(),
        "Failed com.albox.app.two",
        "another app's failure stays"
    );

    ui.set_toast("".into());
    h.apply(&ui, Update::Unavailable);
    assert_eq!(ui.get_toast(), "Dispatcher unavailable");
}
