//! All broker I/O lives on this thread, never in a Slint callback.
use crate::debug::debug_emit;
use crate::model::{catalog_tiles, valid_id, Tile};
use crate::quick_access::{Config, DEFAULT_ORDER_TEXT};
use albox_ipc::broker::{read_broker_uid, BROKER_UID_FILE};
use albox_ipc::{BusClient, Cursor, Event, Kind, Message};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::time::{Duration, Instant};

const DISPATCHER: &str = "com.albox.system.dispatcher";
const LAUNCHER: &str = "com.albox.app.launcher";
const REGISTRY: &str = "com.albox.system.registry";
const SHOW_FAVORITES_KEY: &str = "launcher.quick_access.show_favorites";
const SHOW_RECENT_KEY: &str = "launcher.quick_access.show_recent";
const SHOW_FREQUENT_KEY: &str = "launcher.quick_access.show_frequent";
const ORDER_KEY: &str = "launcher.quick_access.order";
const FAVORITES_KEY: &str = "launcher.apps.favorites";
const RECENT_KEY: &str = "launcher.apps.recent";
const FREQUENT_KEY: &str = "launcher.apps.frequent";
/// All in one `subscribe`: the registry keeps one key list per caller.
const PREF_KEYS: [&str; 7] = [
    SHOW_FAVORITES_KEY,
    SHOW_RECENT_KEY,
    SHOW_FREQUENT_KEY,
    ORDER_KEY,
    FAVORITES_KEY,
    RECENT_KEY,
    FREQUENT_KEY,
];
/// A registry restart forgets the subscription and tells no one, so subscribe
/// again this often.
const REGISTRY_CHECK: Duration = Duration::from_secs(10);
/// One stored value; a request frame holds 4 KiB.
const VALUE_MAX: usize = 3072;
const RECENT_MAX: usize = 16;
const FREQUENT_MAX: usize = 16;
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
    Prefs(Prefs),
    Result {
        op: Operation,
        id: String,
        ok: bool,
    },
}

/// What the registry holds for the launcher, with what it has not accepted yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prefs {
    pub favorites: Vec<String>,
    /// Most recent first.
    pub recent: Vec<String>,
    /// Launch counts, highest first.
    pub frequent: Vec<(String, u32)>,
    pub config: Config,
    /// Set when the favourites were just read or saved; false when the registry
    /// does not hold them.
    pub favorite_save: Option<bool>,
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
#[derive(Clone, Copy, PartialEq, Eq)]
enum List {
    Favorites,
    Recent,
    Frequent,
}

/// An app id with its launch count; the count is 0 outside `List::Frequent`.
type Entry = (String, u32);

impl List {
    fn parse(self, text: &str) -> Vec<Entry> {
        let mut entries: Vec<Entry> = Vec::new();
        for item in text.split(',') {
            let (id, count) = match self {
                Self::Frequent => match item.split_once('=') {
                    Some((id, count)) => match count.parse() {
                        Ok(count) => (id, count),
                        Err(_) => continue,
                    },
                    None => continue,
                },
                _ => (item, 0),
            };
            if valid_id(id) && !entries.iter().any(|(seen, _)| seen == id) {
                entries.push((id.into(), count));
            }
        }
        match self {
            Self::Favorites => {}
            Self::Recent => entries.truncate(RECENT_MAX),
            Self::Frequent => {
                entries.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
                entries.truncate(FREQUENT_MAX);
            }
        }
        entries
    }

    /// `None`: favourites too long to save. The history drops entries instead.
    fn encode(self, entries: &[Entry]) -> Option<String> {
        let mut len = entries.len();
        loop {
            let text = entries[..len]
                .iter()
                .map(|(id, count)| match self {
                    Self::Frequent => format!("{id}={count}"),
                    _ => id.clone(),
                })
                .collect::<Vec<_>>()
                .join(",");
            if text.len() <= VALUE_MAX {
                return Some(text);
            }
            if self == Self::Favorites {
                return None;
            }
            len -= 1;
        }
    }

    /// One change: a favourite added or removed, or one launch.
    fn change(self, entries: &mut Vec<Entry>, add: bool, id: &str) {
        let found = entries.iter().position(|(seen, _)| seen == id);
        match self {
            Self::Favorites => match found {
                Some(i) if !add => {
                    entries.remove(i);
                }
                None if add => entries.push((id.into(), 0)),
                _ => {}
            },
            Self::Recent => {
                if let Some(i) = found {
                    entries.remove(i);
                }
                entries.insert(0, (id.into(), 0));
                entries.truncate(RECENT_MAX);
            }
            Self::Frequent => {
                let count = found.map_or(0, |i| entries.remove(i).1).saturating_add(1);
                entries.truncate(FREQUENT_MAX - 1);
                // Ties: the latest launch first.
                let at = entries
                    .iter()
                    .position(|(_, seen)| *seen <= count)
                    .unwrap_or(entries.len());
                entries.insert(at, (id.into(), count));
            }
        }
    }
}

/// A value the launcher writes. It is written only over a value this connection
/// has read: anything else could erase the stored one.
struct Owned {
    list: List,
    key: &'static str,
    /// The stored value with `pending` applied.
    entries: Vec<Entry>,
    /// Changes the registry has not accepted, applied again over every read.
    pending: Vec<(bool, String)>,
    read: bool,
    /// Launch count writes sent and not confirmed, each with the number of changes
    /// it held. A read of one of these values means the registry stored it.
    tried: Vec<(String, usize)>,
    /// The last write failed and was logged.
    failed: bool,
}

impl Owned {
    fn new(list: List, key: &'static str) -> Self {
        Self {
            list,
            key,
            entries: Vec::new(),
            pending: Vec::new(),
            read: false,
            tried: Vec::new(),
            failed: false,
        }
    }

    fn stored(&mut self, text: &str) {
        // The longest match. A write not matched now may still arrive later.
        let stored = self.tried.iter().filter(|(value, _)| value == text);
        if let Some(held) = stored.map(|(_, held)| *held).max() {
            self.pending.drain(..held.min(self.pending.len()));
            self.tried.retain(|(_, more)| *more > held);
            for (_, more) in &mut self.tried {
                *more -= held;
            }
        }
        self.entries = self.list.parse(text);
        for (add, id) in &self.pending {
            self.list.change(&mut self.entries, *add, id);
        }
        self.read = true;
    }

    fn change(&mut self, add: bool, id: &str) {
        self.list.change(&mut self.entries, add, id);
        // A later favourite or recent change of an app replaces the earlier one.
        if self.list != List::Frequent {
            self.pending.retain(|(_, seen)| seen != id);
        }
        self.pending.push((add, id.into()));
    }

    fn ids(&self) -> Vec<String> {
        self.entries.iter().map(|(id, _)| id.clone()).collect()
    }
}

/// The preferences over reconnects and registry restarts.
struct Registry {
    config: Config,
    favorites: Owned,
    recent: Owned,
    frequent: Owned,
    epoch: Option<u64>,
    /// The newest revision seen of each key, within `epoch`.
    revisions: HashMap<&'static str, i64>,
    check: Duration,
    next_check: Instant,
}

impl Registry {
    fn new(check: Duration) -> Self {
        Self {
            config: Config::default(),
            favorites: Owned::new(List::Favorites, FAVORITES_KEY),
            recent: Owned::new(List::Recent, RECENT_KEY),
            frequent: Owned::new(List::Frequent, FREQUENT_KEY),
            epoch: None,
            revisions: HashMap::new(),
            check,
            next_check: Instant::now(),
        }
    }

    fn owned(&mut self) -> [&mut Owned; 3] {
        [&mut self.favorites, &mut self.recent, &mut self.frequent]
    }

    fn connected(&mut self) {
        for owned in self.owned() {
            owned.read = false;
        }
    }

    fn prefs(&self) -> Prefs {
        Prefs {
            favorites: self.favorites.ids(),
            recent: self.recent.ids(),
            frequent: self.frequent.entries.clone(),
            config: self.config.clone(),
            favorite_save: None,
        }
    }

    /// The registry holds the favourites as shown.
    fn favorites_saved(&self) -> bool {
        self.favorites.read && self.favorites.pending.is_empty()
    }

    /// One key of a snapshot or a `changed` event.
    fn row(&mut self, row: &Value) {
        let Some(key) = PREF_KEYS.into_iter().find(|&key| row["key"] == key) else {
            return;
        };
        let revision = row["revision"].as_i64();
        let known = self.revisions.get(key).copied();
        if revision.zip(known).is_some_and(|(new, seen)| new <= seen) {
            // Unchanged since it was read: still a read of this connection.
            for owned in self.owned() {
                if owned.key == key {
                    owned.read = true;
                }
            }
            return;
        }
        let value = &row["value"];
        let flag = |default: bool| value.as_bool().unwrap_or(default);
        let default = Config::default();
        match key {
            SHOW_FAVORITES_KEY => self.config.show_favorites = flag(default.show_favorites),
            SHOW_RECENT_KEY => self.config.show_recent = flag(default.show_recent),
            SHOW_FREQUENT_KEY => self.config.show_frequent = flag(default.show_frequent),
            ORDER_KEY => self.config.order = value.as_str().unwrap_or(DEFAULT_ORDER_TEXT).into(),
            _ => {
                for owned in self.owned() {
                    if owned.key != key {
                        continue;
                    }
                    // A value that is not a string is no read.
                    let Some(text) = value.as_str() else {
                        owned.read = false;
                        return;
                    };
                    owned.stored(text);
                }
            }
        }
        if let Some(revision) = revision {
            self.revisions.insert(key, revision);
        }
    }

    /// Subscribe, or subscribe again: the reply holds every current value.
    /// `Ok(false)`: the registry gave no answer. `Err`: the connection is gone.
    fn subscribe(&mut self, bus: &mut BusClient) -> Result<bool, ()> {
        self.next_check = Instant::now() + self.check;
        let code = match bus.request(REGISTRY, "subscribe", json!({"keys":PREF_KEYS}), TIMEOUT) {
            Ok(reply) => {
                let epoch = reply.payload["epoch"].as_u64();
                if self.epoch != epoch {
                    self.revisions.clear();
                    self.epoch = epoch;
                }
                for row in reply.payload["snapshot"].as_array().into_iter().flatten() {
                    self.row(row);
                }
                return Ok(true);
            }
            Err(albox_ipc::Error::Remote { code, .. }) => code,
            Err(albox_ipc::Error::Timeout) => "timeout".into(),
            Err(_) => return Err(()),
        };
        debug_emit("LAUNCHER_ACTION", |fields| {
            fields.push_str(" op=prefs_subscribe result=failed code=");
            fields.push_str(&code);
        });
        Ok(false)
    }

    fn event(&mut self, message: &Message) {
        if message.kind != Kind::Event || message.op != "changed" {
            return;
        }
        if self.epoch.is_none() || message.payload["epoch"].as_u64() != self.epoch {
            self.next_check = Instant::now();
            return;
        }
        self.row(&message.payload["data"]);
    }

    /// Write every value with changes the registry has not accepted.
    fn save(&mut self, bus: &mut BusClient) -> Result<(), ()> {
        if self
            .owned()
            .iter()
            .any(|o| !o.read && !o.pending.is_empty())
        {
            self.subscribe(bus)?;
        }
        for i in 0..3 {
            let owned = &mut *self.owned()[i];
            if !owned.read || owned.pending.is_empty() {
                continue;
            }
            let Some(value) = owned.list.encode(&owned.entries) else {
                continue;
            };
            let (list, key) = (owned.list, owned.key);
            let payload = json!({"key":key,"value":value});
            // Noted before the send: any failure may come after the registry
            // stored it. Favourites and recent can be applied twice.
            if list == List::Frequent {
                let sent = (value, owned.pending.len());
                if !owned.tried.contains(&sent) {
                    owned.tried.push(sent);
                }
            }
            match bus.request(REGISTRY, "set", payload, TIMEOUT) {
                Ok(reply) => {
                    let owned = &mut *self.owned()[i];
                    owned.pending.clear();
                    owned.tried.clear();
                    owned.failed = false;
                    // So that the echo, or an older one, is not taken as a change.
                    if let Some(revision) = reply.payload["revision"].as_i64() {
                        self.revisions.insert(key, revision);
                    }
                }
                Err(albox_ipc::Error::Remote { .. } | albox_ipc::Error::Timeout) => {
                    // Once, not at every retry.
                    let owned = &mut *self.owned()[i];
                    if list != List::Favorites && !std::mem::replace(&mut owned.failed, true) {
                        debug_emit("LAUNCHER_ACTION", |fields| {
                            fields.push_str(" op=history_save result=failed");
                        });
                    }
                }
                Err(_) => return Err(()),
            }
        }
        Ok(())
    }
}

/// Report the preferences when they differ from the last report, or when the
/// favourites were read or saved.
fn publish(
    registry: &Registry,
    shown: &mut Prefs,
    favorite_save: Option<bool>,
    notify: &impl Fn(Update),
) {
    let prefs = registry.prefs();
    if favorite_save.is_some() || prefs != *shown {
        shown.clone_from(&prefs);
        notify(Update::Prefs(Prefs {
            favorite_save,
            ..prefs
        }));
    }
}

/// Save what is open; `Some` when favourites were among it.
fn flush(registry: &mut Registry, bus: &mut BusClient) -> (Option<bool>, Result<(), ()>) {
    let open = !registry.favorites.pending.is_empty();
    let result = registry.save(bus);
    (open.then(|| registry.favorites_saved()), result)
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

pub fn spawn(
    path: PathBuf,
    expected_uid: Option<u32>,
    notify: impl Fn(Update) + Send + 'static,
) -> SyncSender<Command> {
    spawn_with_check(path, REGISTRY_CHECK, expected_uid, notify)
}
/// `spawn` with another registry check interval, for tests.
pub fn spawn_with_check(
    path: PathBuf,
    check: Duration,
    expected_uid: Option<u32>,
    notify: impl Fn(Update) + Send + 'static,
) -> SyncSender<Command> {
    let (tx, rx) = mpsc::sync_channel(16);
    std::thread::spawn(move || run(&path, check, expected_uid, rx, notify));
    tx
}
fn run(
    path: &Path,
    check: Duration,
    expected_uid: Option<u32>,
    rx: Receiver<Command>,
    notify: impl Fn(Update),
) {
    let mut backoff = Duration::from_millis(100);
    // Kept across reconnects, for a registry that does not answer.
    let mut registry = Registry::new(check);
    let mut shown = Prefs::default();
    loop {
        let connected = expected_uid
            .map_or_else(|| read_broker_uid(BROKER_UID_FILE, 0), Ok)
            .ok()
            .and_then(|uid| {
                BusClient::connect(path, LAUNCHER, Duration::from_millis(250), uid).ok()
            });
        let Some(mut bus) = connected else {
            notify(Update::Unavailable);
            std::thread::sleep(backoff);
            backoff = (backoff * 2).min(Duration::from_secs(2));
            continue;
        };
        // Before the snapshot, so that Quick access never reorders under the first focus.
        registry.connected();
        let Ok(subscribed) = registry.subscribe(&mut bus) else {
            notify(Update::Unavailable);
            std::thread::sleep(backoff);
            continue;
        };
        let saved = registry.favorites_saved();
        publish(&registry, &mut shown, Some(saved), &notify);
        let (mut position, mut running) = match snapshot(&mut bus, &mut |u| notify(u)) {
            Ok(snapshot) => snapshot,
            Err(_) => {
                notify(Update::Unavailable);
                std::thread::sleep(backoff);
                continue;
            }
        };
        backoff = Duration::from_millis(100);
        // Changes cut off by the last connection go out now, after the app list:
        // a write that drops the connection must not keep the list away. A lost
        // connection shows in the loop below.
        if subscribed {
            let (saved, _) = flush(&mut registry, &mut bus);
            publish(&registry, &mut shown, saved, &notify);
        }
        'connected: loop {
            if Instant::now() >= registry.next_check {
                match registry.subscribe(&mut bus) {
                    Ok(true) => {
                        let (saved, sent) = flush(&mut registry, &mut bus);
                        publish(&registry, &mut shown, saved, &notify);
                        if sent.is_err() {
                            break 'connected;
                        }
                    }
                    Ok(false) => {}
                    Err(()) => break 'connected,
                }
            }
            match rx.try_recv() {
                Ok(cmd) if matches!(cmd.op, Operation::AddFavorite | Operation::RemoveFavorite) => {
                    registry
                        .favorites
                        .change(cmd.op == Operation::AddFavorite, &cmd.id);
                    let sent = registry.save(&mut bus);
                    let saved = sent.is_ok() && registry.favorites_saved();
                    publish(&registry, &mut shown, Some(saved), &notify);
                    if sent.is_err() {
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
                    let launched = ok && cmd.op == Operation::Launch;
                    if launched {
                        registry.recent.change(true, &cmd.id);
                        registry.frequent.change(true, &cmd.id);
                    }
                    notify(Update::Result {
                        op: cmd.op,
                        id: cmd.id,
                        ok,
                    });
                    if result.is_err() && !matches!(result, Err(albox_ipc::Error::Remote { .. })) {
                        break 'connected;
                    }
                    if launched {
                        let (saved, sent) = flush(&mut registry, &mut bus);
                        publish(&registry, &mut shown, saved, &notify);
                        if sent.is_err() {
                            break 'connected;
                        }
                    }
                }
                Err(TryRecvError::Disconnected) => return,
                Err(TryRecvError::Empty) => {}
            }
            match bus.recv(Duration::from_millis(40)) {
                Ok(message) if message.from.as_deref() == Some(REGISTRY) => {
                    registry.event(&message);
                    publish(&registry, &mut shown, None, &notify);
                }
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
    use super::*;

    fn entries(list: List, launches: impl IntoIterator<Item = String>) -> Vec<Entry> {
        let mut entries = Vec::new();
        for id in launches {
            list.change(&mut entries, true, &id);
        }
        entries
    }

    #[test]
    fn history_records_launches() {
        fn ids(letters: &str) -> impl Iterator<Item = String> + '_ {
            letters.chars().map(|c| format!("com.x.{c}"))
        }
        let text =
            |list: List, entries: &[Entry]| list.encode(entries).unwrap().replace("com.x.", "");
        let recent = entries(List::Recent, ids("abca"));
        assert_eq!(text(List::Recent, &recent), "a,c,b");
        let frequent = entries(List::Frequent, ids("abbcac"));
        // Two each: the latest launch first.
        assert_eq!(text(List::Frequent, &frequent), "c=2,a=2,b=2");
        let frequent = entries(List::Frequent, ids("abb"));
        assert_eq!(text(List::Frequent, &frequent), "b=2,a=1");

        let many = "abcdefghijklmnopq";
        let recent = entries(List::Recent, ids(many));
        assert_eq!(
            text(List::Recent, &recent),
            "q,p,o,n,m,l,k,j,i,h,g,f,e,d,c,b"
        );
        // A full list: the new app takes the last place, the others stay.
        let mut frequent = entries(List::Frequent, ids(&"abcdefghijklmnop".repeat(2)));
        List::Frequent.change(&mut frequent, true, "com.x.q");
        assert_eq!(frequent.len(), FREQUENT_MAX);
        assert_eq!(frequent[15], ("com.x.q".into(), 1));
        assert_eq!(frequent[14], ("com.x.b".into(), 2));

        // The byte cap drops from the end; favourites are not cut.
        let long: Vec<Entry> = (0..16)
            .map(|i| (format!("com.x.{}{i}", "a".repeat(250)), 0))
            .collect();
        let cut = List::Recent.encode(&long).unwrap();
        assert!(cut.len() <= VALUE_MAX && cut.len() > VALUE_MAX - 300);
        assert!(cut.starts_with(&long[0].0));
        assert_eq!(List::Favorites.encode(&long), None);

        // Only the bad entries are dropped.
        let parsed =
            List::Frequent.parse("com.x.a=2,com.x.b=x,no id=1,com.x.c,com.x.a=9,com.x.d=5");
        assert_eq!(parsed, [("com.x.d".into(), 5), ("com.x.a".into(), 2)]);
        let parsed = List::Recent.parse("com.x.a,,no id,com.x.a,com.x.b");
        assert_eq!(parsed, [("com.x.a".into(), 0), ("com.x.b".into(), 0)]);
    }

    #[test]
    fn a_longer_stored_history_is_cut() {
        let long: Vec<String> = (0..20).map(|i| format!("com.x.a{i}={}", 30 - i)).collect();
        let frequent = List::Frequent.parse(&long.join(","));
        assert_eq!(frequent.len(), FREQUENT_MAX);
        assert_eq!(frequent[15], ("com.x.a15".into(), 15));
        let long: Vec<String> = (0..20).map(|i| format!("com.x.a{i}")).collect();
        let recent = List::Recent.parse(&long.join(","));
        assert_eq!(recent.len(), RECENT_MAX);
        assert_eq!(recent[15].0, "com.x.a15");
    }

    /// A launch count write that was accepted without a reply is not counted twice.
    #[test]
    fn a_read_of_the_tried_value_drops_its_changes() {
        let mut owned = Owned::new(List::Frequent, FREQUENT_KEY);
        owned.stored("com.x.a=1");
        owned.change(true, "com.x.a");
        owned.tried = vec![("com.x.a=2".into(), 1), ("com.x.a=3".into(), 2)];
        owned.change(true, "com.x.a");
        // A read from before the write arrives keeps it in mind.
        owned.stored("com.x.a=1");
        assert_eq!(owned.entries, [("com.x.a".into(), 3)]);
        owned.stored("com.x.a=2");
        assert_eq!(owned.entries, [("com.x.a".into(), 3)]);
        assert_eq!(owned.pending.len(), 1);
        // The second write arrives as well.
        owned.stored("com.x.a=3");
        assert_eq!(owned.entries, [("com.x.a".into(), 3)]);
        assert!(owned.pending.is_empty());
    }
}
