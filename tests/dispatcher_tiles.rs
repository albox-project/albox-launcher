#![cfg(feature = "renderer-software")]
use albox_ipc::{
    recv_message, send_message, Deadline, Kind, Message, MAX_REPLY_LEN, MAX_REQUEST_LEN,
};
use albox_launcher::dispatcher::{self, Operation, Update};
use albox_launcher::MainWindow;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Key, Platform, WindowAdapter, WindowEvent};
use slint::ComponentHandle;
use std::rc::Rc;

#[allow(dead_code)]
mod controller {
    include!("../src/main.rs");
}
struct TestPlatform(Rc<MinimalSoftwareWindow>);
impl Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}
use serde_json::json;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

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
        if request.op == "hello" {
            "com.albox.ipc-broker"
        } else {
            "com.albox.system.dispatcher"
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
fn handshake(sock: &UnixStream, seq: u64) {
    let hello = receive(sock);
    assert_eq!(hello.op, "hello");
    assert_eq!(hello.payload, json!({"id":"com.albox.app.launcher"}));
    reply(sock, &hello, json!({}));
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
        for (op, ok) in [("launch", true), ("activate", true), ("stop", false)] {
            let request = receive(&sock);
            assert_eq!(request.op, op);
            assert_eq!(request.payload, json!({"id":"com.albox.app.second"}));
            if ok {
                reply(&sock, &request, json!({"id":"com.albox.app.second"}));
            } else {
                let mut error = Message::new(
                    Kind::Error,
                    request.id,
                    op,
                    json!({"code":"refused","message":"denied"}),
                );
                error.from = Some("com.albox.system.dispatcher".into());
                send_message(
                    &sock,
                    error,
                    MAX_REPLY_LEN,
                    None,
                    Deadline::after(Duration::from_secs(2)),
                )
                .unwrap();
            }
        }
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
    for (index, op, ok) in [
        (0, Operation::Launch, true),
        (1, Operation::Activate, true),
        (2, Operation::Stop, false),
    ] {
        if index != 0 {
            ui.invoke_tile_context_menu(1);
            ui.invoke_menu_clicked(index);
        }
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
    }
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
    assert!(matches!(next(&rx), Update::Snapshot { .. }));
    server.join().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    println!("LAUNCHER_DISPATCHER_ONLY PASS");
}
