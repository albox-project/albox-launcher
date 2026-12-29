#![cfg(feature = "renderer-software")]
use albox_ipc::{
    recv_message, send_message, Deadline, Kind, Message, MAX_REPLY_LEN, MAX_REQUEST_LEN,
};
use albox_launcher::controller;
use albox_launcher::dispatcher::{self, Operation, Prefs, Update};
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
use serde_json::{json, Value};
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
    message.from.clone_from(&request.to);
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
const PREF_KEYS: [&str; 7] = [
    "launcher.quick_access.show_favorites",
    "launcher.quick_access.show_recent",
    "launcher.quick_access.show_frequent",
    "launcher.quick_access.order",
    "launcher.apps.favorites",
    "launcher.apps.recent",
    "launcher.apps.frequent",
];
/// The next request: the registry subscription with all seven keys.
fn subscription(sock: &UnixStream) -> Message {
    let request = receive(sock);
    assert_eq!(request.op, "subscribe");
    assert_eq!(request.to.as_deref(), Some("com.albox.system.registry"));
    assert_eq!(request.payload, json!({ "keys": PREF_KEYS }));
    request
}
/// The subscribe reply: every key with its default at `revision` 1, or the
/// value and revision of `changes` (by key without `launcher.`).
fn snapshot_of(sock: &UnixStream, request: &Message, epoch: u64, changes: &[(&str, Value, i64)]) {
    let rows: Vec<Value> = PREF_KEYS
        .iter()
        .zip([
            json!(true),
            json!(true),
            json!(false),
            json!("favorites,recent,frequent"),
            json!(""),
            json!(""),
            json!(""),
        ])
        .map(|(key, default)| {
            let (value, revision) = changes
                .iter()
                .find(|(name, ..)| *key == format!("launcher.{name}"))
                .map_or((default, 1), |(_, value, revision)| {
                    (value.clone(), *revision)
                });
            json!({"key":key,"value":value,"revision":revision})
        })
        .collect();
    reply(
        sock,
        request,
        json!({"snapshot":rows,"epoch":epoch,"seq":10,"gap":false}),
    );
}
fn registry(sock: &UnixStream, epoch: u64, changes: &[(&str, Value, i64)]) {
    let request = subscription(sock);
    snapshot_of(sock, &request, epoch, changes);
}
/// The registry read of a new connection: the stored favourites, without
/// revisions so that every reply counts.
fn favorites_get(sock: &UnixStream, value: Option<&str>) {
    let request = subscription(sock);
    let row = |value| json!({"key":"launcher.apps.favorites","value":value});
    match value {
        Some(value) => reply(sock, &request, json!({"epoch":3,"snapshot":[row(value)]})),
        None => refuse(sock, &request, "com.albox.system.registry", "unknown_key"),
    }
}
fn handshake(sock: &UnixStream, seq: u64) {
    hello(sock);
    // All three lists are read; no revisions, so every reply counts.
    let request = subscription(sock);
    let row = |key: &str, value: &str| json!({"key":format!("launcher.apps.{key}"),"value":value});
    let rows = [
        row("favorites", "com.albox.app.first"),
        row("recent", ""),
        row("frequent", ""),
    ];
    reply(sock, &request, json!({"epoch":3,"snapshot":rows}));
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
                // The launch is in the history.
                for (key, value) in [
                    ("launcher.apps.recent", "com.albox.app.second"),
                    ("launcher.apps.frequent", "com.albox.app.second=1"),
                ] {
                    let set = receive(&sock);
                    assert_eq!(set.payload, json!({"key":key,"value":value}));
                    reply(&sock, &set, json!({}));
                }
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
    let commands = dispatcher::spawn(socket, Some(unsafe { libc::geteuid() }), move |u| {
        tx.send(u).unwrap();
    });
    assert_eq!(favorites(&rx), ("com.albox.app.first".into(), true));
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
    let history = next_prefs(&rx);
    assert_eq!(history.recent, ["com.albox.app.second"]);
    assert_eq!(history.frequent, [("com.albox.app.second".to_string(), 1)]);
    handles.apply(&ui, Update::Prefs(history));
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
    assert_eq!(
        favorites(&rx),
        ("com.albox.app.first,com.albox.app.second".into(), true)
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
    assert_eq!(favorites(&rx), ("com.albox.app.first".into(), true));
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
        // A launch changes the history, which needs a read too.
        favorites_get(sock, None);
        // Longer than every other request waits.
        let stop = receive(sock);
        assert_eq!(stop.op, "stop");
        std::thread::sleep(Duration::from_millis(1000));
        reply(sock, &stop, json!({"id":"com.albox.app.second"}));
        answer(sock, "launch");
        favorites_get(sock, None);
    });
    assert_eq!(favorites(&rx), (String::new(), false));
    assert!(matches!(next(&rx), Update::Snapshot { .. }));
    commands.send(command(Operation::AddFavorite)).unwrap();
    assert_eq!(favorites(&rx), ("com.albox.app.second".into(), false));
    for op in [Operation::Launch, Operation::Stop, Operation::Launch] {
        commands.send(command(op)).unwrap();
        let result = loop {
            match next(&rx) {
                Update::Prefs(_) => {}
                other => break other,
            }
        };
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
    let commands = dispatcher::spawn(socket, Some(unsafe { libc::geteuid() }), move |u| {
        let _ = tx.send(u);
    });
    (commands, rx, server)
}
fn pick(commands: &mpsc::SyncSender<dispatcher::Command>, op: Operation, id: &str) {
    commands
        .send(dispatcher::Command { op, id: id.into() })
        .unwrap();
}
/// The next preferences, snapshots and the like skipped.
fn next_prefs(rx: &Receiver<Update>) -> Prefs {
    // A lost server makes the launcher report `Unavailable` for ever.
    let end = Instant::now() + Duration::from_secs(8);
    while Instant::now() < end {
        if let Update::Prefs(prefs) = next(rx) {
            return prefs;
        }
    }
    panic!("no preferences update");
}
/// The next favourites read or save.
fn next_favorites(rx: &Receiver<Update>) -> (String, bool) {
    loop {
        let prefs = next_prefs(rx);
        if let Some(saved) = prefs.favorite_save {
            return (prefs.favorites.join(","), saved);
        }
    }
}
/// As `next_favorites`, and it must be the very next update.
fn favorites(rx: &Receiver<Update>) -> (String, bool) {
    match next(rx) {
        Update::Prefs(Prefs {
            favorites,
            favorite_save: Some(saved),
            ..
        }) => (favorites.join(","), saved),
        other => panic!("no favourites: {other:?}"),
    }
}
fn stored(sock: &UnixStream, value: &str) {
    let set = receive(sock);
    assert_eq!(set.op, "set");
    assert_eq!(set.payload["value"], json!(value));
    reply(sock, &set, json!({}));
}
fn not_up(sock: &UnixStream) {
    let request = subscription(sock);
    refuse(sock, &request, "com.albox.ipc-broker", "target_unavailable");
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
        assert_eq!(request.op, "activate");
        reply(&sock, &request, json!({ "id": SECOND }));
        drop(sock);
        let (sock, _) = listener.accept().unwrap();
        hello(&sock);
        favorites_get(&sock, Some(FIRST));
        catalog(&sock, 0);
        stored(&sock, BOTH);
    });
    assert_eq!(next_favorites(&rx), (String::new(), false));
    pick(&commands, Operation::AddFavorite, SECOND);
    assert_eq!(next_favorites(&rx), (SECOND.into(), false));
    pick(&commands, Operation::Activate, SECOND);
    // Read at the reconnect, saved once the app list is in.
    assert_eq!(next_favorites(&rx), (BOTH.into(), false));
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
        // The app list first: a write that drops the connection keeps nothing away.
        catalog(&sock, 0);
        stored(&sock, BOTH);
        stored(&sock, &expected);
    });
    assert_eq!(next_favorites(&rx), (FIRST.into(), true));
    pick(&commands, Operation::AddFavorite, SECOND);
    assert_eq!(next_favorites(&rx), (BOTH.into(), false));
    pick(&commands, Operation::AddFavorite, third);
    go.send(()).unwrap();
    assert_eq!(next_favorites(&rx), (BOTH.into(), false));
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
        assert_eq!(request.op, "activate");
        reply(&sock, &request, json!({ "id": SECOND }));
    });
    assert_eq!(next_favorites(&rx), (long.join(","), true));
    pick(&commands, Operation::AddFavorite, SECOND);
    assert!(!next_favorites(&rx).1);
    pick(&commands, Operation::Activate, SECOND);
    server.join().unwrap();
}

/// `launcher` with another registry check interval.
fn checked(
    name: &str,
    check: Duration,
    server: impl FnOnce(&UnixStream) + Send + 'static,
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
        let (sock, _) = listener.accept().unwrap();
        hello(&sock);
        server(&sock);
        std::fs::remove_dir_all(dir).unwrap();
    });
    let (tx, rx) = mpsc::channel();
    let commands =
        dispatcher::spawn_with_check(socket, check, Some(unsafe { libc::geteuid() }), move |u| {
            let _ = tx.send(u);
        });
    (commands, rx, server)
}
const NEVER: Duration = Duration::from_secs(600);
fn changed(sock: &UnixStream, epoch: u64, name: &str, value: Value, revision: i64) {
    let mut event = Message::new(
        Kind::Event,
        0,
        "changed",
        json!({"epoch":epoch,"seq":11,
            "data":{"key":format!("launcher.{name}"),"value":value,"revision":revision}}),
    );
    event.from = Some("com.albox.system.registry".into());
    send_message(
        sock,
        event,
        MAX_REPLY_LEN,
        None,
        Deadline::after(Duration::from_secs(2)),
    )
    .unwrap();
}
fn accept(sock: &UnixStream, name: &str, value: &str, revision: i64) {
    let set = receive(sock);
    assert_eq!(set.op, "set");
    assert_eq!(
        set.payload,
        json!({"key":format!("launcher.{name}"),"value":value})
    );
    reply(sock, &set, json!({ "revision": revision }));
}
fn deny(sock: &UnixStream, name: &str) {
    let set = receive(sock);
    assert_eq!(set.op, "set");
    assert_eq!(set.payload["key"], json!(format!("launcher.{name}")));
    refuse(sock, &set, "com.albox.ipc-broker", "target_unavailable");
}
fn control(sock: &UnixStream, op: &str, id: &str) {
    let request = receive(sock);
    assert_eq!(request.op, op);
    reply(sock, &request, json!({ "id": id }));
}

#[test]
fn a_changed_setting_arrives_live_and_an_own_write_does_not() {
    let third = "com.albox.app.third";
    let all = format!("{BOTH},{third}");
    let expected = all.clone();
    let (commands, rx, server) = checked("live", NEVER, move |sock| {
        registry(sock, 3, &[("apps.favorites", json!(FIRST), 1)]);
        catalog(sock, 0);
        changed(sock, 3, "quick_access.show_frequent", json!(true), 2);
        changed(sock, 3, "quick_access.show_frequent", json!(true), 2);
        changed(sock, 3, "quick_access.order", json!("garbage"), 2);
        changed(sock, 3, "quick_access.show_favorites", json!(false), 2);
        changed(sock, 3, "quick_access.show_recent", json!(false), 2);
        changed(sock, 3, "quick_access.show_frequent", json!(false), 3);
        accept(sock, "apps.favorites", BOTH, 5);
        accept(sock, "apps.favorites", &expected, 6);
        // The echoes of both writes, the older one first.
        changed(sock, 3, "apps.favorites", json!(BOTH), 5);
        changed(sock, 3, "apps.favorites", json!(expected), 6);
        changed(sock, 3, "quick_access.order", json!("recent"), 3);
        // A refused launch is not counted: the next request is the pick's save.
        let request = receive(sock);
        assert_eq!(request.op, "launch");
        refuse(sock, &request, "com.albox.system.dispatcher", "refused");
        accept(sock, "apps.favorites", BOTH, 7);
        // A value written by someone else replaces the history.
        changed(sock, 3, "apps.recent", json!(SECOND), 2);
        std::thread::sleep(Duration::from_millis(250));
    });
    assert_eq!(favorites(&rx), (FIRST.into(), true));
    assert!(matches!(next(&rx), Update::Snapshot { .. }));
    let flags = |prefs: &Prefs| {
        let c = &prefs.config;
        (c.show_favorites, c.show_recent, c.show_frequent)
    };
    assert_eq!(flags(&next_prefs(&rx)), (true, true, true));
    // The repeated event reports nothing: the next update is the order's.
    assert_eq!(next_prefs(&rx).config.order, "garbage");
    assert_eq!(flags(&next_prefs(&rx)), (false, true, true));
    assert_eq!(flags(&next_prefs(&rx)), (false, false, true));
    assert_eq!(flags(&next_prefs(&rx)), (false, false, false));
    pick(&commands, Operation::AddFavorite, SECOND);
    pick(&commands, Operation::AddFavorite, third);
    assert_eq!(favorites(&rx), (BOTH.into(), true));
    assert_eq!(favorites(&rx), (all.clone(), true));
    let prefs = next_prefs(&rx);
    assert_eq!(
        (prefs.config.order.as_str(), prefs.favorites.join(",")),
        ("recent", all)
    );
    pick(&commands, Operation::Launch, SECOND);
    assert!(matches!(next(&rx), Update::Result { ok: false, .. }));
    pick(&commands, Operation::RemoveFavorite, third);
    assert_eq!(favorites(&rx), (BOTH.into(), true));
    assert_eq!(next_prefs(&rx).recent, [SECOND]);
    server.join().unwrap();
}

#[test]
fn a_restarted_registry_is_subscribed_again() {
    let (_commands, rx, server) = checked("restarted", Duration::from_millis(200), |sock| {
        let stored = [("apps.favorites", json!(FIRST), 7)];
        registry(sock, 3, &stored);
        catalog(sock, 0);
        // Nothing changed: nothing is reported.
        registry(sock, 3, &stored);
        registry(
            sock,
            4,
            &[
                ("apps.favorites", json!(SECOND), 1),
                ("quick_access.order", json!("recent,frequent,favorites"), 1),
            ],
        );
        // An event of another epoch asks for a new subscription at once.
        changed(sock, 5, "quick_access.show_recent", json!(true), 9);
        registry(sock, 5, &[("quick_access.show_recent", json!(false), 1)]);
    });
    assert_eq!(favorites(&rx), (FIRST.into(), true));
    assert!(matches!(next(&rx), Update::Snapshot { .. }));
    let prefs = next_prefs(&rx);
    assert_eq!(prefs.favorites, [SECOND]);
    assert_eq!(prefs.config.order, "recent,frequent,favorites");
    assert!(!next_prefs(&rx).config.show_recent);
    server.join().unwrap();
}

#[test]
fn a_registry_that_is_late_or_silent_keeps_the_connection() {
    let (commands, rx, server) = checked("silent", Duration::from_secs(1), |sock| {
        not_up(sock);
        catalog(sock, 0);
        // No answer to the first check: the same connection goes on.
        subscription(sock);
        control(sock, "launch", SECOND);
        // Not read yet: the history is read before it is saved.
        registry(
            sock,
            3,
            &[
                ("apps.favorites", json!(FIRST), 1),
                ("apps.recent", json!(FIRST), 1),
                ("apps.frequent", json!("com.albox.app.first=4"), 1),
            ],
        );
        accept(
            sock,
            "apps.recent",
            "com.albox.app.second,com.albox.app.first",
            2,
        );
        accept(
            sock,
            "apps.frequent",
            "com.albox.app.first=4,com.albox.app.second=1",
            2,
        );
    });
    assert_eq!(favorites(&rx), (String::new(), false));
    assert!(matches!(next(&rx), Update::Snapshot { .. }));
    // Past the check and its timeout.
    std::thread::sleep(Duration::from_millis(1200));
    pick(&commands, Operation::Launch, SECOND);
    assert!(matches!(next(&rx), Update::Result { ok: true, .. }));
    let prefs = next_prefs(&rx);
    assert_eq!(prefs.favorites, [FIRST]);
    assert_eq!(prefs.recent, [SECOND, FIRST]);
    server.join().unwrap();
}

#[test]
fn failed_writes_are_kept_and_written_over_the_next_read() {
    let (commands, rx, server) = checked("failed", Duration::from_secs(1), |sock| {
        registry(sock, 3, &[("apps.favorites", json!(FIRST), 1)]);
        catalog(sock, 0);
        deny(sock, "apps.favorites");
        control(sock, "launch", FIRST);
        deny(sock, "apps.favorites");
        deny(sock, "apps.recent");
        deny(sock, "apps.frequent");
        // Back, and someone else changed the stored favourites meanwhile.
        let third = "com.albox.app.first,com.albox.app.third";
        registry(sock, 3, &[("apps.favorites", json!(third), 2)]);
        accept(sock, "apps.favorites", &format!("{third},{SECOND}"), 3);
        accept(sock, "apps.recent", FIRST, 2);
        accept(sock, "apps.frequent", "com.albox.app.first=1", 2);
    });
    assert_eq!(favorites(&rx), (FIRST.into(), true));
    assert!(matches!(next(&rx), Update::Snapshot { .. }));
    pick(&commands, Operation::AddFavorite, SECOND);
    assert_eq!(favorites(&rx), (BOTH.into(), false));
    pick(&commands, Operation::Launch, FIRST);
    assert!(matches!(next(&rx), Update::Result { ok: true, .. }));
    let prefs = next_prefs(&rx);
    assert_eq!(prefs.favorite_save, Some(false));
    assert_eq!(prefs.recent, [FIRST]);
    let prefs = next_prefs(&rx);
    assert_eq!(prefs.favorite_save, Some(true));
    assert_eq!(prefs.favorites, [FIRST, "com.albox.app.third", SECOND]);
    assert_eq!(prefs.recent, [FIRST]);
    assert_eq!(prefs.frequent, [(FIRST.to_string(), 1)]);
    server.join().unwrap();
}

#[test]
fn a_value_that_is_not_a_string_is_no_read() {
    let (commands, rx, server) = checked("novalue", NEVER, |sock| {
        registry(sock, 3, &[("apps.favorites", json!(5), 1)]);
        catalog(sock, 0);
        registry(sock, 3, &[("apps.favorites", json!(FIRST), 1)]);
        accept(sock, "apps.favorites", BOTH, 2);
    });
    assert_eq!(favorites(&rx), (String::new(), false));
    assert!(matches!(next(&rx), Update::Snapshot { .. }));
    pick(&commands, Operation::AddFavorite, SECOND);
    assert_eq!(favorites(&rx), (BOTH.into(), true));
    server.join().unwrap();
}

#[test]
fn an_event_of_another_epoch_subscribes_at_once() {
    let (_commands, rx, server) = checked("epoch", NEVER, |sock| {
        registry(sock, 3, &[]);
        catalog(sock, 0);
        changed(sock, 4, "quick_access.show_recent", json!(true), 9);
        registry(sock, 4, &[("quick_access.show_recent", json!(false), 1)]);
    });
    assert_eq!(favorites(&rx), (String::new(), true));
    assert!(matches!(next(&rx), Update::Snapshot { .. }));
    assert!(!next_prefs(&rx).config.show_recent);
    server.join().unwrap();
}

/// A refused count the registry holds after all is not written again.
#[test]
fn a_count_found_stored_is_not_added_again() {
    let (commands, rx, server) = checked("triedset", Duration::from_secs(1), |sock| {
        registry(
            sock,
            3,
            &[("apps.frequent", json!("com.albox.app.first=1"), 1)],
        );
        catalog(sock, 0);
        control(sock, "launch", FIRST);
        accept(sock, "apps.recent", FIRST, 2);
        deny(sock, "apps.frequent");
        registry(
            sock,
            4,
            &[
                ("apps.recent", json!(FIRST), 2),
                ("apps.frequent", json!("com.albox.app.first=2"), 2),
            ],
        );
        control(sock, "launch", SECOND);
        accept(sock, "apps.recent", &format!("{SECOND},{FIRST}"), 3);
        accept(
            sock,
            "apps.frequent",
            "com.albox.app.first=2,com.albox.app.second=1",
            3,
        );
    });
    while !matches!(next(&rx), Update::Snapshot { .. }) {}
    pick(&commands, Operation::Launch, FIRST);
    std::thread::sleep(Duration::from_millis(1400));
    pick(&commands, Operation::Launch, SECOND);
    server.join().unwrap();
}

#[test]
fn a_value_of_the_wrong_type_takes_the_default() {
    let (_commands, rx, server) = checked("types", NEVER, |sock| {
        registry(sock, 3, &[]);
        catalog(sock, 0);
        changed(sock, 3, "quick_access.show_frequent", json!(true), 2);
        changed(sock, 3, "quick_access.show_frequent", json!("yes"), 3);
        changed(sock, 3, "quick_access.show_recent", json!(false), 2);
        changed(sock, 3, "quick_access.show_recent", json!(0), 3);
        changed(sock, 3, "quick_access.order", json!("recent"), 2);
        changed(sock, 3, "quick_access.order", json!(7), 3);
        std::thread::sleep(Duration::from_millis(250));
    });
    while !matches!(next(&rx), Update::Snapshot { .. }) {}
    assert!(next_prefs(&rx).config.show_frequent);
    assert!(!next_prefs(&rx).config.show_frequent);
    assert!(!next_prefs(&rx).config.show_recent);
    assert!(next_prefs(&rx).config.show_recent);
    assert_eq!(next_prefs(&rx).config.order, "recent");
    assert_eq!(next_prefs(&rx).config.order, "favorites,recent,frequent");
    server.join().unwrap();
}

fn launch_first(rx: &Receiver<Update>, commands: &mpsc::SyncSender<dispatcher::Command>) {
    while !matches!(next(rx), Update::Snapshot { .. }) {}
    pick(commands, Operation::Launch, FIRST);
}

/// A count the registry stored just before the connection was lost.
#[test]
fn a_count_stored_before_a_lost_connection_is_not_added_twice() {
    let dir = std::env::temp_dir().join(format!("albox-lostset-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("broker.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        let (sock, _) = listener.accept().unwrap();
        hello(&sock);
        registry(
            &sock,
            3,
            &[("apps.frequent", json!("com.albox.app.first=1"), 1)],
        );
        catalog(&sock, 0);
        control(&sock, "launch", FIRST);
        accept(&sock, "apps.recent", FIRST, 2);
        let set = receive(&sock);
        assert_eq!(set.payload["value"], json!("com.albox.app.first=2"));
        drop(sock);
        let (sock, _) = listener.accept().unwrap();
        hello(&sock);
        registry(
            &sock,
            4,
            &[
                ("apps.recent", json!(FIRST), 2),
                ("apps.frequent", json!("com.albox.app.first=2"), 2),
            ],
        );
        catalog(&sock, 0);
        let again = recv_message(
            &sock,
            MAX_REQUEST_LEN,
            Deadline::after(Duration::from_secs(1)),
        );
        assert!(again.is_err(), "written again");
        std::fs::remove_dir_all(dir).unwrap();
    });
    let (tx, rx) = mpsc::channel();
    let commands =
        dispatcher::spawn_with_check(socket, NEVER, Some(unsafe { libc::geteuid() }), move |u| {
            let _ = tx.send(u);
        });
    launch_first(&rx, &commands);
    server.join().unwrap();
}

/// A write without a reply that was stored, then a refused one.
#[test]
fn a_late_count_and_a_refused_one_are_not_added_twice() {
    let (commands, rx, server) = checked("latecount", Duration::from_secs(3), |sock| {
        registry(
            sock,
            3,
            &[("apps.frequent", json!("com.albox.app.first=1"), 1)],
        );
        catalog(sock, 0);
        control(sock, "launch", FIRST);
        accept(sock, "apps.recent", FIRST, 2);
        // Stored, but no reply within the timeout.
        let set = receive(sock);
        assert_eq!(set.payload["value"], json!("com.albox.app.first=2"));
        control(sock, "launch", FIRST);
        accept(sock, "apps.recent", FIRST, 3);
        deny(sock, "apps.frequent");
        registry(
            sock,
            4,
            &[
                ("apps.recent", json!(FIRST), 3),
                ("apps.frequent", json!("com.albox.app.first=2"), 2),
            ],
        );
        accept(sock, "apps.frequent", "com.albox.app.first=3", 3);
    });
    launch_first(&rx, &commands);
    std::thread::sleep(Duration::from_millis(900));
    pick(&commands, Operation::Launch, FIRST);
    server.join().unwrap();
}

#[test]
fn wrong_broker_uid_reports_unavailable_without_hello() {
    let dir = std::env::temp_dir().join(format!("albox-baduid-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("broker.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        let (sock, _) = listener.accept().unwrap();
        let hello = recv_message(
            &sock,
            MAX_REQUEST_LEN,
            Deadline::after(Duration::from_millis(500)),
        );
        assert!(hello.is_err(), "hello sent despite wrong broker uid");
        drop(sock);
        drop(listener);
        std::fs::remove_dir_all(dir).unwrap();
    });
    let (tx, rx) = mpsc::channel();
    let wrong_uid = unsafe { libc::geteuid() }.wrapping_add(1);
    let _commands = dispatcher::spawn_with_check(socket, NEVER, Some(wrong_uid), move |u| {
        let _ = tx.send(u);
    });
    assert!(matches!(next(&rx), Update::Unavailable));
    server.join().unwrap();
}

#[test]
fn without_a_broker_uid_file_the_broker_is_not_contacted() {
    let dir = std::env::temp_dir().join(format!("albox-nouidfile-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("broker.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let (tx, rx) = mpsc::channel();
    let _commands = dispatcher::spawn_with_check(socket, NEVER, None, move |u| {
        let _ = tx.send(u);
    });
    assert!(matches!(next(&rx), Update::Unavailable));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn broker_restart_recovers_ui_state_and_commands() {
    use albox_ipc::broker::{Broker, BrokerConfig};
    use albox_ipc::BusClient;
    use std::collections::HashSet;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    struct LiveDispatcherState {
        apps: Vec<Value>,
        running: HashSet<String>,
        epoch: u64,
        seq: u64,
        ops_seen: Vec<(String, String)>,
    }

    fn proc_start_time(pid: u32) -> u64 {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        let after = stat.rsplit_once(')').unwrap().1;
        let fields: Vec<&str> = after.split_whitespace().collect();
        fields[19].parse().unwrap()
    }

    fn start_broker(socket: &std::path::Path, id_dir: &std::path::Path, uid: u32) -> Broker {
        let mut cfg = BrokerConfig::new(socket, id_dir);
        cfg.root_uid = uid;
        cfg.trusted_owner = uid;
        Broker::start(cfg).unwrap()
    }

    fn run_live_dispatcher(
        socket: std::path::PathBuf,
        uid: u32,
        state: Arc<Mutex<LiveDispatcherState>>,
        stop: Arc<AtomicBool>,
        ready: Arc<AtomicBool>,
        push_epoch_event: Arc<AtomicBool>,
    ) {
        let mut bus = loop {
            if stop.load(Ordering::Acquire) {
                return;
            }
            match BusClient::connect(
                &socket,
                "com.albox.system.dispatcher",
                Duration::from_millis(200),
                uid,
            ) {
                Ok(b) => break b,
                Err(_) => continue,
            }
        };
        ready.store(true, Ordering::Release);
        let mut subscribers: Vec<String> = Vec::new();
        while !stop.load(Ordering::Acquire) {
            if push_epoch_event.swap(false, Ordering::AcqRel) {
                let (epoch, seq) = {
                    let st = state.lock().unwrap();
                    (st.epoch, st.seq)
                };
                for sub in &subscribers {
                    let _ = bus.send_event(
                        sub,
                        "app_state",
                        json!({
                            "epoch": epoch,
                            "seq": seq,
                            "data": {"type": "exited", "id": "org.example.vendor"}
                        }),
                    );
                }
            }
            let msg = match bus.recv(Duration::from_millis(40)) {
                Ok(m) => m,
                Err(albox_ipc::Error::Timeout) => continue,
                Err(_) => return,
            };
            if msg.kind != Kind::Request {
                continue;
            }
            let from = msg.from.clone().unwrap_or_default();
            match msg.op.as_str() {
                "identify_pid" => {
                    let pid = msg.payload["pid"].as_u64().unwrap() as u32;
                    let start_time = proc_start_time(pid);
                    let _ = bus.reply(
                        &msg,
                        json!({"app_id": "com.albox.app.launcher", "start_time": start_time}),
                    );
                }
                "snapshot" => {
                    let payload = {
                        let st = state.lock().unwrap();
                        let mut running: Vec<String> = st.running.iter().cloned().collect();
                        running.sort();
                        json!({
                            "apps": st.apps,
                            "running": running,
                            "cursor": {"epoch": st.epoch, "seq": st.seq}
                        })
                    };
                    let _ = bus.reply(&msg, payload);
                }
                "subscribe" => {
                    if !subscribers.contains(&from) {
                        subscribers.push(from);
                    }
                    let cursor = {
                        let st = state.lock().unwrap();
                        json!({"epoch": st.epoch, "seq": st.seq})
                    };
                    let _ = bus.reply(&msg, json!({"cursor": cursor}));
                }
                "launch" | "activate" | "stop" => {
                    let id = msg.payload["id"].as_str().unwrap_or("").to_string();
                    {
                        let mut st = state.lock().unwrap();
                        st.ops_seen.push((msg.op.clone(), id.clone()));
                        if msg.op == "launch" {
                            st.running.insert(id.clone());
                        }
                    }
                    let _ = bus.reply(&msg, json!({"id": id}));
                }
                _ => {}
            }
        }
    }

    fn wait_for(
        rx: &Receiver<Update>,
        timeout: Duration,
        label: &str,
        mut f: impl FnMut(Update) -> bool,
    ) {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .unwrap_or_else(|| panic!("timed out waiting for {label}"));
            let update = rx
                .recv_timeout(remaining)
                .unwrap_or_else(|e| panic!("timed out waiting for {label}: {e}"));
            if f(update) {
                return;
            }
        }
    }

    std::thread::spawn(|| {
        let dir =
            std::env::temp_dir().join(format!("albox-broker-restart-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let id_dir = dir.join("identities");
        std::fs::create_dir_all(&id_dir).unwrap();
        let socket = dir.join("broker.sock");
        let uid = unsafe { libc::geteuid() };
        let exe = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
        let id_file = id_dir.join("com.albox.system.dispatcher.toml");
        std::fs::write(
            &id_file,
            format!(
                "id = \"com.albox.system.dispatcher\"\nexe = {}\nuid = {uid}\n",
                serde_json::to_string(&exe.to_string_lossy()).unwrap()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&id_file, std::fs::Permissions::from_mode(0o644)).unwrap();

        let state = Arc::new(Mutex::new(LiveDispatcherState {
            apps: vec![
                json!({"id": "com.albox.app.first", "name": "First", "icon": "F"}),
                json!({"id": "com.albox.app.second", "name": "Second", "icon": "S"}),
                json!({"id": "com.albox.app.launcher", "name": "Launcher"}),
            ],
            running: HashSet::from(["com.albox.app.launcher".to_string()]),
            epoch: 7,
            seq: 1,
            ops_seen: Vec::new(),
        }));

        let broker1 = start_broker(&socket, &id_dir, uid);
        let stop1 = Arc::new(AtomicBool::new(false));
        let ready1 = Arc::new(AtomicBool::new(false));
        let push1 = Arc::new(AtomicBool::new(false));
        let disp1 = {
            let s = socket.clone();
            let st = state.clone();
            let stop = stop1.clone();
            let ready = ready1.clone();
            let push = push1.clone();
            std::thread::spawn(move || run_live_dispatcher(s, uid, st, stop, ready, push))
        };
        let deadline = Instant::now() + Duration::from_secs(3);
        while !ready1.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ready1.load(Ordering::Acquire), "dispatcher 1 did not hello");

        let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
        let ui = MainWindow::new().unwrap();
        let (tx, rx) = mpsc::channel();
        let commands = dispatcher::spawn(socket.clone(), Some(uid), move |u| {
            let _ = tx.send(u);
        });
        let handles = controller::wire_window(&ui, commands.clone());

        // Phase 1: initial snapshot.
        wait_for(
            &rx,
            Duration::from_secs(5),
            "initial snapshot",
            |u| match u {
                u @ Update::Snapshot { .. } => {
                    handles.apply(&ui, u);
                    true
                }
                u @ Update::Prefs(_) => {
                    handles.apply(&ui, u);
                    false
                }
                other => panic!("phase 1 unexpected: {other:?}"),
            },
        );
        assert!(handles.available.get());
        let tile_ids = |h: &controller::LauncherHandles| -> Vec<String> {
            h.tiles.borrow().iter().map(|t| t.id.clone()).collect()
        };
        assert_eq!(tile_ids(&handles), vec![FIRST, SECOND]);
        assert_eq!(
            *handles.running.borrow(),
            HashSet::from(["com.albox.app.launcher".to_string()])
        );

        // Unrelated toast survives a Snapshot (only UNAVAILABLE_TOAST is cleared).
        ui.set_toast("Failed com.albox.app.first".into());
        let tiles_copy = handles.tiles.borrow().clone();
        let running_copy = handles.running.borrow().clone();
        handles.apply(
            &ui,
            Update::Snapshot {
                tiles: tiles_copy,
                running: running_copy,
            },
        );
        assert_eq!(ui.get_toast().as_str(), "Failed com.albox.app.first");
        ui.set_toast("".into());

        // Phase 2: broker stop -> Unavailable.
        broker1.shutdown();
        stop1.store(true, Ordering::Release);
        disp1.join().unwrap();
        wait_for(&rx, Duration::from_secs(5), "unavailable", |u| match u {
            u @ Update::Unavailable => {
                handles.apply(&ui, u);
                true
            }
            u @ Update::Prefs(_) => {
                handles.apply(&ui, u);
                false
            }
            _ => false,
        });
        assert!(!handles.available.get());
        assert_eq!(ui.get_toast().as_str(), "Dispatcher unavailable");

        // Outage failure fallback sets unavailable toast when toast was empty.
        ui.set_toast("".into());
        handles.apply(
            &ui,
            Update::Result {
                op: Operation::Launch,
                id: SECOND.into(),
                ok: false,
            },
        );
        assert_eq!(ui.get_toast().as_str(), "Dispatcher unavailable");

        // Phase 2b: command queued during outage fails and preserves unavailable toast.
        commands
            .send(dispatcher::Command {
                op: Operation::Launch,
                id: SECOND.into(),
            })
            .unwrap();
        wait_for(
            &rx,
            Duration::from_secs(5),
            "outage launch failure",
            |u| match u {
                u @ Update::Result { ok: false, .. } => {
                    handles.apply(&ui, u);
                    true
                }
                u @ (Update::Unavailable | Update::Prefs(_)) => {
                    handles.apply(&ui, u);
                    false
                }
                other => panic!("phase 2b unexpected: {other:?}"),
            },
        );
        assert!(!handles.available.get());
        assert_eq!(ui.get_toast().as_str(), "Dispatcher unavailable");

        // Phase 3: mutate state during outage (same epoch), restart broker, dispatcher lags.
        {
            let mut st = state.lock().unwrap();
            st.apps
                .push(json!({"id": "org.example.vendor", "name": "Vendor", "icon": "V"}));
            st.running.insert(SECOND.to_string());
            st.seq = 2;
        }
        let broker2 = start_broker(&socket, &id_dir, uid);
        while rx.try_recv().is_ok() {}
        let mut unavail_seen = 0;
        wait_for(
            &rx,
            Duration::from_secs(10),
            "two unavailable retries",
            |u| {
                if matches!(u, Update::Unavailable) {
                    unavail_seen += 1;
                }
                unavail_seen >= 2
            },
        );
        let stop2 = Arc::new(AtomicBool::new(false));
        let ready2 = Arc::new(AtomicBool::new(false));
        let push2 = Arc::new(AtomicBool::new(false));
        let disp2 = {
            let s = socket.clone();
            let st = state.clone();
            let stop = stop2.clone();
            let ready = ready2.clone();
            let push = push2.clone();
            std::thread::spawn(move || run_live_dispatcher(s, uid, st, stop, ready, push))
        };
        let deadline = Instant::now() + Duration::from_secs(3);
        while !ready2.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ready2.load(Ordering::Acquire), "dispatcher 2 did not hello");

        // Phase 4: auto-reconnect & recovery.
        wait_for(
            &rx,
            Duration::from_secs(10),
            "recovery snapshot",
            |u| match u {
                u @ Update::Snapshot { .. } => {
                    handles.apply(&ui, u);
                    true
                }
                u @ (Update::Unavailable | Update::Prefs(_)) => {
                    handles.apply(&ui, u);
                    false
                }
                other => panic!("phase 4 unexpected: {other:?}"),
            },
        );
        assert!(handles.available.get());
        assert_eq!(ui.get_toast().as_str(), "");
        assert_eq!(
            tile_ids(&handles),
            vec![FIRST, SECOND, "org.example.vendor"]
        );
        assert_eq!(
            *handles.running.borrow(),
            HashSet::from(["com.albox.app.launcher".to_string(), SECOND.to_string()])
        );

        // Phase 5: post-recovery launch & activate.
        commands
            .send(dispatcher::Command {
                op: Operation::Launch,
                id: "org.example.vendor".into(),
            })
            .unwrap();
        commands
            .send(dispatcher::Command {
                op: Operation::Activate,
                id: SECOND.into(),
            })
            .unwrap();
        let mut ok_count = 0;
        wait_for(
            &rx,
            Duration::from_secs(5),
            "post-recovery commands",
            |u| match u {
                u @ Update::Result { ok: true, .. } => {
                    handles.apply(&ui, u);
                    ok_count += 1;
                    ok_count >= 2
                }
                u @ Update::Prefs(_) => {
                    handles.apply(&ui, u);
                    false
                }
                other => panic!("phase 5 unexpected: {other:?}"),
            },
        );
        {
            let st = state.lock().unwrap();
            assert_eq!(
                st.ops_seen,
                vec![
                    ("launch".into(), "org.example.vendor".into()),
                    ("activate".into(), SECOND.into()),
                ]
            );
            assert!(st.running.contains("org.example.vendor"));
        }

        // Phase 6: new epoch event forces resnapshot; remove SECOND which is in handles.running.
        {
            let mut st = state.lock().unwrap();
            st.epoch = 8;
            st.seq = 1;
            st.running.remove(SECOND);
        }
        push2.store(true, Ordering::Release);
        wait_for(
            &rx,
            Duration::from_secs(5),
            "epoch resnapshot",
            |u| match u {
                u @ Update::Snapshot { .. } => {
                    handles.apply(&ui, u);
                    true
                }
                u @ (Update::Prefs(_) | Update::Running(_)) => {
                    handles.apply(&ui, u);
                    false
                }
                other => panic!("phase 6 unexpected: {other:?}"),
            },
        );
        assert_eq!(
            *handles.running.borrow(),
            HashSet::from([
                "com.albox.app.launcher".to_string(),
                "org.example.vendor".to_string(),
            ])
        );

        stop2.store(true, Ordering::Release);
        disp2.join().unwrap();
        broker2.shutdown();
        let _ = std::fs::remove_dir_all(dir);
        println!("LAUNCHER_BROKER_RESTART PASS");
    })
    .join()
    .unwrap();
}
