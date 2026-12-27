#![cfg(feature = "renderer-software")]
use albox_ipc::{
    recv_message, send_message, Deadline, Kind, Message, MAX_REPLY_LEN, MAX_REQUEST_LEN,
};
use albox_launcher::controller;
use albox_launcher::dispatcher::{self, Operation, Update};
use albox_launcher::MainWindow;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Key, Platform, WindowAdapter, WindowEvent};
use slint::ComponentHandle;
use std::rc::Rc;

struct TestPlatform(Rc<MinimalSoftwareWindow>);
impl Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}
use serde_json::json;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

fn receive(sock: &UnixStream) -> Message {
    recv_message(
        sock,
        MAX_REQUEST_LEN,
        Deadline::after(Duration::from_secs(3)),
    )
    .unwrap()
    .message
}
fn reply(sock: &UnixStream, request: &Message, payload: serde_json::Value) {
    let mut message = Message::new(Kind::Reply, request.id, &request.op, payload);
    message.from = Some(
        match request.op.as_str() {
            "hello" => "com.albox.ipc-broker",
            "get" | "set" => "com.albox.system.registry",
            _ => "com.albox.system.dispatcher",
        }
        .into(),
    );
    send_message(
        sock,
        message,
        MAX_REPLY_LEN,
        None,
        Deadline::after(Duration::from_secs(2)),
    )
    .unwrap();
}
fn next(rx: &Receiver<Update>) -> Update {
    rx.recv_timeout(Duration::from_secs(4)).unwrap()
}
fn refuse(sock: &UnixStream, request: &Message, from: &str, code: &str) {
    let mut error = Message::new(
        Kind::Error,
        request.id,
        &request.op,
        json!({"code":code,"message":"denied"}),
    );
    error.from = Some(from.into());
    send_message(
        sock,
        error,
        MAX_REPLY_LEN,
        None,
        Deadline::after(Duration::from_secs(2)),
    )
    .unwrap();
}
/// The favourites read of a new connection.
fn favorites_get(sock: &UnixStream, value: Option<&str>) {
    let get = receive(sock);
    assert_eq!(get.op, "get");
    assert_eq!(get.to.as_deref(), Some("com.albox.system.registry"));
    assert_eq!(get.payload, json!({"key":"launcher.apps.favorites"}));
    match value {
        Some(value) => reply(sock, &get, json!({ "value": value })),
        None => refuse(sock, &get, "com.albox.system.registry", "unknown_key"),
    }
}
fn handshake(sock: &UnixStream, seq: u64) {
    hello(sock);
    favorites_get(sock, Some("com.albox.app.first"));
    catalog(sock, seq);
}
fn hello(sock: &UnixStream) {
    let hello = receive(sock);
    assert_eq!(hello.op, "hello");
    assert_eq!(hello.payload, json!({"id":"com.albox.app.launcher"}));
    reply(sock, &hello, json!({}));
}
fn catalog(sock: &UnixStream, seq: u64) {
    let snapshot = receive(sock);
    assert_eq!(snapshot.op, "snapshot");
    assert_eq!(snapshot.payload, json!({}));
    reply(
        sock,
        &snapshot,
        json!({"apps":[
        {"id":"com.albox.app.second","name":"Second","icon":"S"},
        {"id":"com.albox.app.launcher","name":"Launcher"},
        {"id":"com.albox.app.first","name":"First","icon":"F"}
    ], "running":["com.albox.app.launcher"], "cursor":{"epoch":7,"seq":seq}}),
    );
    let subscribe = receive(sock);
    assert_eq!(subscribe.op, "subscribe");
    assert_eq!(subscribe.payload, json!({"epoch":7,"seq":seq}));
    reply(sock, &subscribe, json!({"cursor":{"epoch":7,"seq":seq}}));
}
#[test]
fn fake_broker_controls_failure_reconnect_and_gap() {
    let dir = std::env::temp_dir().join(format!("albox-dispatcher-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("broker.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        let (sock, _) = listener.accept().unwrap();
        handshake(&sock, 0);
        for (op, ok) in [("launch", true), ("stop", false)] {
            let request = receive(&sock);
            assert_eq!(request.op, op);
            assert_eq!(request.payload, json!({"id":"com.albox.app.second"}));
            if ok {
                reply(&sock, &request, json!({"id":"com.albox.app.second"}));
            } else {
                refuse(&sock, &request, "com.albox.system.dispatcher", "refused");
            }
        }
        let set = receive(&sock);
        assert_eq!(set.op, "set");
        assert_eq!(set.to.as_deref(), Some("com.albox.system.registry"));
        assert_eq!(
            set.payload,
            json!({"key":"launcher.apps.favorites","value":"com.albox.app.first,com.albox.app.second"})
        );
        reply(&sock, &set, json!({}));
        let mut forged = Message::new(
            Kind::Event,
            0,
            "app_state",
            json!({"epoch":7,"seq":1,"data":{"type":"started","id":"com.albox.app.second"}}),
        );
        forged.from = Some("com.albox.app.attacker".into());
        send_message(
            &sock,
            forged,
            MAX_REPLY_LEN,
            None,
            Deadline::after(Duration::from_secs(2)),
        )
        .unwrap();
        let mut replay = Message::new(
            Kind::Event,
            0,
            "app_state",
            json!({"epoch":7,"seq":1,"data":{"type":"started","id":"com.albox.app.second"}}),
        );
        replay.from = Some("com.albox.system.dispatcher".into());
        send_message(
            &sock,
            replay,
            MAX_REPLY_LEN,
            None,
            Deadline::after(Duration::from_secs(2)),
        )
        .unwrap();
        let mut gap = Message::new(Kind::Event, 0, "app_state_gap", json!({"epoch":7,"seq":10}));
        gap.from = Some("com.albox.system.dispatcher".into());
        send_message(
            &sock,
            gap,
            MAX_REPLY_LEN,
            None,
            Deadline::after(Duration::from_secs(2)),
        )
        .unwrap();
        let snapshot = receive(&sock);
        assert_eq!(snapshot.op, "snapshot");
        reply(
            &sock,
            &snapshot,
            json!({"apps":[{"id":"com.albox.app.first","name":"First"},{"id":"com.albox.app.second","name":"Second"}],"running":[],"cursor":{"epoch":7,"seq":10}}),
        );
        let subscribe = receive(&sock);
        assert_eq!(subscribe.op, "subscribe");
        assert_eq!(subscribe.payload, json!({"epoch":7,"seq":10}));
        reply(&sock, &subscribe, json!({"cursor":{"epoch":7,"seq":10}}));
        let mut changed = Message::new(
            Kind::Event,
            0,
            "app_state",
            json!({"epoch":7,"seq":11,"data":{"type":"apps_changed"}}),
        );
        changed.from = Some("com.albox.system.dispatcher".into());
        send_message(
            &sock,
            changed,
            MAX_REPLY_LEN,
            None,
            Deadline::after(Duration::from_secs(2)),
        )
        .unwrap();
        let snapshot = receive(&sock);
        assert_eq!(snapshot.op, "snapshot");
        reply(
            &sock,
            &snapshot,
            json!({"apps":[{"id":"org.example.vendor","name":"Vendor"}],"running":[],"cursor":{"epoch":7,"seq":11}}),
        );
        let subscribe = receive(&sock);
        assert_eq!(subscribe.op, "subscribe");
        reply(&sock, &subscribe, json!({"cursor":{"epoch":7,"seq":11}}));
        drop(sock);
        let (sock, _) = listener.accept().unwrap();
        handshake(&sock, 11);
        std::thread::sleep(Duration::from_millis(250));
    });
    let (tx, rx) = mpsc::channel();
    let commands = dispatcher::spawn(socket, move |u| {
        tx.send(u).unwrap();
    });
    let Update::Favorites { ids, saved } = next(&rx) else {
        panic!("the favourites come before the first snapshot")
    };
    assert_eq!(
        (ids, saved),
        (vec!["com.albox.app.first".to_string()], true)
    );
    let Update::Snapshot { tiles, running } = next(&rx) else {
        panic!("missing catalog")
    };
    assert_eq!(
        tiles.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        ["com.albox.app.first", "com.albox.app.second"]
    );
    assert!(running.contains("com.albox.app.launcher"));
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
    window.set_size(slint::PhysicalSize::new(1280, 720));
    let ui = MainWindow::new().unwrap();
    ui.show().unwrap();
    let handles = controller::wire_window(&ui, commands);
    handles.apply(
        &ui,
        Update::Snapshot {
            tiles: tiles.clone(),
            running,
        },
    );
    window.dispatch_event(WindowEvent::KeyPressed {
        text: Key::RightArrow.into(),
    });
    assert_eq!(ui.get_focused_index(), 1);
    window.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Return.into(),
    });
    window.dispatch_event(WindowEvent::KeyReleased {
        text: Key::Return.into(),
    });
    let control = |op: Operation, ok: bool| {
        let result = next(&rx);
        let Update::Result {
            op: result_op,
            id,
            ok: result_ok,
        } = result
        else {
            panic!("missing control result: {result:?}")
        };
        assert_eq!(
            (result_op, id.as_str(), result_ok),
            (op, tiles[1].id.as_str(), ok)
        );
        handles.apply(
            &ui,
            Update::Result {
                op: result_op,
                id,
                ok: result_ok,
            },
        );
    };
    control(Operation::Launch, true);
    handles.apply(
        &ui,
        Update::Running([tiles[1].id.clone()].into_iter().collect()),
    );
    ui.invoke_side_menu_clicked(1);
    ui.invoke_tile_context_menu(1);
    ui.invoke_menu_clicked(2);
    control(Operation::Stop, false);
    ui.invoke_tile_context_menu(1);
    ui.invoke_menu_clicked(1);
    let Update::Favorites { ids, saved } = next(&rx) else {
        panic!("missing saved favourites")
    };
    assert_eq!(
        (ids.join(","), saved),
        ("com.albox.app.first,com.albox.app.second".to_string(), true)
    );
    println!("SECOND_APP_TILE PASS");
    let Update::Running(running) = next(&rx) else {
        panic!("missing contiguous replay")
    };
    assert!(running.contains("com.albox.app.second"));
    assert!(matches!(next(&rx), Update::Snapshot { .. }));
    let Update::Snapshot { tiles, .. } = next(&rx) else {
        panic!("missing tiles of the changed apps")
    };
    assert_eq!(
        tiles.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        ["org.example.vendor"]
    );
    assert!(matches!(next(&rx), Update::Unavailable));
    assert!(matches!(next(&rx), Update::Favorites { saved: true, .. }));
    assert!(matches!(next(&rx), Update::Snapshot { .. }));
    server.join().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    println!("LAUNCHER_DISPATCHER_ONLY PASS");
}

/// One launcher connection to a fake broker on a new socket.
fn serve(
    name: &str,
    server: impl FnOnce(&UnixStream) + Send + 'static,
) -> (
    mpsc::SyncSender<dispatcher::Command>,
    Receiver<Update>,
    std::thread::JoinHandle<()>,
) {
    launcher(name, |listener| server(&listener.accept().unwrap().0))
}

#[test]
fn favorites_survive_a_restart_and_a_missing_registry_and_stop_may_take_long() {
    let command = |op| dispatcher::Command {
        op,
        id: "com.albox.app.second".into(),
    };
    let favorites = |rx: &Receiver<Update>| match next(rx) {
        Update::Favorites { ids, saved } => (ids.join(","), saved),
        other => panic!("no favourites: {other:?}"),
    };
    let answer = |sock: &UnixStream, op: &str| {
        let request = receive(sock);
        assert_eq!(request.op, op);
        reply(sock, &request, json!({"id":"com.albox.app.second"}));
    };

    // No key in the registry: the favourites last for the session.
    let (commands, rx, server) = serve("nokey", move |sock| {
        hello(sock);
        favorites_get(sock, None);
        catalog(sock, 0);
        // Still no key: read again, and nothing is saved.
        favorites_get(sock, None);
        answer(sock, "launch");
        // Longer than every other request waits.
        let stop = receive(sock);
        assert_eq!(stop.op, "stop");
        std::thread::sleep(Duration::from_millis(1000));
        reply(sock, &stop, json!({"id":"com.albox.app.second"}));
        answer(sock, "launch");
    });
    assert_eq!(favorites(&rx), (String::new(), false));
    assert!(matches!(next(&rx), Update::Snapshot { .. }));
    commands.send(command(Operation::AddFavorite)).unwrap();
    assert_eq!(favorites(&rx), ("com.albox.app.second".into(), false));
    for op in [Operation::Launch, Operation::Stop, Operation::Launch] {
        commands.send(command(op)).unwrap();
        let result = next(&rx);
        assert!(
            matches!(result, Update::Result { ok: true, op: got, .. } if got == op),
            "{result:?}"
        );
    }
    server.join().unwrap();

    // A save, then a new launcher reads what was stored.
    let stored = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let keep = stored.clone();
    let (commands, rx, server) = serve("save", move |sock| {
        handshake(sock, 0);
        let set = receive(sock);
        *keep.lock().unwrap() = set.payload["value"].as_str().unwrap().into();
        reply(sock, &set, json!({}));
    });
    assert_eq!(favorites(&rx), ("com.albox.app.first".into(), true));
    assert!(matches!(next(&rx), Update::Snapshot { .. }));
    commands.send(command(Operation::AddFavorite)).unwrap();
    let both = "com.albox.app.first,com.albox.app.second";
    assert_eq!(favorites(&rx), (both.into(), true));
    server.join().unwrap();
    let value = stored.lock().unwrap().clone();
    let (_commands, rx, server) = serve("restart", move |sock| {
        hello(sock);
        favorites_get(sock, Some(&value));
        catalog(sock, 0);
    });
    assert_eq!(favorites(&rx), (both.into(), true));
    server.join().unwrap();
}

/// A listening fake broker and the launcher's dispatcher thread on it.
fn launcher(
    name: &str,
    server: impl FnOnce(UnixListener) + Send + 'static,
) -> (
    mpsc::SyncSender<dispatcher::Command>,
    Receiver<Update>,
    std::thread::JoinHandle<()>,
) {
    let dir = std::env::temp_dir().join(format!("albox-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("broker.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        server(listener);
        std::fs::remove_dir_all(dir).unwrap();
    });
    let (tx, rx) = mpsc::channel();
    let commands = dispatcher::spawn(socket, move |u| {
        let _ = tx.send(u);
    });
    (commands, rx, server)
}
fn pick(commands: &mpsc::SyncSender<dispatcher::Command>, op: Operation, id: &str) {
    commands
        .send(dispatcher::Command { op, id: id.into() })
        .unwrap();
}
/// The next favourites update, snapshots and the like skipped.
fn next_favorites(rx: &Receiver<Update>) -> (String, bool) {
    // A lost server makes the launcher report `Unavailable` for ever.
    let end = Instant::now() + Duration::from_secs(8);
    while Instant::now() < end {
        if let Update::Favorites { ids, saved } = next(rx) {
            return (ids.join(","), saved);
        }
    }
    panic!("no favourites update");
}
fn stored(sock: &UnixStream, value: &str) {
    let set = receive(sock);
    assert_eq!(set.op, "set");
    assert_eq!(set.payload["value"], json!(value));
    reply(sock, &set, json!({}));
}
fn not_up(sock: &UnixStream) {
    let get = receive(sock);
    assert_eq!(get.op, "get");
    refuse(sock, &get, "com.albox.ipc-broker", "target_unavailable");
}

const FIRST: &str = "com.albox.app.first";
const SECOND: &str = "com.albox.app.second";
const BOTH: &str = "com.albox.app.first,com.albox.app.second";

/// A failed read at connect must not let the next save erase the stored list.
#[test]
fn a_save_after_a_failed_read_keeps_the_stored_favourites() {
    let (commands, rx, server) = launcher("late", |listener| {
        // An earlier connection had read the list; this one's read fails.
        let (sock, _) = listener.accept().unwrap();
        handshake(&sock, 0);
        drop(sock);
        let (sock, _) = listener.accept().unwrap();
        hello(&sock);
        not_up(&sock);
        catalog(&sock, 0);
        // The registry is up when the first pick is saved, and holds `first`.
        favorites_get(&sock, Some(FIRST));
        stored(&sock, BOTH);
    });
    assert_eq!(next_favorites(&rx), (FIRST.into(), true));
    assert_eq!(next_favorites(&rx), (FIRST.into(), false));
    pick(&commands, Operation::AddFavorite, SECOND);
    assert_eq!(next_favorites(&rx), (BOTH.into(), true));
    server.join().unwrap();
}

/// A pick made while the registry does not answer is kept and saved later, over
/// what is stored.
#[test]
fn an_unsaved_pick_is_saved_over_the_stored_list() {
    let (commands, rx, server) = launcher("unsaved", |listener| {
        let (sock, _) = listener.accept().unwrap();
        hello(&sock);
        not_up(&sock);
        catalog(&sock, 0);
        not_up(&sock);
        // Nothing is saved without a read: the launch is the next request.
        let request = receive(&sock);
        assert_eq!(request.op, "launch");
        reply(&sock, &request, json!({ "id": SECOND }));
        drop(sock);
        let (sock, _) = listener.accept().unwrap();
        hello(&sock);
        favorites_get(&sock, Some(FIRST));
        stored(&sock, BOTH);
        catalog(&sock, 0);
    });
    assert_eq!(next_favorites(&rx), (String::new(), false));
    pick(&commands, Operation::AddFavorite, SECOND);
    assert_eq!(next_favorites(&rx), (SECOND.into(), false));
    pick(&commands, Operation::Launch, SECOND);
    assert_eq!(next_favorites(&rx), (BOTH.into(), true));
    server.join().unwrap();
}

/// A save cut off by the connection, and a pick made while disconnected.
#[test]
fn picks_at_a_reconnect_are_not_lost() {
    let third = "com.albox.app.third";
    let all = format!("{BOTH},{third}");
    let (go, wait) = mpsc::channel::<()>();
    let expected = all.clone();
    let (commands, rx, server) = launcher("cut", move |listener| {
        let (sock, _) = listener.accept().unwrap();
        handshake(&sock, 0);
        assert_eq!(receive(&sock).op, "set");
        drop(sock);
        wait.recv().unwrap();
        let (sock, _) = listener.accept().unwrap();
        hello(&sock);
        favorites_get(&sock, Some(FIRST));
        stored(&sock, BOTH);
        catalog(&sock, 0);
        stored(&sock, &expected);
    });
    assert_eq!(next_favorites(&rx), (FIRST.into(), true));
    pick(&commands, Operation::AddFavorite, SECOND);
    assert_eq!(next_favorites(&rx), (BOTH.into(), false));
    pick(&commands, Operation::AddFavorite, third);
    go.send(()).unwrap();
    assert_eq!(next_favorites(&rx), (BOTH.into(), true));
    assert_eq!(next_favorites(&rx), (all, true));
    server.join().unwrap();
}

/// Without a registry the session's favourites outlive a reconnect.
#[test]
fn session_favourites_outlive_a_reconnect() {
    let (commands, rx, server) = launcher("session", |listener| {
        let (sock, _) = listener.accept().unwrap();
        hello(&sock);
        favorites_get(&sock, None);
        catalog(&sock, 0);
        favorites_get(&sock, None);
        drop(sock);
        let (sock, _) = listener.accept().unwrap();
        hello(&sock);
        favorites_get(&sock, None);
        catalog(&sock, 0);
    });
    assert_eq!(next_favorites(&rx), (String::new(), false));
    pick(&commands, Operation::AddFavorite, SECOND);
    assert_eq!(next_favorites(&rx), (SECOND.into(), false));
    assert_eq!(next_favorites(&rx), (SECOND.into(), false));
    server.join().unwrap();
}

/// Only well-formed ids are read, and a list too long for one request is not sent.
#[test]
fn the_stored_list_is_validated_and_capped() {
    let long: Vec<String> = (0..150).map(|i| format!("com.albox.app.a{i:08}")).collect();
    let value = format!("{},,no such id,{}", long.join(","), long[0]);
    let (commands, rx, server) = launcher("cap", move |listener| {
        let (sock, _) = listener.accept().unwrap();
        hello(&sock);
        favorites_get(&sock, Some(&value));
        catalog(&sock, 0);
        // No `set`: the launch is the next request.
        let request = receive(&sock);
        assert_eq!(request.op, "launch");
        reply(&sock, &request, json!({ "id": SECOND }));
    });
    assert_eq!(next_favorites(&rx), (long.join(","), true));
    pick(&commands, Operation::AddFavorite, SECOND);
    assert!(!next_favorites(&rx).1);
    pick(&commands, Operation::Launch, SECOND);
    server.join().unwrap();
}
