//! All broker I/O lives on this thread, never in a Slint callback.
use crate::debug::debug_emit;
use crate::model::{catalog_tiles, valid_id, Tile};
use crate::quick_access::{Config, DEFAULT_ORDER_TEXT};
use albox_ipc::broker::{read_broker_uid, BROKER_UID_FILE};
use albox_ipc::{ConnectState, Cursor, Event, Kind, Message, ReconnectPolicy, ReconnectingBus};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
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
/// A dispatcher restart drops the subscription and tells no one, so refresh
/// `subscribe` with our cursor this often and re-snapshot only on `gap`.
const DISPATCHER_CHECK: Duration = Duration::from_secs(10);
/// One stored value; a request frame holds 4 KiB.
const VALUE_MAX: usize = 3072;
const RECENT_MAX: usize = 16;
const FREQUENT_MAX: usize = 16;
const TIMEOUT: Duration = Duration::from_millis(500);
/// The dispatcher answers a stop only when the app has ended (2 s grace).
const STOP_TIMEOUT: Duration = Duration::from_secs(3);
const INITIAL_BACKOFF: Duration = Duration::from_millis(100);
const MAX_BACKOFF: Duration = Duration::from_secs(2);
const BACKOFF_RESET_AFTER: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);

fn reconnect_policy() -> ReconnectPolicy {
    ReconnectPolicy {
        initial_delay: INITIAL_BACKOFF,
        max_delay: MAX_BACKOFF,
        connect_timeout: CONNECT_TIMEOUT,
    }
}

fn is_favorite_op(op: Operation) -> bool {
    matches!(op, Operation::AddFavorite | Operation::RemoveFavorite)
}

fn next_backoff(current: Duration) -> Duration {
    current.saturating_mul(2).min(MAX_BACKOFF)
}

fn reset_backoff_if_healthy(backoff: Duration, uptime: Duration) -> Duration {
    if uptime >= BACKOFF_RESET_AFTER {
        INITIAL_BACKOFF
    } else {
        backoff
    }
}

fn drain_unavailable(
    rx: &Receiver<Command>,
    pending_favs: &mut VecDeque<Command>,
    notify: &impl Fn(Update),
) -> bool {
    loop {
        match rx.try_recv() {
            Ok(cmd) if is_favorite_op(cmd.op) => pending_favs.push_back(cmd),
            Ok(cmd) => notify(Update::Result {
                op: cmd.op,
                id: cmd.id,
                ok: false,
            }),
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => return false,
        }
    }
}

fn wait_backoff(
    rx: &Receiver<Command>,
    delay: Duration,
    pending_favs: &mut VecDeque<Command>,
    notify: &impl Fn(Update),
) -> bool {
    let deadline = Instant::now() + delay;
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        if remaining.is_zero() {
            break;
        }
        match rx.recv_timeout(remaining) {
            Ok(cmd) if is_favorite_op(cmd.op) => pending_favs.push_back(cmd),
            Ok(cmd) => notify(Update::Result {
                op: cmd.op,
                id: cmd.id,
                ok: false,
            }),
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => return false,
        }
    }
    drain_unavailable(rx, pending_favs, notify)
}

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
    fn subscribe(&mut self, bus: &mut ReconnectingBus) -> Result<bool, ()> {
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
    fn save(&mut self, bus: &mut ReconnectingBus) -> Result<(), ()> {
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
fn flush(registry: &mut Registry, bus: &mut ReconnectingBus) -> (Option<bool>, Result<(), ()>) {
    let open = !registry.favorites.pending.is_empty();
    let result = registry.save(bus);
    (open.then(|| registry.favorites_saved()), result)
}

fn snapshot(
    bus: &mut ReconnectingBus,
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
    if item.epoch == position.epoch && item.seq <= position.seq {
        return Ok(());
    }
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
    run_with_dispatcher_check(path, check, DISPATCHER_CHECK, expected_uid, rx, notify);
}
fn run_with_dispatcher_check(
    path: &Path,
    check: Duration,
    dispatcher_check: Duration,
    expected_uid: Option<u32>,
    rx: Receiver<Command>,
    notify: impl Fn(Update),
) {
    let policy = reconnect_policy();
    let mut bus: Option<ReconnectingBus> = None;
    let mut uid_attempts: usize = 0;
    let mut session_backoff = INITIAL_BACKOFF;
    let mut pending_favs: VecDeque<Command> = VecDeque::new();
    // Kept across reconnects, for a registry that does not answer.
    let mut registry = Registry::new(check);
    let mut shown = Prefs::default();
    loop {
        let uid = match expected_uid.map_or_else(|| read_broker_uid(BROKER_UID_FILE, 0), Ok) {
            Ok(uid) => {
                uid_attempts = 0;
                uid
            }
            Err(_) => {
                bus = None;
                notify(Update::Unavailable);
                if !wait_backoff(
                    &rx,
                    policy.delay_for_attempt(uid_attempts),
                    &mut pending_favs,
                    &notify,
                ) {
                    return;
                }
                uid_attempts = uid_attempts.saturating_add(1);
                continue;
            }
        };
        if !matches!(bus.as_ref(), Some(b) if b.expected_uid() == uid) {
            bus = Some(ReconnectingBus::new(path, LAUNCHER, uid, policy));
        }
        let bus = bus.as_mut().expect("bus initialized");
        match bus.ensure_connected() {
            Ok(
                ConnectState::Connected
                | ConnectState::Reconnected
                | ConnectState::AlreadyConnected,
            ) => {}
            Ok(ConnectState::Backoff(rem)) => {
                if !wait_backoff(&rx, rem, &mut pending_favs, &notify) {
                    return;
                }
                continue;
            }
            Err(_) => {
                let delay = bus.retry_after().unwrap_or(policy.max_delay);
                notify(Update::Unavailable);
                if !wait_backoff(&rx, delay, &mut pending_favs, &notify) {
                    return;
                }
                continue;
            }
        }
        let mut connected_at: Option<Instant> = None;
        'session: {
            // Before the snapshot, so that Quick access never reorders under the first focus.
            registry.connected();
            let Ok(subscribed) = registry.subscribe(bus) else {
                break 'session;
            };
            let saved = registry.favorites_saved();
            publish(&registry, &mut shown, Some(saved), &notify);
            let Ok((mut position, mut running)) = snapshot(bus, &mut |u| notify(u)) else {
                break 'session;
            };
            let mut next_dispatcher_check = Instant::now() + dispatcher_check;
            connected_at = Some(Instant::now());
            // Changes cut off by the last connection go out now, after the app list:
            // a write that drops the connection must not keep the list away. A lost
            // connection shows in the loop below.
            if subscribed {
                let (saved, _) = flush(&mut registry, bus);
                publish(&registry, &mut shown, saved, &notify);
            }
            'connected: loop {
                if Instant::now() >= registry.next_check {
                    match registry.subscribe(bus) {
                        Ok(true) => {
                            let (saved, sent) = flush(&mut registry, bus);
                            publish(&registry, &mut shown, saved, &notify);
                            if sent.is_err() {
                                break 'connected;
                            }
                        }
                        Ok(false) => {}
                        Err(()) => break 'connected,
                    }
                }
                if Instant::now() >= next_dispatcher_check {
                    match bus.request(
                        DISPATCHER,
                        "subscribe",
                        json!({"epoch": position.epoch, "seq": position.seq}),
                        TIMEOUT,
                    ) {
                        Ok(_) => {}
                        Err(albox_ipc::Error::Remote { code, .. }) if code == "gap" => {
                            if let Ok((next, next_running)) = snapshot(bus, &mut |u| notify(u)) {
                                position = next;
                                running = next_running;
                            }
                        }
                        Err(e) => {
                            let code = match &e {
                                albox_ipc::Error::Remote { code, .. } => code.as_str(),
                                albox_ipc::Error::Timeout => "timeout",
                                _ => "transport",
                            };
                            debug_emit("LAUNCHER_ACTION", |fields| {
                                fields.push_str(" op=dispatcher_subscribe result=failed code=");
                                fields.push_str(code);
                            });
                        }
                    }
                    next_dispatcher_check = Instant::now() + dispatcher_check;
                }
                loop {
                    let cmd = if let Some(fav) = pending_favs.pop_front() {
                        fav
                    } else {
                        match rx.try_recv() {
                            Ok(cmd) => cmd,
                            Err(TryRecvError::Disconnected) => return,
                            Err(TryRecvError::Empty) => break,
                        }
                    };
                    if is_favorite_op(cmd.op) {
                        registry
                            .favorites
                            .change(cmd.op == Operation::AddFavorite, &cmd.id);
                        let sent = registry.save(bus);
                        let saved = sent.is_ok() && registry.favorites_saved();
                        publish(&registry, &mut shown, Some(saved), &notify);
                        if sent.is_err() {
                            break 'connected;
                        }
                    } else {
                        let result = bus.request(
                            DISPATCHER,
                            cmd.op.as_str(),
                            json!({"id":cmd.id}),
                            op_timeout(cmd.op),
                        );
                        let fatal = matches!(
                            &result,
                            Err(albox_ipc::Error::Remote { code, .. }) if code == "target_unavailable"
                        ) || (result.is_err()
                            && !matches!(&result, Err(albox_ipc::Error::Remote { .. })));
                        let ok = result
                            .as_ref()
                            .is_ok_and(|reply| reply.payload["id"] == cmd.id);
                        let launched = ok && cmd.op == Operation::Launch;
                        if launched {
                            registry.recent.change(true, &cmd.id);
                            registry.frequent.change(true, &cmd.id);
                        }
                        if fatal {
                            notify(Update::Unavailable);
                            notify(Update::Result {
                                op: cmd.op,
                                id: cmd.id,
                                ok: false,
                            });
                            break 'connected;
                        }
                        notify(Update::Result {
                            op: cmd.op,
                            id: cmd.id,
                            ok,
                        });
                        if launched {
                            let (saved, sent) = flush(&mut registry, bus);
                            publish(&registry, &mut shown, saved, &notify);
                            if sent.is_err() {
                                break 'connected;
                            }
                        }
                    }
                }
                match bus.recv(Duration::from_millis(40)) {
                    Ok((_gen, message)) if message.from.as_deref() == Some(REGISTRY) => {
                        registry.event(&message);
                        publish(&registry, &mut shown, None, &notify);
                    }
                    Ok((_gen, message)) => {
                        if event(message, &mut position, &mut running, &mut |u| notify(u)).is_err()
                        {
                            match snapshot(bus, &mut |u| notify(u)) {
                                Ok((next, next_running)) => {
                                    position = next;
                                    running = next_running;
                                    next_dispatcher_check = Instant::now() + dispatcher_check;
                                }
                                Err(_) => break 'connected,
                            }
                        }
                    }
                    Err(albox_ipc::Error::Timeout) => {}
                    Err(_) => break 'connected,
                }
            }
        }
        bus.disconnect();
        notify(Update::Unavailable);
        if let Some(since) = connected_at {
            session_backoff = reset_backoff_if_healthy(session_backoff, since.elapsed());
        }
        if !wait_backoff(&rx, session_backoff, &mut pending_favs, &notify) {
            return;
        }
        session_backoff = next_backoff(session_backoff);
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

    fn test_uid() -> u32 {
        unsafe { libc::geteuid() }
    }

    fn temp_sock(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("albox-disp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("broker.sock");
        (dir, sock)
    }

    fn recv_req(sock: &std::os::unix::net::UnixStream) -> Message {
        albox_ipc::recv_message(
            sock,
            albox_ipc::MAX_REQUEST_LEN,
            albox_ipc::Deadline::after(Duration::from_secs(3)),
        )
        .unwrap()
        .message
    }

    fn send_msg(sock: &std::os::unix::net::UnixStream, msg: Message) {
        albox_ipc::send_message(
            sock,
            msg,
            albox_ipc::MAX_REPLY_LEN,
            None,
            albox_ipc::Deadline::after(Duration::from_secs(2)),
        )
        .unwrap();
    }

    fn reply_msg(sock: &std::os::unix::net::UnixStream, req: &Message, payload: Value) {
        let mut msg = Message::new(Kind::Reply, req.id, &req.op, payload);
        msg.from.clone_from(&req.to);
        send_msg(sock, msg);
    }

    fn error_msg(sock: &std::os::unix::net::UnixStream, req: &Message, from: &str, code: &str) {
        let mut msg = Message::new(
            Kind::Error,
            req.id,
            &req.op,
            json!({ "code": code, "message": code }),
        );
        msg.from = Some(from.into());
        send_msg(sock, msg);
    }

    fn accept_hello(sock: &std::os::unix::net::UnixStream) {
        let req = recv_req(sock);
        assert_eq!(req.op, "hello");
        reply_msg(sock, &req, json!({}));
    }

    fn accept_registry_sub(sock: &std::os::unix::net::UnixStream, favorites: &str) {
        let req = recv_req(sock);
        assert_eq!(req.op, "subscribe");
        assert_eq!(req.to.as_deref(), Some(REGISTRY));
        reply_msg(
            sock,
            &req,
            json!({
                "epoch": 3,
                "seq": 1,
                "gap": false,
                "snapshot": [{"key": FAVORITES_KEY, "value": favorites, "revision": 1}]
            }),
        );
    }

    fn accept_snapshot_and_sub(sock: &std::os::unix::net::UnixStream, epoch: u64, seq: u64) {
        let snap = recv_req(sock);
        assert_eq!(snap.op, "snapshot");
        reply_msg(
            sock,
            &snap,
            json!({
                "apps": [{"id": "com.albox.app.first", "name": "First", "icon": "F"}],
                "running": [],
                "cursor": {"epoch": epoch, "seq": seq}
            }),
        );
        let sub = recv_req(sock);
        assert_eq!(sub.op, "subscribe");
        assert_eq!(sub.to.as_deref(), Some(DISPATCHER));
        reply_msg(sock, &sub, json!({"cursor": {"epoch": epoch, "seq": seq}}));
    }

    fn send_app_event(sock: &std::os::unix::net::UnixStream, epoch: u64, seq: u64, data: Value) {
        let mut msg = Message::new(
            Kind::Event,
            0,
            "app_state",
            json!({"epoch": epoch, "seq": seq, "data": data}),
        );
        msg.from = Some(DISPATCHER.into());
        send_msg(sock, msg);
    }

    #[test]
    fn outage_exits_promptly_when_sender_drops_during_backoff() {
        let (dir, sock) = temp_sock("exit-drop");
        let (utx, urx) = mpsc::channel();
        let (tx, rx) = mpsc::sync_channel(16);
        let worker = std::thread::spawn(move || {
            run(
                &sock,
                Duration::from_secs(600),
                Some(test_uid()),
                rx,
                move |u| {
                    let _ = utx.send(u);
                },
            );
        });
        assert!(matches!(
            urx.recv_timeout(Duration::from_secs(2)),
            Ok(Update::Unavailable)
        ));
        let start = Instant::now();
        drop(tx);
        worker.join().unwrap();
        assert!(start.elapsed() < Duration::from_millis(500));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn outage_drains_queued_commands_as_failed_and_preserves_favorites() {
        let (dir, sock) = temp_sock("drain-outage");
        let (utx, urx) = mpsc::channel();
        let (tx, rx) = mpsc::sync_channel(16);
        let sock_clone = sock.clone();
        let worker = std::thread::spawn(move || {
            run(
                &sock_clone,
                Duration::from_secs(600),
                Some(test_uid()),
                rx,
                move |u| {
                    let _ = utx.send(u);
                },
            );
        });
        tx.send(Command {
            op: Operation::Launch,
            id: "com.albox.app.first".into(),
        })
        .unwrap();
        tx.send(Command {
            op: Operation::Activate,
            id: "com.albox.app.second".into(),
        })
        .unwrap();
        tx.send(Command {
            op: Operation::AddFavorite,
            id: "com.albox.app.first".into(),
        })
        .unwrap();

        let mut saw_unavail = false;
        let mut failed_ops = Vec::new();
        while failed_ops.len() < 2 {
            match urx.recv_timeout(Duration::from_secs(2)).unwrap() {
                Update::Unavailable => saw_unavail = true,
                Update::Result { op, id, ok } => {
                    assert!(!ok);
                    failed_ops.push((op, id));
                }
                other => panic!("unexpected update during outage: {other:?}"),
            }
        }
        assert!(saw_unavail);
        assert_eq!(
            failed_ops,
            vec![
                (Operation::Launch, "com.albox.app.first".into()),
                (Operation::Activate, "com.albox.app.second".into()),
            ]
        );

        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let (conn, _) = listener.accept().unwrap();
            accept_hello(&conn);
            accept_registry_sub(&conn, "");
            accept_snapshot_and_sub(&conn, 7, 1);
            let req = recv_req(&conn);
            assert_eq!(req.to.as_deref(), Some(REGISTRY));
            assert_eq!(req.op, "set");
            assert_eq!(req.payload["key"], FAVORITES_KEY);
            assert_eq!(req.payload["value"], "com.albox.app.first");
            reply_msg(&conn, &req, json!({"ok": true, "revision": 2}));
        });
        server.join().unwrap();
        drop(tx);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn snapshot_failure_backs_off() {
        let (dir, sock) = temp_sock("snap-backoff");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let mut times = Vec::new();
            for _ in 0..3 {
                let (conn, _) = listener.accept().unwrap();
                times.push(Instant::now());
                accept_hello(&conn);
                accept_registry_sub(&conn, "");
                let snap = recv_req(&conn);
                assert_eq!(snap.op, "snapshot");
                drop(conn);
            }
            let d1 = times[1].duration_since(times[0]);
            let d2 = times[2].duration_since(times[1]);
            assert!(d2 > d1, "expected backoff growth: d1={d1:?}, d2={d2:?}");
            assert!(d2 >= Duration::from_millis(180), "d2 too short: {d2:?}");
        });
        let (utx, urx) = mpsc::channel();
        let (tx, rx) = mpsc::sync_channel(16);
        let worker = std::thread::spawn(move || {
            run(
                &sock,
                Duration::from_secs(600),
                Some(test_uid()),
                rx,
                move |u| {
                    let _ = utx.send(u);
                },
            );
        });
        server.join().unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut unavail_count = 0;
        while unavail_count < 3 {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .expect("timed out waiting for 3 Unavailable updates");
            if matches!(urx.recv_timeout(remaining).unwrap(), Update::Unavailable) {
                unavail_count += 1;
            }
        }
        assert!(unavail_count >= 3, "unavail_count={unavail_count}");
        drop(tx);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn registry_subscribe_transport_error_backs_off() {
        let (dir, sock) = temp_sock("reg-backoff");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let mut times = Vec::new();
            for _ in 0..3 {
                let (conn, _) = listener.accept().unwrap();
                times.push(Instant::now());
                accept_hello(&conn);
                let req = recv_req(&conn);
                assert_eq!(req.to.as_deref(), Some(REGISTRY));
                assert_eq!(req.op, "subscribe");
                drop(conn);
            }
            let d1 = times[1].duration_since(times[0]);
            let d2 = times[2].duration_since(times[1]);
            assert!(d2 > d1, "expected backoff growth: d1={d1:?}, d2={d2:?}");
            assert!(d2 >= Duration::from_millis(180), "d2 too short: {d2:?}");
        });
        let (utx, urx) = mpsc::channel();
        let (tx, rx) = mpsc::sync_channel(16);
        let worker = std::thread::spawn(move || {
            run(
                &sock,
                Duration::from_secs(600),
                Some(test_uid()),
                rx,
                move |u| {
                    let _ = utx.send(u);
                },
            );
        });
        server.join().unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut unavail_count = 0;
        while unavail_count < 3 {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .expect("timed out waiting for 3 Unavailable updates");
            if matches!(urx.recv_timeout(remaining).unwrap(), Update::Unavailable) {
                unavail_count += 1;
            }
        }
        assert!(unavail_count >= 3, "unavail_count={unavail_count}");
        drop(tx);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stale_events_after_apps_changed_do_not_resnapshot_or_disconnect() {
        let (dir, sock) = temp_sock("stale-events");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let (conn, _) = listener.accept().unwrap();
            accept_hello(&conn);
            accept_registry_sub(&conn, "");
            accept_snapshot_and_sub(&conn, 7, 0);
            send_app_event(&conn, 7, 1, json!({"type": "apps_changed"}));
            send_app_event(
                &conn,
                7,
                2,
                json!({"type": "started", "id": "com.albox.app.first"}),
            );
            send_app_event(
                &conn,
                7,
                3,
                json!({"type": "stopped", "id": "com.albox.app.first"}),
            );
            send_app_event(
                &conn,
                7,
                4,
                json!({"type": "started", "id": "com.albox.app.first"}),
            );
            accept_snapshot_and_sub(&conn, 7, 4);
            // Send one more command to prove session stayed open with no extra snapshot.
            let launch = recv_req(&conn);
            assert_eq!(launch.op, "launch");
            reply_msg(&conn, &launch, json!({"id": "com.albox.app.first"}));
        });
        let (utx, urx) = mpsc::channel();
        let (tx, rx) = mpsc::sync_channel(16);
        let worker = std::thread::spawn(move || {
            run(
                &sock,
                Duration::from_secs(600),
                Some(test_uid()),
                rx,
                move |u| {
                    let _ = utx.send(u);
                },
            );
        });
        let mut snapshots = 0;
        while snapshots < 2 {
            match urx.recv_timeout(Duration::from_secs(3)).unwrap() {
                Update::Snapshot { .. } => snapshots += 1,
                Update::Unavailable => panic!("unexpected Unavailable"),
                _ => {}
            }
        }
        tx.send(Command {
            op: Operation::Launch,
            id: "com.albox.app.first".into(),
        })
        .unwrap();
        loop {
            match urx.recv_timeout(Duration::from_secs(3)).unwrap() {
                Update::Result { ok: true, .. } => break,
                Update::Snapshot { .. } => panic!("unexpected extra snapshot"),
                Update::Unavailable => panic!("unexpected Unavailable"),
                _ => {}
            }
        }
        server.join().unwrap();
        drop(tx);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn target_unavailable_breaks_connected_and_refused_stays_connected() {
        let (dir, sock) = temp_sock("target-unavail");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let broker_id = albox_ipc::broker::BROKER_ID;
        let server = std::thread::spawn(move || {
            let (conn1, _) = listener.accept().unwrap();
            accept_hello(&conn1);
            accept_registry_sub(&conn1, "");
            accept_snapshot_and_sub(&conn1, 7, 0);
            let r1 = recv_req(&conn1);
            assert_eq!(r1.op, "launch");
            error_msg(&conn1, &r1, broker_id, "refused");
            let r2 = recv_req(&conn1);
            assert_eq!(r2.op, "activate");
            error_msg(&conn1, &r2, broker_id, "target_unavailable");
            drop(conn1);

            let (conn2, _) = listener.accept().unwrap();
            accept_hello(&conn2);
            accept_registry_sub(&conn2, "");
            accept_snapshot_and_sub(&conn2, 7, 1);
        });
        let (utx, urx) = mpsc::channel();
        let (tx, rx) = mpsc::sync_channel(16);
        let worker = std::thread::spawn(move || {
            run(
                &sock,
                Duration::from_secs(600),
                Some(test_uid()),
                rx,
                move |u| {
                    let _ = utx.send(u);
                },
            );
        });
        while !matches!(
            urx.recv_timeout(Duration::from_secs(3)).unwrap(),
            Update::Snapshot { .. }
        ) {}
        tx.send(Command {
            op: Operation::Launch,
            id: "com.albox.app.first".into(),
        })
        .unwrap();
        let mut saw_refused = false;
        while !saw_refused {
            match urx.recv_timeout(Duration::from_secs(3)).unwrap() {
                Update::Result {
                    op: Operation::Launch,
                    ok: false,
                    ..
                } => saw_refused = true,
                Update::Unavailable => panic!("refused must not disconnect"),
                _ => {}
            }
        }
        tx.send(Command {
            op: Operation::Activate,
            id: "com.albox.app.first".into(),
        })
        .unwrap();
        let mut saw_unavail_first = false;
        let mut saw_activate_fail = false;
        while !saw_activate_fail {
            match urx.recv_timeout(Duration::from_secs(3)).unwrap() {
                Update::Unavailable => saw_unavail_first = true,
                Update::Result {
                    op: Operation::Activate,
                    ok: false,
                    ..
                } => {
                    assert!(
                        saw_unavail_first,
                        "Unavailable must precede Result on target_unavailable"
                    );
                    saw_activate_fail = true;
                }
                _ => {}
            }
        }
        while !matches!(
            urx.recv_timeout(Duration::from_secs(3)).unwrap(),
            Update::Snapshot { .. }
        ) {}
        server.join().unwrap();
        drop(tx);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn multiple_queued_commands_drain_in_order() {
        let (dir, sock) = temp_sock("fifo-drain");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let (conn, _) = listener.accept().unwrap();
            accept_hello(&conn);
            accept_registry_sub(&conn, "");
            accept_snapshot_and_sub(&conn, 7, 0);
            let r1 = recv_req(&conn);
            assert_eq!(r1.op, "activate");
            assert_eq!(r1.payload["id"], "com.albox.app.first");
            reply_msg(&conn, &r1, json!({"id": "com.albox.app.first"}));
            let r2 = recv_req(&conn);
            assert_eq!(r2.op, "stop");
            assert_eq!(r2.payload["id"], "com.albox.app.second");
            reply_msg(&conn, &r2, json!({"id": "com.albox.app.second"}));
        });
        let (utx, urx) = mpsc::channel();
        let (tx, rx) = mpsc::sync_channel(16);
        let worker = std::thread::spawn(move || {
            run(
                &sock,
                Duration::from_secs(600),
                Some(test_uid()),
                rx,
                move |u| {
                    let _ = utx.send(u);
                },
            );
        });
        while !matches!(
            urx.recv_timeout(Duration::from_secs(3)).unwrap(),
            Update::Snapshot { .. }
        ) {}
        tx.send(Command {
            op: Operation::Activate,
            id: "com.albox.app.first".into(),
        })
        .unwrap();
        tx.send(Command {
            op: Operation::Stop,
            id: "com.albox.app.second".into(),
        })
        .unwrap();
        let mut results = Vec::new();
        while results.len() < 2 {
            if let Update::Result { op, id, ok } = urx.recv_timeout(Duration::from_secs(3)).unwrap()
            {
                assert!(ok);
                results.push((op, id));
            }
        }
        assert_eq!(
            results,
            vec![
                (Operation::Activate, "com.albox.app.first".into()),
                (Operation::Stop, "com.albox.app.second".into()),
            ]
        );
        server.join().unwrap();
        drop(tx);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn short_flap_keeps_grown_backoff() {
        let (dir, sock) = temp_sock("short-flap");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let mut times = Vec::new();
            for _ in 0..3 {
                let (conn, _) = listener.accept().unwrap();
                times.push(Instant::now());
                accept_hello(&conn);
                accept_registry_sub(&conn, "");
                accept_snapshot_and_sub(&conn, 7, 0);
                drop(conn);
            }
            let d1 = times[1].duration_since(times[0]);
            let d2 = times[2].duration_since(times[1]);
            assert!(d2 > d1, "expected grown backoff: d1={d1:?}, d2={d2:?}");
            assert!(d2 >= Duration::from_millis(180), "d2 too short: {d2:?}");
        });
        let (utx, _urx) = mpsc::channel();
        let (tx, rx) = mpsc::sync_channel(16);
        let worker = std::thread::spawn(move || {
            run(
                &sock,
                Duration::from_secs(600),
                Some(test_uid()),
                rx,
                move |u| {
                    let _ = utx.send(u);
                },
            );
        });
        server.join().unwrap();
        drop(tx);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn connect_hello_failure_backs_off() {
        let (dir, sock) = temp_sock("hello-backoff");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let mut times = Vec::new();
            for _ in 0..3 {
                let (conn, _) = listener.accept().unwrap();
                times.push(Instant::now());
                let req = recv_req(&conn);
                assert_eq!(req.op, "hello");
                drop(conn);
            }
            let d1 = times[1].duration_since(times[0]);
            let d2 = times[2].duration_since(times[1]);
            assert!(d2 > d1, "expected grown backoff: d1={d1:?}, d2={d2:?}");
            assert!(d2 >= Duration::from_millis(180), "d2 too short: {d2:?}");
        });
        let (utx, urx) = mpsc::channel();
        let (tx, rx) = mpsc::sync_channel(16);
        let worker = std::thread::spawn(move || {
            run(
                &sock,
                Duration::from_secs(600),
                Some(test_uid()),
                rx,
                move |u| {
                    let _ = utx.send(u);
                },
            );
        });
        let mut unavailable = 0;
        while unavailable < 3 {
            if matches!(
                urx.recv_timeout(Duration::from_secs(3)).unwrap(),
                Update::Unavailable
            ) {
                unavailable += 1;
            }
        }
        server.join().unwrap();
        drop(tx);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn fatal_connect_waits_max_delay() {
        let (dir, sock) = temp_sock("fatal-connect-wait");
        let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let (utx, urx) = mpsc::channel();
        let (tx, rx) = mpsc::sync_channel(16);
        let wrong_uid = test_uid().wrapping_add(1);
        let worker = std::thread::spawn(move || {
            run(
                &sock,
                Duration::from_secs(600),
                Some(wrong_uid),
                rx,
                move |u| {
                    let _ = utx.send(u);
                },
            );
        });
        let deadline = Instant::now() + Duration::from_millis(500);
        let mut unavailable = 0;
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            match urx.recv_timeout(rem) {
                Ok(Update::Unavailable) => unavailable += 1,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        assert!(
            unavailable <= 1,
            "expected fatal connect to wait max_delay, got {unavailable} Unavailable in 500ms"
        );
        drop(tx);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_uid_file_backs_off() {
        let (dir, sock) = temp_sock("missing-uid-backoff");
        let (utx, urx) = mpsc::channel();
        let (tx, rx) = mpsc::sync_channel(16);
        let worker = std::thread::spawn(move || {
            run(&sock, Duration::from_secs(600), None, rx, move |u| {
                let _ = utx.send(u);
            });
        });
        let deadline = Instant::now() + Duration::from_millis(500);
        let mut unavailable = 0;
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            match urx.recv_timeout(rem) {
                Ok(Update::Unavailable) => unavailable += 1,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        assert!(
            (1..=4).contains(&unavailable),
            "expected missing-uid polling to back off, got {unavailable} Unavailable in 500ms"
        );
        drop(tx);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn backoff_resets_after_healthy_session_and_caps_at_max() {
        assert_eq!(next_backoff(INITIAL_BACKOFF), Duration::from_millis(200));
        assert_eq!(next_backoff(Duration::from_millis(1500)), MAX_BACKOFF);
        assert_eq!(next_backoff(MAX_BACKOFF), MAX_BACKOFF);
        assert_eq!(
            reset_backoff_if_healthy(MAX_BACKOFF, BACKOFF_RESET_AFTER - Duration::from_millis(1)),
            MAX_BACKOFF
        );
        assert_eq!(
            reset_backoff_if_healthy(MAX_BACKOFF, BACKOFF_RESET_AFTER),
            INITIAL_BACKOFF
        );
    }

    #[test]
    fn dispatcher_subscribe_tick_same_dispatcher_emits_no_snapshot() {
        let (dir, sock) = temp_sock("disp-sub-same");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let (done_tx, done_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (conn, _) = listener.accept().unwrap();
            accept_hello(&conn);
            accept_registry_sub(&conn, "");
            accept_snapshot_and_sub(&conn, 7, 0);

            let sub1 = recv_req(&conn);
            assert_eq!(sub1.to.as_deref(), Some(DISPATCHER));
            assert_eq!(sub1.op, "subscribe");
            assert_eq!(sub1.payload, json!({"epoch": 7, "seq": 0}));
            reply_msg(&conn, &sub1, json!({"cursor": {"epoch": 7, "seq": 0}}));

            send_app_event(
                &conn,
                7,
                1,
                json!({"type": "started", "id": "com.albox.app.first"}),
            );

            let sub2 = recv_req(&conn);
            assert_eq!(sub2.to.as_deref(), Some(DISPATCHER));
            assert_eq!(sub2.op, "subscribe");
            assert_eq!(sub2.payload, json!({"epoch": 7, "seq": 1}));
            reply_msg(&conn, &sub2, json!({"cursor": {"epoch": 7, "seq": 1}}));

            let _ = done_rx.recv_timeout(Duration::from_secs(3));
        });
        let (utx, urx) = mpsc::channel();
        let (tx, rx) = mpsc::sync_channel(16);
        let worker = std::thread::spawn(move || {
            run_with_dispatcher_check(
                &sock,
                Duration::from_secs(600),
                Duration::from_millis(120),
                Some(test_uid()),
                rx,
                move |u| {
                    let _ = utx.send(u);
                },
            );
        });

        let mut snapshots = 0;
        let mut unavailable = 0;
        let mut saw_running = false;
        let deadline = Instant::now() + Duration::from_secs(3);
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            match urx.recv_timeout(rem.min(Duration::from_millis(100))) {
                Ok(Update::Snapshot { .. }) => snapshots += 1,
                Ok(Update::Unavailable) => unavailable += 1,
                Ok(Update::Running(ids)) if ids.contains("com.albox.app.first") => {
                    saw_running = true;
                    break;
                }
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        // Let tick 2 complete while holding the connection open.
        std::thread::sleep(Duration::from_millis(200));
        while let Ok(u) = urx.try_recv() {
            match u {
                Update::Snapshot { .. } => snapshots += 1,
                Update::Unavailable => unavailable += 1,
                Update::Running(ids) if ids.contains("com.albox.app.first") => saw_running = true,
                _ => {}
            }
        }
        assert_eq!(snapshots, 1, "expected only initial snapshot");
        assert_eq!(unavailable, 0, "expected no unavailable updates");
        assert!(saw_running, "expected com.albox.app.first to be running");
        let _ = done_tx.send(());
        server.join().unwrap();
        drop(tx);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dispatcher_subscribe_tick_keeps_connection_on_non_gap_errors() {
        let (dir, sock) = temp_sock("disp-sub-err");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let (done_tx, done_rx) = mpsc::channel();
        let (ticks_done_tx, ticks_done_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (conn, _) = listener.accept().unwrap();
            accept_hello(&conn);
            accept_registry_sub(&conn, "");
            accept_snapshot_and_sub(&conn, 7, 0);

            // Tick 1: broker target_unavailable
            let sub1 = recv_req(&conn);
            assert_eq!(sub1.to.as_deref(), Some(DISPATCHER));
            assert_eq!(sub1.op, "subscribe");
            error_msg(
                &conn,
                &sub1,
                albox_ipc::broker::BROKER_ID,
                "target_unavailable",
            );

            // Tick 2: dispatcher refused
            let sub2 = recv_req(&conn);
            assert_eq!(sub2.to.as_deref(), Some(DISPATCHER));
            assert_eq!(sub2.op, "subscribe");
            error_msg(&conn, &sub2, DISPATCHER, "refused");

            // Tick 3: timeout (no reply)
            let sub3 = recv_req(&conn);
            assert_eq!(sub3.to.as_deref(), Some(DISPATCHER));
            assert_eq!(sub3.op, "subscribe");

            // Tick 4: ok
            let sub4 = recv_req(&conn);
            assert_eq!(sub4.to.as_deref(), Some(DISPATCHER));
            assert_eq!(sub4.op, "subscribe");
            reply_msg(&conn, &sub4, json!({"cursor": {"epoch": 7, "seq": 0}}));
            let _ = ticks_done_tx.send(());

            loop {
                let req = recv_req(&conn);
                if req.op == "subscribe" && req.to.as_deref() == Some(DISPATCHER) {
                    reply_msg(&conn, &req, json!({"cursor": {"epoch": 7, "seq": 0}}));
                } else if req.op == "activate" {
                    reply_msg(&conn, &req, json!({"id": "com.albox.app.first"}));
                    break;
                }
            }
            let _ = done_rx.recv_timeout(Duration::from_secs(3));
        });
        let (utx, urx) = mpsc::channel();
        let (tx, rx) = mpsc::sync_channel(16);
        let worker = std::thread::spawn(move || {
            run_with_dispatcher_check(
                &sock,
                Duration::from_secs(600),
                Duration::from_millis(120),
                Some(test_uid()),
                rx,
                move |u| {
                    let _ = utx.send(u);
                },
            );
        });

        let mut snapshots = 0;
        let mut unavailable = 0;
        let mut activate_sent = false;
        let mut activate_ok = false;
        let deadline = Instant::now() + Duration::from_secs(4);
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            if !activate_sent && ticks_done_rx.try_recv().is_ok() {
                tx.send(Command {
                    op: Operation::Activate,
                    id: "com.albox.app.first".into(),
                })
                .unwrap();
                activate_sent = true;
            }
            match urx.recv_timeout(rem.min(Duration::from_millis(100))) {
                Ok(Update::Snapshot { .. }) => snapshots += 1,
                Ok(Update::Unavailable) => unavailable += 1,
                Ok(Update::Result {
                    op: Operation::Activate,
                    ok: true,
                    ..
                }) => {
                    activate_ok = true;
                    break;
                }
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert_eq!(snapshots, 1, "expected only initial snapshot");
        assert_eq!(unavailable, 0, "expected no unavailable updates");
        assert!(
            activate_ok,
            "expected activate to succeed on same connection"
        );
        let _ = done_tx.send(());
        server.join().unwrap();
        drop(tx);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dispatcher_subscribe_tick_gap_resnapshots_and_tracks_launch_and_exit() {
        let (dir, sock) = temp_sock("disp-sub-gap");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let (done_tx, done_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (conn, _) = listener.accept().unwrap();
            accept_hello(&conn);
            accept_registry_sub(&conn, "");
            accept_snapshot_and_sub(&conn, 7, 0);

            // Tick 1: gap, then snapshot fails (refused) -> keeps connection at (7, 0)
            let sub1 = recv_req(&conn);
            assert_eq!(sub1.to.as_deref(), Some(DISPATCHER));
            assert_eq!(sub1.op, "subscribe");
            assert_eq!(sub1.payload, json!({"epoch": 7, "seq": 0}));
            error_msg(&conn, &sub1, DISPATCHER, "gap");

            let bad_snap = recv_req(&conn);
            assert_eq!(bad_snap.op, "snapshot");
            error_msg(&conn, &bad_snap, DISPATCHER, "refused");

            // Tick 2: still at (7, 0), gap again, then snapshot succeeds for epoch 8
            let sub2 = recv_req(&conn);
            assert_eq!(sub2.to.as_deref(), Some(DISPATCHER));
            assert_eq!(sub2.op, "subscribe");
            assert_eq!(sub2.payload, json!({"epoch": 7, "seq": 0}));
            error_msg(&conn, &sub2, DISPATCHER, "gap");

            accept_snapshot_and_sub(&conn, 8, 0);

            send_app_event(
                &conn,
                8,
                1,
                json!({"type": "started", "id": "com.albox.app.first"}),
            );
            send_app_event(
                &conn,
                8,
                2,
                json!({"type": "exited", "id": "com.albox.app.first"}),
            );

            // Tick 3: live cursor is (8, 2), no extra snapshot
            let sub3 = recv_req(&conn);
            assert_eq!(sub3.to.as_deref(), Some(DISPATCHER));
            assert_eq!(sub3.op, "subscribe");
            assert_eq!(sub3.payload, json!({"epoch": 8, "seq": 2}));
            reply_msg(&conn, &sub3, json!({"cursor": {"epoch": 8, "seq": 2}}));

            let _ = done_rx.recv_timeout(Duration::from_secs(3));
        });
        let (utx, urx) = mpsc::channel();
        let (tx, rx) = mpsc::sync_channel(16);
        let worker = std::thread::spawn(move || {
            run_with_dispatcher_check(
                &sock,
                Duration::from_secs(600),
                Duration::from_millis(120),
                Some(test_uid()),
                rx,
                move |u| {
                    let _ = utx.send(u);
                },
            );
        });

        let mut snapshots = 0;
        let mut unavailable = 0;
        let mut saw_started = false;
        let mut saw_exited = false;
        let deadline = Instant::now() + Duration::from_secs(4);
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            match urx.recv_timeout(rem.min(Duration::from_millis(100))) {
                Ok(Update::Snapshot { .. }) => snapshots += 1,
                Ok(Update::Unavailable) => unavailable += 1,
                Ok(Update::Running(ids)) => {
                    if !saw_started && ids.contains("com.albox.app.first") {
                        saw_started = true;
                    } else if saw_started && !ids.contains("com.albox.app.first") {
                        saw_exited = true;
                        break;
                    }
                }
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        // Let tick 3 finish while holding connection open.
        std::thread::sleep(Duration::from_millis(200));
        while let Ok(u) = urx.try_recv() {
            match u {
                Update::Snapshot { .. } => snapshots += 1,
                Update::Unavailable => unavailable += 1,
                _ => {}
            }
        }
        assert_eq!(snapshots, 2, "expected initial snapshot + 1 gap snapshot");
        assert_eq!(unavailable, 0, "expected no unavailable updates");
        assert!(
            saw_started,
            "expected com.albox.app.first started in epoch 8"
        );
        assert!(saw_exited, "expected com.albox.app.first exited in epoch 8");
        let _ = done_tx.send(());
        server.join().unwrap();
        drop(tx);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
