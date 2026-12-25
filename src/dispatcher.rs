//! All broker I/O lives on this thread, never in a Slint callback.
use crate::model::{catalog_tiles, Tile};
use albox_ipc::{BusClient, Cursor, Event, Kind, Message};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::time::Duration;

const DISPATCHER: &str = "com.albox.system.dispatcher";
const LAUNCHER: &str = "com.albox.app.launcher";
const TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Launch,
    Activate,
    Stop,
}
impl Operation {
    fn as_str(self) -> &'static str {
        match self {
            Self::Launch => "launch",
            Self::Activate => "activate",
            Self::Stop => "stop",
        }
    }
}
#[derive(Debug)]
pub struct Command {
    pub op: Operation,
    pub id: String,
}
#[derive(Debug)]
pub enum Update {
    Snapshot {
        tiles: Vec<Tile>,
        running: HashSet<String>,
    },
    Unavailable,
    Running(HashSet<String>),
    Result {
        op: Operation,
        id: String,
        ok: bool,
    },
}

fn cursor(value: &Value) -> Result<Cursor, String> {
    Ok(Cursor {
        epoch: value["epoch"].as_u64().ok_or("invalid epoch")?,
        seq: value["seq"].as_u64().ok_or("invalid sequence")?,
    })
}
fn snapshot(
    bus: &mut BusClient,
    notify: &mut impl FnMut(Update),
) -> Result<(Cursor, HashSet<String>), String> {
    let data = bus
        .request(DISPATCHER, "snapshot", json!({}), TIMEOUT)
        .map_err(|e| e.to_string())?
        .payload;
    let position = cursor(&data["cursor"])?;
    let tiles = catalog_tiles(&data["apps"])?;
    let running: HashSet<String> = data["running"]
        .as_array()
        .ok_or("invalid running list")?
        .iter()
        .filter_map(|id| id.as_str().map(str::to_owned))
        .collect();
    let reply = bus
        .request(
            DISPATCHER,
            "subscribe",
            json!({"epoch":position.epoch,"seq":position.seq}),
            TIMEOUT,
        )
        .map_err(|e| e.to_string())?;
    // The echoed cursor is not a catch-up acknowledgement. Replay events remain queued.
    if cursor(&reply.payload["cursor"])? != position {
        return Err("invalid subscription cursor".into());
    }
    notify(Update::Snapshot {
        tiles,
        running: running.clone(),
    });
    Ok((position, running))
}
fn event(
    message: Message,
    position: &mut Cursor,
    running: &mut HashSet<String>,
    notify: &mut impl FnMut(Update),
) -> Result<(), String> {
    if message.kind != Kind::Event || message.from.as_deref() != Some(DISPATCHER) {
        return Ok(());
    }
    if message.op == "app_state_gap" {
        return Err("dispatcher event gap".into());
    }
    if message.op != "app_state" {
        return Ok(());
    }
    let item: Event = serde_json::from_value(message.payload).map_err(|e| e.to_string())?;
    position
        .apply(&item)
        .map_err(|_| "dispatcher sequence gap")?;
    if item.data["type"] == "apps_changed" {
        return Err("apps changed".into());
    }
    let id = item.data["id"].as_str().ok_or("event missing id")?;
    match item.data["type"].as_str() {
        Some("started") => {
            running.insert(id.into());
        }
        Some("stopped" | "exited") => {
            running.remove(id);
        }
        _ => return Err("invalid app event".into()),
    }
    notify(Update::Running(running.clone()));
    Ok(())
}

pub fn spawn(path: PathBuf, notify: impl Fn(Update) + Send + 'static) -> SyncSender<Command> {
    let (tx, rx) = mpsc::sync_channel(16);
    std::thread::spawn(move || run(&path, rx, notify));
    tx
}
fn run(path: &Path, rx: Receiver<Command>, notify: impl Fn(Update)) {
    let mut backoff = Duration::from_millis(100);
    loop {
        let mut bus = match BusClient::connect(path, LAUNCHER, Duration::from_millis(250)) {
            Ok(bus) => bus,
            Err(_) => {
                notify(Update::Unavailable);
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(Duration::from_secs(2));
                continue;
            }
        };
        let (mut position, mut running) = match snapshot(&mut bus, &mut |u| notify(u)) {
            Ok(snapshot) => snapshot,
            Err(_) => {
                notify(Update::Unavailable);
                std::thread::sleep(backoff);
                continue;
            }
        };
        backoff = Duration::from_millis(100);
        'connected: loop {
            match rx.try_recv() {
                Ok(cmd) => {
                    let result =
                        bus.request(DISPATCHER, cmd.op.as_str(), json!({"id":cmd.id}), TIMEOUT);
                    let ok = result
                        .as_ref()
                        .is_ok_and(|reply| reply.payload["id"] == cmd.id);
                    notify(Update::Result {
                        op: cmd.op,
                        id: cmd.id,
                        ok,
                    });
                    if result.is_err() && !matches!(result, Err(albox_ipc::Error::Remote { .. })) {
                        break 'connected;
                    }
                }
                Err(TryRecvError::Disconnected) => return,
                Err(TryRecvError::Empty) => {}
            }
            match bus.recv(Duration::from_millis(40)) {
                Ok(message) => {
                    if event(message, &mut position, &mut running, &mut |u| notify(u)).is_err() {
                        match snapshot(&mut bus, &mut |u| notify(u)) {
                            Ok((next, next_running)) => {
                                position = next;
                                running = next_running;
                            }
                            Err(_) => break 'connected,
                        }
                    }
                }
                Err(albox_ipc::Error::Timeout) => {}
                Err(_) => break 'connected,
            }
        }
        notify(Update::Unavailable);
        std::thread::sleep(backoff);
        backoff = (backoff * 2).min(Duration::from_secs(2));
    }
}
