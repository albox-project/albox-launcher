use albox_launcher::dispatcher::{self, Command, Operation, Update};
use albox_launcher::model::{move_focus, Direction, Tile};
use albox_launcher::{hero_glow, tile_view, GlowView, MainWindow, TileView};
use slint::{ComponentHandle, Model, SharedString};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

thread_local! { static UI_HANDLES: RefCell<Option<Rc<LauncherHandles>>> = const { RefCell::new(None) }; }

const MODE_BROWSE: i32 = 0;
const MODE_LAUNCHING: i32 = 1;
pub const HOLD_MS: u64 = 500;
pub const TOAST_MS: u64 = 4000;

pub fn view_at(views: &slint::VecModel<TileView>, index: usize) -> Option<TileView> {
    views.row_data(index)
}
pub fn set_hero(
    window: &MainWindow,
    tiles: &[Tile],
    views: &slint::VecModel<TileView>,
    index: usize,
    force: bool,
) {
    let (Some(tile), Some(view)) = (tiles.get(index), view_at(views, index)) else {
        window.set_hero_a(TileView::default());
        window.set_hero_b(TileView::default());
        window.set_splash_data(TileView::default());
        return;
    };
    if !force
        && window.get_focused_index() == index as i32
        && window.get_hero_a().label == view.label
    {
        return;
    }
    let glow: GlowView = hero_glow(tile, &view);
    if window.get_hero_a_front() {
        window.set_hero_b(view.clone());
        window.set_hero_b_glow(glow);
        window.set_hero_a_front(false);
    } else {
        window.set_hero_a(view.clone());
        window.set_hero_a_glow(glow);
        window.set_hero_a_front(true);
    }
    window.set_splash_data(view);
}
pub fn show_toast(window: &MainWindow, timer: &Rc<slint::Timer>, message: &str) {
    window.set_toast(message.into());
    timer.restart();
}
fn menu_model(items: &[&str]) -> slint::ModelRc<SharedString> {
    Rc::new(slint::VecModel::from(
        items
            .iter()
            .map(|s| SharedString::from(*s))
            .collect::<Vec<_>>(),
    ))
    .into()
}
fn smoke_mode() -> bool {
    std::env::var_os("ALBOX_WAYLAND_SMOKE").is_some()
}

pub struct LauncherHandles {
    pub tiles: Rc<RefCell<Vec<Tile>>>,
    pub views: Rc<slint::VecModel<TileView>>,
    pub state: Rc<Cell<usize>>,
    pub hold_timer: Rc<slint::Timer>,
    pub toast_timer: Rc<slint::Timer>,
    pub running: Rc<RefCell<HashSet<String>>>,
    pub available: Rc<Cell<bool>>,
}
impl LauncherHandles {
    pub fn apply(&self, window: &MainWindow, update: Update) {
        match update {
            Update::Snapshot { tiles, running } => {
                let focus = self
                    .tiles
                    .borrow()
                    .get(self.state.get())
                    .map(|t| t.id.clone());
                *self.tiles.borrow_mut() = tiles;
                *self.running.borrow_mut() = running;
                self.available.set(true);
                self.views.set_vec(
                    self.tiles
                        .borrow()
                        .iter()
                        .map(tile_view)
                        .collect::<Vec<_>>(),
                );
                let next = focus
                    .and_then(|id| self.tiles.borrow().iter().position(|tile| tile.id == id))
                    .unwrap_or_else(|| {
                        self.state
                            .get()
                            .min(self.tiles.borrow().len().saturating_sub(1))
                    });
                self.state.set(next);
                window.set_focused_index(next as i32);
                window.set_mode(MODE_BROWSE);
                window.set_menu_items(menu_model(&[]));
                set_hero(window, &self.tiles.borrow(), &self.views, next, true);
            }
            Update::Running(running) => *self.running.borrow_mut() = running,
            Update::Unavailable => {
                self.available.set(false);
                window.set_mode(MODE_BROWSE);
                show_toast(window, &self.toast_timer, "Dispatcher unavailable");
            }
            Update::Result { op, id, ok } => {
                window.set_mode(MODE_BROWSE);
                if smoke_mode() {
                    println!(
                        "LAUNCHER_DISPATCH_REPLY op={} id={} result={}",
                        format!("{op:?}").to_lowercase(),
                        id,
                        if ok { "ok" } else { "failed" }
                    );
                }
                show_toast(
                    window,
                    &self.toast_timer,
                    &format!("{} {}", if ok { "Completed" } else { "Failed" }, id),
                );
            }
        }
    }
}
fn queue(
    sender: &SyncSender<Command>,
    window: &MainWindow,
    toast: &Rc<slint::Timer>,
    op: Operation,
    id: &str,
) {
    if sender.try_send(Command { op, id: id.into() }).is_err() {
        show_toast(window, toast, "Dispatcher busy or unavailable");
        return;
    }
    if smoke_mode() {
        println!(
            "LAUNCHER_DISPATCH_REQUEST op={} id={}",
            format!("{op:?}").to_lowercase(),
            id
        );
    }
    if op == Operation::Launch {
        window.set_mode(MODE_LAUNCHING);
    }
}
pub fn wire_window(window: &MainWindow, sender: SyncSender<Command>) -> Rc<LauncherHandles> {
    let handles = Rc::new(LauncherHandles {
        tiles: Rc::new(RefCell::new(Vec::new())),
        views: Rc::new(slint::VecModel::default()),
        state: Rc::new(Cell::new(0)),
        hold_timer: Rc::new(slint::Timer::default()),
        toast_timer: Rc::new(slint::Timer::default()),
        running: Rc::new(RefCell::new(HashSet::new())),
        available: Rc::new(Cell::new(false)),
    });
    window.set_tiles(handles.views.clone().into());
    window.set_network_text("Network: Unknown".into());
    let weak = window.as_weak();
    handles.toast_timer.start(
        slint::TimerMode::SingleShot,
        Duration::from_millis(TOAST_MS),
        move || {
            if let Some(w) = weak.upgrade() {
                w.set_toast("".into());
            }
        },
    );
    let held = Rc::new(Cell::new(false));
    let hold_fired = Rc::new(Cell::new(false));
    {
        let h = handles.clone();
        let weak = window.as_weak();
        window.on_move_focus(move |direction| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            let direction = match direction {
                0 => Direction::Left,
                1 => Direction::Right,
                2 => Direction::Up,
                _ => Direction::Down,
            };
            let next = move_focus(
                h.state.get(),
                h.tiles.borrow().len(),
                w.get_columns().max(1) as usize,
                direction,
            );
            h.state.set(next);
            w.set_focused_index(next as i32);
            w.set_idle_phase(0);
            set_hero(&w, &h.tiles.borrow(), &h.views, next, false);
            if smoke_mode() {
                if let Some(tile) = h.tiles.borrow().get(next) {
                    println!("LAUNCHER_TILE_SELECTED id={}", tile.id);
                }
            }
        });
    }
    let activate = {
        let h = handles.clone();
        let weak = window.as_weak();
        let sender = sender.clone();
        move |index: usize| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            if !h.available.get() {
                show_toast(&w, &h.toast_timer, "Dispatcher unavailable");
                return;
            }
            if let Some(tile) = h.tiles.borrow().get(index) {
                queue(&sender, &w, &h.toast_timer, Operation::Launch, &tile.id);
            }
        }
    };
    {
        let a = activate.clone();
        let h = handles.clone();
        window.on_activate(move || a(h.state.get()));
    }
    {
        let held = held.clone();
        let fired = hold_fired.clone();
        let timer = handles.hold_timer.clone();
        let weak = window.as_weak();
        window.on_ok_pressed(move || {
            held.set(true);
            fired.set(false);
            timer.restart();
            if let Some(w) = weak.upgrade() {
                w.set_pressed(true);
            }
        });
    }
    {
        let held = held.clone();
        let fired = hold_fired.clone();
        let h = handles.clone();
        let a = activate.clone();
        window.on_ok_released(move || {
            held.set(false);
            if !fired.replace(false) {
                a(h.state.get());
            }
        });
    }
    {
        let h = handles.clone();
        let weak = window.as_weak();
        window.on_tile_hovered(move |index| {
            if let Some(w) = weak.upgrade() {
                let index = index.max(0) as usize;
                h.state.set(index);
                w.set_focused_index(index as i32);
                set_hero(&w, &h.tiles.borrow(), &h.views, index, false);
            }
        });
    }
    {
        let h = handles.clone();
        let a = activate.clone();
        window.on_tile_clicked(move |index| {
            let index = index.max(0) as usize;
            h.state.set(index);
            a(index);
        });
    }
    {
        let h = handles.clone();
        let weak = window.as_weak();
        window.on_tile_scrolled(move |delta| {
            if let Some(w) = weak.upgrade() {
                let direction = if delta > 0.0 {
                    Direction::Down
                } else {
                    Direction::Up
                };
                let next = move_focus(
                    h.state.get(),
                    h.tiles.borrow().len(),
                    w.get_columns().max(1) as usize,
                    direction,
                );
                h.state.set(next);
                w.set_focused_index(next as i32);
                set_hero(&w, &h.tiles.borrow(), &h.views, next, false);
            }
        });
    }
    {
        let h = handles.clone();
        let weak = window.as_weak();
        window.on_tile_context_menu(move |index| {
            if let Some(w) = weak.upgrade() {
                h.state.set(index.max(0) as usize);
                w.set_focused_index(h.state.get() as i32);
                w.set_menu_items(menu_model(&["Start", "Activate", "Stop", "Status"]));
                w.set_menu_selected(0);
            }
        });
    }
    {
        let weak = window.as_weak();
        window.on_menu_hovered(move |index| {
            if let Some(w) = weak.upgrade() {
                w.set_menu_selected(index.max(0));
            }
        });
    }
    {
        let h = handles.clone();
        let weak = window.as_weak();
        let sender = sender.clone();
        window.on_menu_clicked(move |index| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            w.set_menu_items(menu_model(&[]));
            let Some(tile) = h.tiles.borrow().get(h.state.get()).cloned() else {
                return;
            };
            if index == 3 {
                let status = if h.running.borrow().contains(&tile.id) {
                    "Running"
                } else {
                    "Stopped"
                };
                show_toast(&w, &h.toast_timer, &format!("{}: {status}", tile.label));
                return;
            }
            if !h.available.get() {
                show_toast(&w, &h.toast_timer, "Dispatcher unavailable");
                return;
            }
            let op = match index {
                0 => Operation::Launch,
                1 => Operation::Activate,
                2 => Operation::Stop,
                _ => return,
            };
            queue(&sender, &w, &h.toast_timer, op, &tile.id);
        });
    }
    {
        let weak = window.as_weak();
        window.on_go_back(move || {
            if let Some(w) = weak.upgrade() {
                w.set_mode(MODE_BROWSE);
                w.set_menu_items(menu_model(&[]));
            }
        });
    }
    {
        let h = handles.clone();
        let held = held.clone();
        let fired = hold_fired.clone();
        let weak = window.as_weak();
        handles.hold_timer.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(HOLD_MS),
            move || {
                if held.get() {
                    fired.set(true);
                    if let Some(w) = weak.upgrade() {
                        if !h.tiles.borrow().is_empty() {
                            w.set_menu_items(menu_model(&["Start", "Activate", "Stop", "Status"]));
                            w.set_menu_selected(0);
                        }
                    }
                }
            },
        );
    }
    handles
}
/// Runs on the broker worker; the UI event loop cannot block on this send.
pub(crate) fn enqueue_update(updates: &SyncSender<Update>, update: Update) -> bool {
    updates.send(update).is_ok()
}

/// Backpressure is confined to the broker worker: never discard a snapshot or reply.
/// The Slint callback only drains a bounded channel and never waits for the worker.
fn deliver_update(
    updates: &SyncSender<Update>,
    receiver: &Arc<Mutex<Receiver<Update>>>,
    scheduled: &Arc<AtomicBool>,
    weak: &slint::Weak<MainWindow>,
    update: Update,
) {
    if !enqueue_update(updates, update) {
        return;
    }
    if scheduled.swap(true, Ordering::AcqRel) {
        return;
    }
    let weak = weak.clone();
    let receiver = receiver.clone();
    let scheduled = scheduled.clone();
    if slint::invoke_from_event_loop(move || {
        scheduled.store(false, Ordering::Release);
        if let Some(window) = weak.upgrade() {
            UI_HANDLES.with(|handles| {
                if let Some(handles) = handles.borrow().as_ref() {
                    while let Ok(update) = receiver
                        .lock()
                        .expect("update receiver poisoned")
                        .try_recv()
                    {
                        handles.apply(&window, update);
                    }
                }
            });
        }
    })
    .is_err()
    {
        // The event loop is gone; the worker should stop rather than keep writing
        // into an undrainable channel. Dropping the window will terminate the process.
    }
}
fn main() -> Result<(), slint::PlatformError> {
    match std::env::var("SLINT_BACKEND") {
        Ok(request) if request.contains("software") => println!(
            "LAUNCHER_RENDERER_REQUEST software reason={}",
            std::env::var("ALBOX_SOFTWARE_REASON").unwrap_or_else(|_| "unspecified".into())
        ),
        Ok(request) => println!("LAUNCHER_RENDERER_REQUEST {request}"),
        Err(_) => println!("LAUNCHER_RENDERER_REQUEST gl-first"),
    }
    let window = MainWindow::new()?;
    let weak = window.as_weak();
    let (updates, receiver) = std::sync::mpsc::sync_channel(64);
    let receiver = Arc::new(Mutex::new(receiver));
    let scheduled = Arc::new(AtomicBool::new(false));
    let commands = dispatcher::spawn("/run/albox/ipc-broker.sock".into(), move |update| {
        deliver_update(&updates, &receiver, &scheduled, &weak, update);
    });
    let handles = wire_window(&window, commands);
    UI_HANDLES.with(|slot| *slot.borrow_mut() = Some(handles));
    let clock = window.as_weak();
    let clock_timer = slint::Timer::default();
    clock_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(1),
        move || {
            if let Some(w) = clock.upgrade() {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs()
                    / 60;
                w.set_clock_text(format!("{:02}:{:02}", now / 60 % 24, now % 60).into());
            }
        },
    );
    let idle = window.as_weak();
    let idle_timer = slint::Timer::default();
    idle_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(2),
        move || {
            if let Some(w) = idle.upgrade() {
                w.set_idle_phase(1);
            }
        },
    );
    window.run()
}
