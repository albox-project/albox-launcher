//! All broker I/O lives on this thread, never in a Slint callback.
use crate::model::{catalog_tiles, valid_id, Tile};
use albox_ipc::{BusClient, Cursor, Event, Kind, Message};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::time::Duration;

const DISPATCHER: &str = "com.albox.system.dispatcher";
const LAUNCHER: &str = "com.albox.app.launcher";
const REGISTRY: &str = "com.albox.system.registry";
const FAVORITES_KEY: &str = "launcher.apps.favorites";
/// Joined favourite ids; a request frame holds 4 KiB.
const FAVORITES_MAX: usize = 3072;
const TIMEOUT: Duration = Duration::from_millis(500);
/// The dispatcher answers a stop only when the app has ended (2 s grace).
const STOP_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Launch,
    Activate,
    Stop,
    /// Registry only; never sent to the dispatcher.
    AddFavorite,
    RemoveFavorite,
}
impl Operation {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Launch => "launch",
            Self::Activate => "activate",
            Self::Stop => "stop",
            Self::AddFavorite => "favorite_add",
            Self::RemoveFavorite => "favorite_remove",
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
    /// The favourites; `saved` is false when the registry does not hold them.
    Favorites {
        ids: Vec<String>,
        saved: bool,
    },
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
fn op_timeout(op: Operation) -> Duration {
    if op == Operation::Stop {
        STOP_TIMEOUT
    } else {
        TIMEOUT
    }
}
/// `Ok(None)`: the registry gave no answer. `Err`: the connection is gone.
fn load_favorites(bus: &mut BusClient) -> Result<Option<Vec<String>>, ()> {
    match bus.request(REGISTRY, "get", json!({"key":FAVORITES_KEY}), TIMEOUT) {
        Ok(reply) => {
            let Some(value) = reply.payload["value"].as_str() else {
                return Ok(None);
            };
            let mut ids: Vec<String> = Vec::new();
            for id in value.split(',') {
                if valid_id(id) && !ids.iter().any(|seen| seen == id) {
                    ids.push(id.into());
                }
            }
            Ok(Some(ids))
        }
        Err(albox_ipc::Error::Remote { .. } | albox_ipc::Error::Timeout) => Ok(None),
        Err(_) => Err(()),
    }
}
fn save_favorites(bus: &mut BusClient, ids: &[String]) -> Result<bool, ()> {
    let value = ids.join(",");
    if value.len() > FAVORITES_MAX {
        return Ok(false);
    }
    let payload = json!({"key":FAVORITES_KEY,"value":value});
    match bus.request(REGISTRY, "set", payload, TIMEOUT) {
        Ok(_) => Ok(true),
        Err(albox_ipc::Error::Remote { .. } | albox_ipc::Error::Timeout) => Ok(false),
        Err(_) => Err(()),
    }
}
fn change(favorites: &mut Vec<String>, add: bool, id: &str) {
    if !add {
        favorites.retain(|seen| seen != id);
    } else if !favorites.iter().any(|seen| seen == id) {
        favorites.push(id.into());
    }
}
/// Favourites over reconnects: `list` is what the launcher shows.
#[derive(Default)]
struct Favorites {
    list: Vec<String>,
    /// Picks the registry has not accepted, applied again over every read.
    unsaved: Vec<(bool, String)>,
    /// `list` is built on a read this connection had answered. Only then is it
    /// saved: anything else could erase the stored list.
    read: bool,
}
impl Favorites {
    fn load(&mut self, bus: &mut BusClient) -> Result<(), ()> {
        if let Some(stored) = load_favorites(bus)? {
            self.list = stored;
            for (add, id) in &self.unsaved {
                change(&mut self.list, *add, id);
            }
            self.read = true;
        }
        Ok(())
    }
    fn pick(&mut self, add: bool, id: String) {
        change(&mut self.list, add, &id);
        self.unsaved.retain(|(_, seen)| *seen != id);
        self.unsaved.push((add, id));
    }
    /// Save the picks still open; `Ok(true)` when the registry holds them all.
    fn save(&mut self, bus: &mut BusClient) -> Result<bool, ()> {
        if !self.read {
            self.load(bus)?;
        }
        if self.read && !self.unsaved.is_empty() && save_favorites(bus, &self.list)? {
            self.unsaved.clear();
        }
        Ok(self.read && self.unsaved.is_empty())
    }
    fn update(&self, saved: bool) -> Update {
        Update::Favorites {
            ids: self.list.clone(),
            saved,
        }
    }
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
    // Kept across reconnects, for a registry that does not answer.
    let mut favorites = Favorites::default();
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
        // Before the snapshot, so that Quick access never reorders under the first focus.
        favorites.read = false;
        let loaded = favorites.load(&mut bus).and_then(|()| {
            // Picks cut off by the last connection go out now.
            if favorites.read {
                favorites.save(&mut bus)
            } else {
                Ok(false)
            }
        });
        match loaded {
            Ok(saved) => notify(favorites.update(saved)),
            Err(()) => {
                notify(Update::Unavailable);
                std::thread::sleep(backoff);
                continue;
            }
        }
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
                Ok(cmd) if matches!(cmd.op, Operation::AddFavorite | Operation::RemoveFavorite) => {
                    favorites.pick(cmd.op == Operation::AddFavorite, cmd.id);
                    let saved = favorites.save(&mut bus);
                    notify(favorites.update(saved == Ok(true)));
                    if saved.is_err() {
                        break 'connected;
                    }
                }
                Ok(cmd) => {
                    let result = bus.request(
                        DISPATCHER,
                        cmd.op.as_str(),
                        json!({"id":cmd.id}),
                        op_timeout(cmd.op),
                    );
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
#[cfg(test)]
mod tests {
    #[test]
    fn declaration_file_declares_favorites() {
        let text = include_str!("../data/launcher-preference.toml");
        for line in [
            r#"["apps.favorites"]"#,
            r#"write = ["com.albox.app.launcher"]"#,
            r#"read_access = ["com.albox.app.launcher"]"#,
        ] {
            assert!(text.contains(line), "{line}");
        }
        assert!(!text.contains("quick_access"));
    }
}
